package app.gecko.shell

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.util.SizeF
import android.util.TypedValue
import android.view.KeyEvent
import android.view.View
import android.widget.RemoteViews
import androidx.media3.session.MediaButtonReceiver
import app.gecko.R
import app.gecko.core.CoreListener
import app.gecko.core.shellListen
import app.gecko.core.shellNext
import app.gecko.core.shellPrevious
import app.gecko.core.shellSeek
import app.gecko.core.shellSetRepeat
import app.gecko.core.shellSetShuffle
import app.gecko.core.shellStatusNow
import io.flutter.FlutterInjector
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.embedding.engine.dart.DartExecutor
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.File

/**
 * Home-screen widgets. A launcher shows pictures, so Gecko draws each widget
 * (a `ui.widget` .gko, laid out by the same block engine as players) in a
 * Flutter engine with no screen, one picture per animation frame, and hands
 * the launcher:
 *
 *  - the pictures in a ViewFlipper, which flips them while playing (the
 *    launcher stops it when the screen is off);
 *  - on Android 12+, a live progress bar and invisible tap areas laid
 *    exactly over the widget's buttons;
 *  - before Android 12, a tap anywhere opens Gecko.
 *
 * Widgets redraw when the song, play/pause or shuffle/repeat change, and
 * every couple of minutes while playing; the progress bar moves in between
 * without a redraw.
 */
class GeckoWidgetProvider : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        WidgetHub.request(context, ids.toList())
    }

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        WidgetHub.request(context, listOf(id))
    }

    override fun onDeleted(context: Context, ids: IntArray) {
        WidgetHub.forget(context, ids.toList())
    }
}

/** Buttons on a widget that don't need the playback service started. */
class WidgetActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.getStringExtra(EXTRA_ACTION) ?: return
        runCatching {
            val (verb, arg) = action.split(':', limit = 2).let { it[0] to it.getOrNull(1) }
            when (verb) {
                "next" -> shellNext()
                "previous" -> shellPrevious()
                "shuffle" -> shellSetShuffle(!shellStatusNow().shuffle)
                "repeat" -> shellSetRepeat(
                    when (shellStatusNow().repeat) {
                        "off" -> "all"
                        "all" -> "one"
                        else -> "off"
                    },
                )
                "forward", "back" -> {
                    val st = shellStatusNow()
                    val step = (arg?.toLongOrNull() ?: 10L) * 1000L
                    val to = st.positionMs.toLong() + if (verb == "forward") step else -step
                    val max = st.durationMs?.toLong() ?: Long.MAX_VALUE
                    shellSeek(to.coerceIn(0L, max).toULong())
                }
                "seek" -> {
                    val st = shellStatusNow()
                    val f = arg?.toDoubleOrNull()?.coerceIn(0.0, 1.0) ?: return
                    val d = st.durationMs?.toLong() ?: return
                    shellSeek((d * f).toLong().toULong())
                }
            }
        }.onFailure { Log.w("GeckoWidgets", "widget action $action failed", it) }
    }

    companion object {
        const val EXTRA_ACTION = "app.gecko.widget.ACTION"
    }
}

/** The screen that opens when a widget is added: pick a design, customise it. */
class WidgetSetupActivity : FlutterActivity() {
    private var widgetId = AppWidgetManager.INVALID_APPWIDGET_ID

    override fun onCreate(savedInstanceState: Bundle?) {
        widgetId = intent?.extras?.getInt(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
            ?: AppWidgetManager.INVALID_APPWIDGET_ID
        // Backing out leaves no widget behind.
        setResult(RESULT_CANCELED, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId))
        super.onCreate(savedInstanceState)
        if (widgetId == AppWidgetManager.INVALID_APPWIDGET_ID) finish()
    }

    override fun getDartEntrypointFunctionName(): String = "widgetSetupMain"

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.gecko/widgetSetup").setMethodCallHandler { call, result ->
            when (call.method) {
                "args" -> {
                    val (w, h) = WidgetHub.sizeDp(this, widgetId)
                    result.success(
                        mapOf(
                            "id" to widgetId,
                            "root" to WidgetHub.root(this).absolutePath,
                            "width" to w,
                            "height" to h,
                            "density" to resources.displayMetrics.density.toDouble(),
                        ),
                    )
                }
                "done" -> {
                    result.success(null)
                    if (call.arguments == true) {
                        setResult(RESULT_OK, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId))
                        WidgetHub.request(this, listOf(widgetId))
                    }
                    finish()
                }
                else -> result.notImplemented()
            }
        }
    }
}

object WidgetHub : CoreListener {
    private const val TAG = "GeckoWidgets"

    /** Redraw while playing this often (the tape on a cassette moves on). */
    private const val REDRAW_PLAYING_MS = 120_000L

    /** Move the progress bar this often while playing. */
    private const val PROGRESS_MS = 10_000L

    /** Close the drawing engine after this long with nothing to draw. */
    private const val IDLE_MS = 45_000L

    private const val ZONES = 12

    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    private var engine: FlutterEngine? = null
    private var channel: MethodChannel? = null
    private var ready = false
    private var busy = false
    private val pending = LinkedHashSet<Int>()
    private var listening = false
    private var playing = false

    /** The last picture of each widget, to move its progress bar and clean up. */
    private val shown = HashMap<Int, Shown>()

    private class Shown(val json: JSONObject, val frames: List<String>, val progress: JSONObject?)

    fun root(context: Context): File = File(context.filesDir, "widgets")

    private fun ids(): List<Int> = AppWidgetManager.getInstance(app)
        .getAppWidgetIds(ComponentName(app, GeckoWidgetProvider::class.java)).toList()

    fun request(context: Context, ids: List<Int>) {
        app = context.applicationContext
        main.post {
            listen()
            pending.addAll(ids)
            startEngine()
            pump()
        }
    }

    fun forget(context: Context, ids: List<Int>) {
        app = context.applicationContext
        main.post {
            for (id in ids) shown.remove(id)?.frames?.forEach { File(it).delete() }
            val f = File(root(app), "config.json")
            runCatching {
                if (!f.isFile) return@runCatching
                val j = JSONObject(f.readText())
                for (id in ids) j.remove(id.toString())
                f.writeText(j.toString())
            }
        }
    }

    /** Width and height in dp, as the launcher reports them (portrait). */
    fun sizeDp(context: Context, id: Int): Pair<Double, Double> {
        val o = AppWidgetManager.getInstance(context).getAppWidgetOptions(id)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            @Suppress("DEPRECATION")
            val sizes = o.getParcelableArrayList<SizeF>(AppWidgetManager.OPTION_APPWIDGET_SIZES)
            val s = sizes?.firstOrNull()
            if (s != null && s.width > 0 && s.height > 0) return s.width.toDouble() to s.height.toDouble()
        }
        val w = o.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 0)
        val h = o.getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 0)
        return (if (w > 0) w.toDouble() else 320.0) to (if (h > 0) h.toDouble() else 160.0)
    }

    private fun listen() {
        if (listening) return
        listening = runCatching { shellListen(this) }.isSuccess
        playing = runCatching { shellStatusNow().state == "playing" }.getOrDefault(false)
        if (playing) startTicking()
    }

    override fun onEvent(json: String) {
        val type = runCatching { JSONObject(json).optString("type") }.getOrNull() ?: return
        if (type !in REDRAW_EVENTS) return
        main.post {
            if (type == "state") {
                val now = runCatching { shellStatusNow().state == "playing" }.getOrDefault(false)
                if (now != playing) {
                    playing = now
                    if (now) startTicking() else stopTicking()
                }
            }
            // Several events arrive together on a song change: draw once.
            main.removeCallbacks(redrawAll)
            main.postDelayed(redrawAll, 250)
        }
    }

    private val redrawAll = Runnable {
        val all = ids()
        if (all.isEmpty()) return@Runnable
        pending.addAll(all)
        startEngine()
        pump()
    }

    private val tick = object : Runnable {
        var sinceRedraw = 0L
        override fun run() {
            if (!playing) return
            sinceRedraw += PROGRESS_MS
            if (sinceRedraw >= REDRAW_PLAYING_MS) {
                sinceRedraw = 0
                redrawAll.run()
            } else {
                moveProgress()
            }
            main.postDelayed(this, PROGRESS_MS)
        }
    }

    private fun startTicking() {
        main.removeCallbacks(tick)
        tick.sinceRedraw = 0
        main.postDelayed(tick, PROGRESS_MS)
    }

    private fun stopTicking() = main.removeCallbacks(tick)

    private fun startEngine() {
        main.removeCallbacks(closeEngine)
        if (engine != null) return
        try {
            val loader = FlutterInjector.instance().flutterLoader()
            loader.startInitialization(app)
            loader.ensureInitializationComplete(app, null)
            val e = FlutterEngine(app)
            val ch = MethodChannel(e.dartExecutor.binaryMessenger, "app.gecko/widgets")
            ch.setMethodCallHandler { call, result ->
                if (call.method == "ready") {
                    ready = true
                    result.success(null)
                    pump()
                } else {
                    result.notImplemented()
                }
            }
            e.dartExecutor.executeDartEntrypoint(DartExecutor.DartEntrypoint(loader.findAppBundlePath(), "widgetMain"))
            engine = e
            channel = ch
        } catch (t: Throwable) {
            Log.e(TAG, "could not start the widget engine", t)
        }
    }

    private val closeEngine = Runnable {
        if (busy || pending.isNotEmpty()) return@Runnable
        engine?.destroy()
        engine = null
        channel = null
        ready = false
    }

    private fun pump() {
        if (!ready || busy) return
        val id = pending.firstOrNull()
        if (id == null) {
            main.removeCallbacks(closeEngine)
            main.postDelayed(closeEngine, IDLE_MS)
            return
        }
        pending.remove(id)
        if (id !in ids()) {
            pump()
            return
        }
        busy = true
        val (w, h) = sizeDp(app, id)
        val args = mapOf(
            "id" to id,
            "root" to root(app).absolutePath,
            "width" to w,
            "height" to h,
            "density" to app.resources.displayMetrics.density.toDouble(),
            "nativeProgress" to (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S),
        )
        channel?.invokeMethod("render", args, object : MethodChannel.Result {
            override fun success(result: Any?) {
                busy = false
                runCatching { show(id, JSONObject(result as String), w, h) }
                    .onFailure { Log.e(TAG, "widget $id: could not show the picture", it) }
                pump()
            }

            override fun error(code: String, message: String?, details: Any?) {
                busy = false
                Log.e(TAG, "widget $id: $code $message")
                showMessage(id, "Gecko could not draw this widget. Tap to choose another.")
                pump()
            }

            override fun notImplemented() {
                busy = false
                pump()
            }
        }) ?: run { busy = false }
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(
        app, 0,
        Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun setup(id: Int): PendingIntent = PendingIntent.getActivity(
        app, id,
        Intent(app, WidgetSetupActivity::class.java)
            .putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id)
            .setData(Uri.parse("gecko-widget://setup/$id"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    /** A tap area's action, as a PendingIntent. */
    private fun action(id: Int, slot: Int, action: String): PendingIntent {
        val verb = action.substringBefore(':')
        return when (verb) {
            "playPause", "play", "pause" -> {
                val key = when (verb) {
                    "play" -> KeyEvent.KEYCODE_MEDIA_PLAY
                    "pause" -> KeyEvent.KEYCODE_MEDIA_PAUSE
                    else -> KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
                }
                // Through Media3, so playback starts its service and keeps
                // playing with the app closed.
                val i = Intent(Intent.ACTION_MEDIA_BUTTON)
                    .setComponent(ComponentName(app, MediaButtonReceiver::class.java))
                    .putExtra(Intent.EXTRA_KEY_EVENT, KeyEvent(KeyEvent.ACTION_DOWN, key))
                PendingIntent.getBroadcast(app, key, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            }
            "next", "previous", "shuffle", "repeat", "forward", "back", "seek" -> {
                val i = Intent(app, WidgetActionReceiver::class.java)
                    .putExtra(WidgetActionReceiver.EXTRA_ACTION, action)
                    .setData(Uri.parse("gecko-widget://action/$id/$slot"))
                PendingIntent.getBroadcast(app, id * 100 + slot, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            }
            "customise", "settings" -> setup(id)
            else -> openApp()
        }
    }

    private fun showMessage(id: Int, text: String) {
        val v = RemoteViews(app.packageName, R.layout.gecko_widget)
        v.setViewVisibility(R.id.widget_message, View.VISIBLE)
        v.setTextViewText(R.id.widget_message, text)
        v.setOnClickPendingIntent(R.id.widget_root, setup(id))
        AppWidgetManager.getInstance(app).updateAppWidget(id, v)
    }

    private fun show(id: Int, j: JSONObject, w: Double, h: Double) {
        if (j.optBoolean("empty")) {
            showMessage(id, "Get a widget design from the Gecko store. Tap to choose one.")
            return
        }
        val v = RemoteViews(app.packageName, R.layout.gecko_widget)
        val frames = j.getJSONArray("frames").let { a -> List(a.length()) { a.getString(it) } }
        v.removeAllViews(R.id.widget_frames)
        for (f in frames) {
            val frame = RemoteViews(app.packageName, R.layout.gecko_widget_frame)
            frame.setImageViewUri(R.id.widget_frame, ArtworkProvider.widgetUri(File(f).name))
            v.addView(R.id.widget_frames, frame)
        }
        v.setInt(R.id.widget_frames, "setFlipInterval", j.optInt("interval", 100))

        v.setOnClickPendingIntent(R.id.widget_root, openApp())
        var progress: JSONObject? = null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val zones = j.optJSONArray("zones")
            var slot = 0
            for (k in 0 until (zones?.length() ?: 0)) {
                val z = zones!!.getJSONObject(k)
                when (z.optString("kind")) {
                    "progress" -> if (progress == null) {
                        progress = z
                        place(v, R.id.widget_progress, z, w, h)
                        v.setColorStateList(R.id.widget_progress, "setProgressTintList", ColorStateList.valueOf(z.optInt("color", -1)))
                        v.setColorStateList(R.id.widget_progress, "setProgressBackgroundTintList", ColorStateList.valueOf(z.optInt("track", 0x38FFFFFF)))
                        // The bar is drawn as thick as asked, centred in its place.
                        val t = z.optDouble("thickness", 4.0).toFloat()
                        val top = (z.getDouble("top") + z.getDouble("height") / 2) * h - t / 2
                        v.setViewLayoutMargin(R.id.widget_progress, RemoteViews.MARGIN_TOP, top.toFloat(), TypedValue.COMPLEX_UNIT_DIP)
                        v.setViewLayoutHeight(R.id.widget_progress, t, TypedValue.COMPLEX_UNIT_DIP)
                        v.setViewVisibility(R.id.widget_progress, View.VISIBLE)
                    }
                    "tap" -> if (slot < ZONES) {
                        val zid = ZONE_IDS[slot]
                        place(v, zid, z, w, h)
                        v.setViewVisibility(zid, View.VISIBLE)
                        v.setOnClickPendingIntent(zid, action(id, slot, z.optString("action")))
                        slot++
                    }
                }
            }
        }
        setProgress(v, j.optLong("positionMs"), j.optLong("durationMs"))
        AppWidgetManager.getInstance(app).updateAppWidget(id, v)

        // The launcher has the new pictures' names; the ones before last can go.
        val before = shown.put(id, Shown(j, frames, progress))
        val keep = frames.toSet() + (before?.frames ?: emptyList())
        cleanFrames(id, keep)
    }

    private fun place(v: RemoteViews, viewId: Int, z: JSONObject, w: Double, h: Double) {
        val dip = TypedValue.COMPLEX_UNIT_DIP
        v.setViewLayoutMargin(viewId, RemoteViews.MARGIN_LEFT, (z.getDouble("left") * w).toFloat(), dip)
        v.setViewLayoutMargin(viewId, RemoteViews.MARGIN_TOP, (z.getDouble("top") * h).toFloat(), dip)
        v.setViewLayoutWidth(viewId, (z.getDouble("width") * w).toFloat(), dip)
        v.setViewLayoutHeight(viewId, (z.getDouble("height") * h).toFloat(), dip)
    }

    private fun setProgress(v: RemoteViews, positionMs: Long, durationMs: Long) {
        val p = if (durationMs > 0) (positionMs * 1000 / durationMs).toInt().coerceIn(0, 1000) else 0
        v.setProgressBar(R.id.widget_progress, 1000, p, false)
    }

    /** Move the progress bars without drawing new pictures. */
    private fun moveProgress() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
        val st = runCatching { shellStatusNow() }.getOrNull() ?: return
        val m = AppWidgetManager.getInstance(app)
        for ((id, s) in shown) {
            if (s.progress == null) continue
            val v = RemoteViews(app.packageName, R.layout.gecko_widget)
            setProgress(v, st.positionMs.toLong(), st.durationMs?.toLong() ?: 0L)
            m.partiallyUpdateAppWidget(id, v)
        }
    }

    private fun cleanFrames(id: Int, keep: Set<String>) {
        val dir = File(root(app), "frames")
        dir.listFiles()?.forEach { f ->
            if (f.name.startsWith("w$id-") && f.absolutePath !in keep) f.delete()
        }
        // Pictures of widgets that are gone.
        val live = ids().toSet()
        dir.listFiles()?.forEach { f ->
            val wid = f.name.removePrefix("w").substringBefore('-').toIntOrNull()
            if (wid != null && wid !in live) f.delete()
        }
    }

    private val REDRAW_EVENTS = setOf("state", "track-changed", "queue-changed", "modes-changed", "started", "library-changed")

    private val ZONE_IDS = intArrayOf(
        R.id.widget_zone0, R.id.widget_zone1, R.id.widget_zone2, R.id.widget_zone3,
        R.id.widget_zone4, R.id.widget_zone5, R.id.widget_zone6, R.id.widget_zone7,
        R.id.widget_zone8, R.id.widget_zone9, R.id.widget_zone10, R.id.widget_zone11,
    )
}
