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
 * Picks the output route and device format before each stream opens.
 *
 * Works the same way for every output: the phone's own DAC (headphone jack,
 * wired USB-C adapters that are just analog), external USB DACs and
 * Bluetooth. On Android 14+ it asks the system mixer which configurations
 * the device offers and chooses, in order:
 *
 * 1. a BIT_PERFECT mode at the track's own rate (samples reach the DAC
 *    untouched: no resampling, volume or effects), then
 * 2. a hi-res mixer mode at the track's own rate (no resampling; Android
 *    still applies volume),
 *
 * each with the deepest sample format the track needs: 32-bit integer for
 * integer sources (exact to the last bit), 32-bit float for float and lossy
 * ones, then 24-bit and 16-bit. Any rate the device offers works: 384 kHz,
 * 768 kHz and beyond pass straight through. The core then opens AAudio in exactly
 * that format. When nothing fits, playback still works through the normal
 * mixer and the panel says why.
 *
 * Bluetooth always re-encodes in the phone (SBC, AAC, aptX, LDAC...), so it
 * is never bit-perfect; the best it can do is hand the codec hi-res PCM.
 *
 * Streams reopen when outputs come and go, so the choice is made again.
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

    override fun prepare(sampleRate: UInt, channels: UShort, bitsPerSample: UShort, integer: Boolean): ShellRoute {
        val device = activeOutput()
        val kind = kindOf(device)
        val rate = sampleRate.toInt()
        val bits = bitsPerSample.toInt()
        val described = describe(device)
        if (device == null) {
            return ShellRoute(kind, false, "No output device found", "float", described)
        }
        if (Build.VERSION.SDK_INT < 34) {
            val why = if (kind == "bluetooth") BLUETOOTH_NOTE else
                "Choosing the device format needs Android 14 or newer; Android may resample"
            return ShellRoute(kind, false, why, "float", described)
        }
        return prepareMixer(device, kind, rate, channels.toInt(), bits, integer, described)
    }

    @TargetApi(34)
    private fun prepareMixer(
        device: AudioDeviceInfo,
        kind: String,
        rate: Int,
        channels: Int,
        bits: Int,
        integer: Boolean,
        described: String,
    ): ShellRoute {
        val mask = when (channels) {
            1 -> AudioFormat.CHANNEL_OUT_MONO
            2 -> AudioFormat.CHANNEL_OUT_STEREO
            else -> {
                clearPreferred()
                return ShellRoute(kind, false, "Hi-res modes support mono and stereo only", "float", described)
            }
        }
        val modes = try {
            audio.getSupportedMixerAttributes(device)
        } catch (e: Exception) {
            Log.w(TAG, "getSupportedMixerAttributes failed", e)
            emptyList()
        }
        val atRate = modes.filter { it.format.sampleRate == rate && it.format.channelMask == mask }
        val bitPerfect = atRate.filter { it.mixerBehavior == AudioMixerAttributes.MIXER_BEHAVIOR_BIT_PERFECT }
        val hiRes = atRate.filter { it.mixerBehavior == AudioMixerAttributes.MIXER_BEHAVIOR_DEFAULT }

        val pick = deepest(bitPerfect, bits, integer)?.let { it to true }
            ?: deepest(hiRes, bits, integer)?.let { it to false }
        if (pick == null) {
            clearPreferred()
            val offered = modes.map { it.format.sampleRate }.distinct().sorted()
            val why = when {
                kind == "bluetooth" -> BLUETOOTH_NOTE
                modes.isEmpty() -> "This output offers no selectable formats; Android mixes at its own rate"
                atRate.isEmpty() -> "No mode at $rate Hz (offers ${offered.joinToString { "${it / 1000.0} kHz" }}); Android resamples"
                else -> "No mode deep enough for $bits-bit audio at $rate Hz"
            }
            return ShellRoute(kind, false, why, "float", described)
        }
        val (mode, isBitPerfect) = pick
        val ok = try {
            audio.setPreferredMixerAttributes(media, device, mode)
        } catch (e: Exception) {
            Log.w(TAG, "setPreferredMixerAttributes failed", e)
            false
        }
        if (!ok) {
            return ShellRoute(kind, false, "Android refused the $rate Hz mode", "float", described)
        }
        preferredOn = device
        val format = shellFormat(mode.format.encoding)
        Log.i(TAG, "$kind ${device.productName}: $rate Hz $format bitPerfect=$isBitPerfect")
        val note = when {
            isBitPerfect -> null
            kind == "bluetooth" -> "Hi-res PCM at $rate Hz goes to the Bluetooth codec, which re-encodes it"
            else -> "Hi-res mixer at $rate Hz (no resampling); Android still applies volume"
        }
        return ShellRoute(kind, isBitPerfect, note, format, described)
    }

    /**
     * The deepest mode that carries the source exactly. Integer sources
     * prefer 32-bit integer (their samples are copied to the device as is;
     * float only holds 24 bits), float and lossy sources prefer float.
     * 24-bit modes take sources up to 24 bits, 16-bit modes only 16-bit (or
     * lossy) sources.
     */
    @TargetApi(34)
    private fun deepest(modes: List<AudioMixerAttributes>, bits: Int, integer: Boolean): AudioMixerAttributes? {
        fun find(encoding: Int) = modes.firstOrNull { it.format.encoding == encoding }
        val wide = if (integer) {
            find(AudioFormat.ENCODING_PCM_32BIT)
                ?: find(AudioFormat.ENCODING_PCM_FLOAT)?.takeIf { bits <= 24 }
        } else {
            find(AudioFormat.ENCODING_PCM_FLOAT) ?: find(AudioFormat.ENCODING_PCM_32BIT)
        }
        return wide
            ?: find(AudioFormat.ENCODING_PCM_24BIT_PACKED)?.takeIf { bits <= 24 }
            ?: find(AudioFormat.ENCODING_PCM_16BIT)?.takeIf { bits in 1..16 || bits == 0 }
            // A 32-bit integer source on a device without a 32-bit mode:
            // float or 24-bit still beats the resampling mixer.
            ?: find(AudioFormat.ENCODING_PCM_FLOAT)
            ?: find(AudioFormat.ENCODING_PCM_24BIT_PACKED)
    }

    private fun shellFormat(encoding: Int): String = when (encoding) {
        AudioFormat.ENCODING_PCM_16BIT -> "i16"
        AudioFormat.ENCODING_PCM_24BIT_PACKED -> "i24"
        AudioFormat.ENCODING_PCM_32BIT -> "i32"
        else -> "float"
    }

    private fun clearPreferred() {
        val device = preferredOn ?: return
        preferredOn = null
        if (Build.VERSION.SDK_INT >= 34) {
            runCatching { audio.clearPreferredMixerAttributes(media, device) }
        }
    }

    /** The device media is routed to right now. */
    private fun activeOutput(): AudioDeviceInfo? {
        if (Build.VERSION.SDK_INT >= 33) {
            val routed = runCatching { audio.getAudioDevicesForAttributes(media) }.getOrNull()?.firstOrNull()
            if (routed != null) {
                audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                    .firstOrNull { it.type == routed.type && it.address == routed.address }
                    ?.let { return it }
            }
        }
        // Older Android: the usual priority order.
        val outputs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        val order = listOf(
            AudioDeviceInfo.TYPE_USB_DEVICE,
            AudioDeviceInfo.TYPE_USB_HEADSET,
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
            AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
        )
        return order.firstNotNullOfOrNull { t -> outputs.firstOrNull { it.type == t } } ?: outputs.firstOrNull()
    }

    private fun kindOf(device: AudioDeviceInfo?): String = when (device?.type) {
        AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET -> "usb"
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET,
        AudioDeviceInfo.TYPE_LINE_ANALOG -> "wired"
        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLE_HEADSET,
        AudioDeviceInfo.TYPE_BLE_SPEAKER -> "bluetooth"
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> "speaker"
        null -> "none"
        else -> "other"
    }

    /** Name plus the rates and depths the device reports, for the panel. */
    private fun describe(device: AudioDeviceInfo?): String {
        device ?: return ""
        val rates = device.sampleRates.filter { it > 0 }.sorted()
        val maxRate = rates.maxOrNull()
        val depths = device.encodings.toList().mapNotNull {
            when (it) {
                AudioFormat.ENCODING_PCM_16BIT -> 16
                AudioFormat.ENCODING_PCM_24BIT_PACKED -> 24
                AudioFormat.ENCODING_PCM_32BIT, AudioFormat.ENCODING_PCM_FLOAT -> 32
                else -> null
            }
        }.distinct().sorted()
        val caps = buildList {
            if (maxRate != null) add("up to ${maxRate / 1000.0} kHz")
            if (depths.isNotEmpty()) add(depths.joinToString("/") + "-bit")
        }
        val name = device.productName?.toString()?.takeIf { it.isNotBlank() } ?: kindOf(device)
        return if (caps.isEmpty()) name else "$name (${caps.joinToString(", ")})"
    }

    private companion object {
        const val TAG = "OutputRoutes"
        const val BLUETOOTH_NOTE =
            "Bluetooth re-encodes audio in the phone (LDAC up to 24-bit/96 kHz, aptX HD 24-bit/48 kHz, " +
                "AAC and SBC 16-bit). Choose LDAC and \"best quality\" in Developer options for hi-res."
    }
}
