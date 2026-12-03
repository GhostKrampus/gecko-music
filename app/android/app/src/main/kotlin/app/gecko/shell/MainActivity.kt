package app.gecko.shell

import android.Manifest
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.Environment
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.Executors

class MainActivity : FlutterActivity() {
    private val packageThread = Executors.newSingleThreadExecutor()
    private var controller: ListenableFuture<MediaController>? = null
    private var pendingPermission: MethodChannel.Result? = null
    private var shaders: PlayerShaders? = null

    /** A browser login waiting for its redirect to gecko://auth/<package>. */
    private var pendingLogin: Pair<String, MethodChannel.Result>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        useTopRefreshRate()
    }

    /**
     * Ask for the display's fastest mode at the current resolution. Many
     * phones run apps at 60 Hz unless they ask, which makes 90/120 Hz
     * screens feel choppy.
     */
    private fun useTopRefreshRate() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
        val display = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay
        } ?: return
        val current = display.mode
        val best = display.supportedModes
            .filter { it.physicalWidth == current.physicalWidth && it.physicalHeight == current.physicalHeight }
            .maxByOrNull { it.refreshRate } ?: return
        if (best.modeId != current.modeId || window.attributes.preferredDisplayModeId != best.modeId) {
            window.attributes = window.attributes.also { it.preferredDisplayModeId = best.modeId }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val data = intent.data?.toString() ?: return
        val (redirect, result) = pendingLogin ?: return
        if (data.startsWith(redirect)) {
            pendingLogin = null
            result.success(data)
        }
    }


    override fun onStart() {
        super.onStart()
        // Connecting creates the playback service, which then keeps playback
        // and its notification alive after the app leaves the screen.
        val token = SessionToken(this, ComponentName(this, PlaybackService::class.java))
        controller = MediaController.Builder(this, token).buildAsync()
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        shaders?.disposeAll()
        shaders = null
        super.cleanUpFlutterEngine(flutterEngine)
    }

    override fun onStop() {
        controller?.let { MediaController.releaseFuture(it) }
        controller = null
        super.onStop()
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        shaders = PlayerShaders(flutterEngine.renderer).also {
            MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/shaders").setMethodCallHandler(it)
        }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/secrets")
            .setMethodCallHandler(SecretVault(applicationContext))
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/auth")
            .setMethodCallHandler { call, result ->
                if (call.method != "login") return@setMethodCallHandler result.notImplemented()
                val url = call.argument<String>("url")
                val redirect = call.argument<String>("redirect")
                if (url == null || redirect == null || !(url.startsWith("https://") || url.startsWith("http://"))) {
                    return@setMethodCallHandler result.error("auth", "bad login address", null)
                }
                pendingLogin?.second?.success(null)
                pendingLogin = redirect to result
                try {
                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                } catch (e: Exception) {
                    pendingLogin = null
                    result.error("auth", "No browser to log in with", null)
                }
            }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/shell")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "requestAudioPermission" -> requestAudioPermission(result)
                    "storageRoots" -> result.success(storageRoots())
                    "androidAutoInstalled" -> result.success(androidAutoInstalled())
                    "openAndroidAuto" -> result.success(openAndroidAuto())
                    else -> result.notImplemented()
                }
            }
        // Debug channel for the phase 0 Android-code spike.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/packages")
            .setMethodCallHandler { call, result ->
                if (call.method != "load" && call.method != "call") {
                    result.notImplemented()
                    return@setMethodCallHandler
                }
                packageThread.execute {
                    val reply = try {
                        val out: Any = when (call.method) {
                            "load" -> PackageHost.load(
                                applicationContext,
                                call.argument<String>("dir")!!,
                                call.argument<String>("key")!!,
                            ).let { mapOf("id" to it.id, "version" to it.version, "entry" to it.entry) }
                            "call" -> PackageHost.call(
                                call.argument<String>("id")!!,
                                call.argument<String>("method")!!,
                                call.argument<String>("input") ?: "{}",
                            )
                            else -> error("unreachable")
                        }
                        Result.success(out)
                    } catch (e: Throwable) {
                        Result.failure(e)
                    }
                    runOnUiThread {
                        reply.fold(
                            { result.success(it) },
                            { result.error(errorCode(it), it.message, it.cause?.message) },
                        )
                    }
                }
            }
    }

    private val audioPermission: String
        get() = if (Build.VERSION.SDK_INT >= 33) {
            Manifest.permission.READ_MEDIA_AUDIO
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }

    /**
     * Music files, plus (Android 13+) images so folder covers such as
     * folder.jpg can be read. Only music access is required to scan.
     */
    private val libraryPermissions: List<String>
        get() = if (Build.VERSION.SDK_INT >= 33) {
            listOf(audioPermission, Manifest.permission.READ_MEDIA_IMAGES)
        } else {
            listOf(audioPermission)
        }

    private fun requestAudioPermission(result: MethodChannel.Result) {
        val missing = libraryPermissions.filter {
            checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isEmpty()) {
            result.success(true)
            return
        }
        pendingPermission?.success(false)
        pendingPermission = result
        requestPermissions(missing.toTypedArray(), AUDIO_PERMISSION_REQUEST)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == AUDIO_PERMISSION_REQUEST) {
            val audioGranted = checkSelfPermission(audioPermission) == PackageManager.PERMISSION_GRANTED
            pendingPermission?.success(audioGranted)
            pendingPermission = null
        }
    }

    /**
     * Every storage volume's root (internal storage and SD cards). The Local
     * Library package walks them all, skipping hidden folders and Android/.
     */
    private fun storageRoots(): List<String> {
        val roots = linkedSetOf(Environment.getExternalStorageDirectory().absolutePath)
        for (dir in getExternalFilesDirs(null)) {
            val path = dir?.absolutePath ?: continue
            val i = path.indexOf("/Android/")
            if (i > 0) roots.add(path.substring(0, i))
        }
        return roots.toList()
    }

    private fun androidAutoInstalled(): Boolean = runCatching {
        packageManager.getPackageInfo(ANDROID_AUTO, 0)
        true
    }.getOrDefault(false)

    /**
     * Open Android Auto's settings, where Unknown sources lives. It has no
     * launcher icon on recent Android, so try its settings screen, then its
     * app info page.
     */
    private fun openAndroidAuto(): Boolean {
        val tries = listOf(
            Intent().setClassName(ANDROID_AUTO, "com.google.android.apps.auto.carservice.settings.SettingsActivity"),
            packageManager.getLaunchIntentForPackage(ANDROID_AUTO),
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$ANDROID_AUTO")),
        )
        for (intent in tries) {
            if (intent == null) continue
            try {
                startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return true
            } catch (_: Exception) {
            }
        }
        return false
    }

    /** Stable codes for Dart; class names are shortened in release builds. */
    private fun errorCode(e: Throwable): String = when (e) {
        is PackageDisabledException -> "package_disabled"
        is IllegalStateException -> "illegal_state"
        is IllegalArgumentException -> "illegal_argument"
        else -> "package_error"
    }

    override fun onDestroy() {
        packageThread.shutdown()
        super.onDestroy()
    }

    private companion object {
        const val AUDIO_PERMISSION_REQUEST = 7301
        const val ANDROID_AUTO = "com.google.android.projection.gearhead"
    }
}
