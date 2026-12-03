package app.gecko.shell

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.Executors

class MainActivity : FlutterActivity() {
    private val packageThread = Executors.newSingleThreadExecutor()

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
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
}
