package app.gecko.shell

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import app.gecko.core.CoreListener
import app.gecko.core.shellListen
import app.gecko.core.shellPause
import app.gecko.core.shellPlay
import org.json.JSONObject

/**
 * Plays nicely with the rest of the phone (P1.5): asks for audio focus while
 * playing, pauses for calls, alarms and other apps, resumes after short
 * interruptions, and pauses when headphones or Bluetooth disconnect.
 * Ducking under navigation prompts is done by the system.
 */
class AudioFocus(context: Context) : CoreListener {
    private val app = context.applicationContext
    private val audio = app.getSystemService(AudioManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private var hasFocus = false
    private var resumeOnGain = false
    private var noisyRegistered = false

    private val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build(),
        )
        .setOnAudioFocusChangeListener({ change -> onFocusChange(change) }, main)
        .build()

    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
                Log.i(TAG, "audio becoming noisy: pausing")
                runCatching { shellPause() }
            }
        }
    }

    fun start() {
        shellListen(this)
    }

    override fun onEvent(json: String) {
        val event = runCatching { JSONObject(json) }.getOrNull() ?: return
        if (event.optString("type") != "state") return
        val state = event.optString("state")
        main.post {
            when (state) {
                "playing", "loading" -> onPlaying()
                "paused" -> unregisterNoisy()
                "idle", "ended" -> {
                    unregisterNoisy()
                    abandon()
                }
            }
        }
    }

    private fun onPlaying() {
        if (!hasFocus) {
            val result = audio.requestAudioFocus(request)
            hasFocus = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
            if (!hasFocus) {
                Log.i(TAG, "audio focus refused (call in progress?): pausing")
                runCatching { shellPause() }
                return
            }
        }
        resumeOnGain = false
        registerNoisy()
    }

    private fun onFocusChange(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                hasFocus = false
                resumeOnGain = false
                runCatching { shellPause() }
                audio.abandonAudioFocusRequest(request)
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                // A call or alarm: pause now, resume when it ends.
                resumeOnGain = true
                runCatching { shellPause() }
            }
            AudioManager.AUDIOFOCUS_GAIN -> {
                hasFocus = true
                if (resumeOnGain) {
                    resumeOnGain = false
                    runCatching { shellPlay() }
                }
            }
        }
    }

    private fun abandon() {
        if (hasFocus) {
            audio.abandonAudioFocusRequest(request)
            hasFocus = false
        }
        resumeOnGain = false
    }

    private fun registerNoisy() {
        if (!noisyRegistered) {
            val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
            if (Build.VERSION.SDK_INT >= 33) {
                // System broadcasts still arrive with NOT_EXPORTED.
                app.registerReceiver(noisy, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                app.registerReceiver(noisy, filter)
            }
            noisyRegistered = true
        }
    }

    private fun unregisterNoisy() {
        if (noisyRegistered) {
            runCatching { app.unregisterReceiver(noisy) }
            noisyRegistered = false
        }
    }

    private companion object {
        const val TAG = "AudioFocus"
    }
}
