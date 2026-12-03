package app.gecko.shell

import android.app.Application
import android.util.Log
import app.gecko.core.shellStartCore

/**
 * Starts the Rust core from Kotlin as soon as the process starts, before any
 * Flutter engine exists. This is the same path Android Auto and the Media3
 * session use for a headless start; Flutter attaches to this core later.
 */
class GeckoApp : Application() {
    override fun onCreate() {
        super.onCreate()
        GeckoShell.startHeadless(this)
    }
}

object GeckoShell {
    private const val TAG = "GeckoShell"

    /** Kept alive for the whole process: it listens to the core. */
    private var focus: AudioFocus? = null

    fun coreDir(app: Application): String = app.filesDir.resolve("core").absolutePath

    fun startHeadless(app: Application) {
        try {
            val status = shellStartCore(coreDir(app), "kotlin-headless")
            Log.i(TAG, "core ${status.version} started by ${status.startedBy}, ${status.trackCount} tracks")
            AudioFocus(app).also { focus = it }.start()
        } catch (e: Throwable) {
            // Never crash the process here; the UI shows the error when it attaches.
            Log.e(TAG, "core failed to start headless", e)
        }
    }
}
