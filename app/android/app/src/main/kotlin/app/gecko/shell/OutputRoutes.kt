package app.gecko.shell

import android.annotation.TargetApi
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioMixerAttributes
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import app.gecko.core.RouteProvider
import app.gecko.core.ShellRoute
import app.gecko.core.shellReroute
import app.gecko.core.shellSetRouteProvider

/**
 * Picks the output route before each stream opens (P2.1, P2.2).
 *
 * With a USB DAC on Android 14+, asks the system mixer for a BIT_PERFECT
 * configuration at the track's own rate and channel count. The core then
 * opens AAudio in exactly that format, so samples reach the DAC untouched
 * (no resampling, no volume, no effects). Everywhere else it says why the
 * output is not bit-perfect, for the output panel.
 *
 * Also reopens the stream when outputs come and go (DAC plugged in,
 * headphones), so the decision is made again for the new route.
 */
class OutputRoutes(context: Context) : RouteProvider {
    private val audio = context.applicationContext.getSystemService(AudioManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private var preferredOn: AudioDeviceInfo? = null

    private val media = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()

    private val devices = object : AudioDeviceCallback() {
        private var ready = false

        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
            // The first call lists what is already connected; ignore it.
            if (!ready) {
                ready = true
                return
            }
            if (added.any { it.isSink }) reroute("added")
        }

        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
            if (removed.any { it.isSink }) reroute("removed")
        }
    }

    fun start() {
        shellSetRouteProvider(this)
        audio.registerAudioDeviceCallback(devices, main)
    }

    private fun reroute(why: String) {
        Log.i(TAG, "output device $why: reopening the stream")
        runCatching { shellReroute() }.onFailure { Log.w(TAG, "reroute failed", it) }
    }

    override fun prepare(sampleRate: UInt, channels: UShort, bitsPerSample: UShort): ShellRoute {
        val outputs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        val usb = outputs.firstOrNull {
            it.type == AudioDeviceInfo.TYPE_USB_DEVICE || it.type == AudioDeviceInfo.TYPE_USB_HEADSET
        }
        val route = routeName(usb, outputs)
        if (usb == null) {
            clearPreferred()
            return ShellRoute(route, false, "Bit-perfect needs a USB DAC; output is $route", "float")
        }
        if (Build.VERSION.SDK_INT < 34) {
            return ShellRoute(route, false, "Bit-perfect USB needs Android 14 or newer", "float")
        }
        return prepareUsb(usb, sampleRate.toInt(), channels.toInt(), bitsPerSample.toInt())
    }

    @TargetApi(34)
    private fun prepareUsb(usb: AudioDeviceInfo, rate: Int, channels: Int, bits: Int): ShellRoute {
        val mask = when (channels) {
            1 -> AudioFormat.CHANNEL_OUT_MONO
            2 -> AudioFormat.CHANNEL_OUT_STEREO
            else -> {
                clearPreferred()
                return ShellRoute("usb", false, "Bit-perfect supports mono and stereo only", "float")
            }
        }
        val modes = try {
            audio.getSupportedMixerAttributes(usb)
        } catch (e: Exception) {
            Log.w(TAG, "getSupportedMixerAttributes failed", e)
            emptyList()
        }
        val bitPerfect = modes.filter {
            it.mixerBehavior == AudioMixerAttributes.MIXER_BEHAVIOR_BIT_PERFECT &&
                it.format.sampleRate == rate &&
                it.format.channelMask == mask
        }
        // Float carries 16- and 24-bit samples exactly; 16-bit output only
        // works losslessly for 16-bit (or lossy) sources.
        val float = bitPerfect.firstOrNull { it.format.encoding == AudioFormat.ENCODING_PCM_FLOAT }
        val pcm16 = bitPerfect.firstOrNull { it.format.encoding == AudioFormat.ENCODING_PCM_16BIT }
        val (choice, format) = when {
            float != null -> float to "float"
            pcm16 != null && bits <= 16 -> pcm16 to "i16"
            else -> {
                clearPreferred()
                val why = if (bitPerfect.isEmpty()) {
                    "This phone or DAC has no bit-perfect mode at $rate Hz"
                } else {
                    "The DAC's bit-perfect mode at $rate Hz cannot carry $bits-bit audio"
                }
                return ShellRoute("usb", false, why, "float")
            }
        }
        val ok = try {
            audio.setPreferredMixerAttributes(media, usb, choice)
        } catch (e: Exception) {
            Log.w(TAG, "setPreferredMixerAttributes failed", e)
            false
        }
        if (!ok) {
            return ShellRoute("usb", false, "Android refused the bit-perfect mode", "float")
        }
        preferredOn = usb
        Log.i(TAG, "bit-perfect: $rate Hz, $channels ch, $format on ${usb.productName}")
        return ShellRoute("usb", true, null, format)
    }

    private fun clearPreferred() {
        val device = preferredOn ?: return
        preferredOn = null
        if (Build.VERSION.SDK_INT >= 34) {
            runCatching { audio.clearPreferredMixerAttributes(media, device) }
        }
    }

    private fun routeName(usb: AudioDeviceInfo?, outputs: Array<AudioDeviceInfo>): String {
        if (usb != null) return "usb"
        val types = outputs.map { it.type }.toSet()
        return when {
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP in types -> "bluetooth"
            Build.VERSION.SDK_INT >= 31 && AudioDeviceInfo.TYPE_BLE_HEADSET in types -> "bluetooth"
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES in types ||
                AudioDeviceInfo.TYPE_WIRED_HEADSET in types -> "wired"
            else -> "speaker"
        }
    }

    private companion object {
        const val TAG = "OutputRoutes"
    }
}
