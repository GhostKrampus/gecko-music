package app.gecko.shell

import android.os.Looper
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import app.gecko.core.CoreListener
import app.gecko.core.ShellStatus
import app.gecko.core.shellListen
import app.gecko.core.shellNext
import app.gecko.core.shellPause
import app.gecko.core.shellPlay
import app.gecko.core.shellPlayIndex
import app.gecko.core.shellPrevious
import app.gecko.core.shellQueueIds
import app.gecko.core.shellSeek
import app.gecko.core.shellStatusNow
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import org.json.JSONObject

/**
 * A Media3 player that plays nothing itself: it mirrors the Rust core and
 * forwards commands to it (P4.1). The notification, lockscreen, headset
 * buttons, Bluetooth controls and (later) Android Auto all talk to this.
 */
@OptIn(UnstableApi::class)
class CorePlayer(looper: Looper) : SimpleBasePlayer(looper), CoreListener {
    private val handler = android.os.Handler(looper)
    private var status: ShellStatus? = null
    private var queue: List<String> = emptyList()

    init {
        refresh()
        shellListen(this)
    }

    /** Core event (any thread): re-read state on the player's thread. */
    override fun onEvent(json: String) {
        val type = runCatching { JSONObject(json).optString("type") }.getOrNull()
        if (type == "position") return // Media3 extrapolates position itself.
        handler.post {
            refresh()
            invalidateState()
        }
    }

    private fun refresh() {
        status = runCatching { shellStatusNow() }.getOrNull()
        queue = runCatching { shellQueueIds() }.getOrDefault(emptyList())
    }

    override fun getState(): State {
        val s = status
        val commands = Player.Commands.Builder()
            .addAll(
                Player.COMMAND_PLAY_PAUSE,
                Player.COMMAND_STOP,
                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_NEXT,
                Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_PREVIOUS,
                Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_MEDIA_ITEM,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM,
                Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_METADATA,
            )
            .build()
        val builder = State.Builder().setAvailableCommands(commands)
        if (s == null || queue.isEmpty()) {
            return builder.setPlaybackState(Player.STATE_IDLE).build()
        }
        val playlist = queue.mapIndexed { i, id ->
            val current = s.index?.toInt() == i
            val metadata = MediaMetadata.Builder()
                .setTitle(displayTitle(id))
                .setArtist("Gecko")
                .build()
            MediaItemData.Builder("$i:$id")
                .setMediaItem(MediaItem.Builder().setMediaId(id).setMediaMetadata(metadata).build())
                .apply {
                    val d = if (current) s.durationMs else null
                    if (d != null) setDurationUs(d.toLong() * 1000)
                }
                .build()
        }
        val playbackState = when (s.state) {
            "loading" -> Player.STATE_BUFFERING
            "playing", "paused" -> Player.STATE_READY
            "ended" -> Player.STATE_ENDED
            else -> Player.STATE_IDLE
        }
        val playing = s.state == "playing" || s.state == "loading"
        return builder
            .setPlaylist(playlist)
            .setCurrentMediaItemIndex((s.index?.toInt() ?: 0).coerceIn(0, playlist.size - 1))
            .setPlaybackState(playbackState)
            .setPlayWhenReady(playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setContentPositionMs(s.positionMs.toLong())
            .setShuffleModeEnabled(s.shuffle)
            .setRepeatMode(
                when (s.repeat) {
                    "one" -> Player.REPEAT_MODE_ONE
                    "all" -> Player.REPEAT_MODE_ALL
                    else -> Player.REPEAT_MODE_OFF
                },
            )
            .build()
    }

    private fun displayTitle(id: String): String =
        id.substringAfterLast('/').substringAfterLast(':').ifEmpty { id }

    private fun done(block: () -> Unit): ListenableFuture<*> {
        runCatching(block)
        refresh()
        return Futures.immediateVoidFuture()
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean) =
        done { if (playWhenReady) shellPlay() else shellPause() }

    override fun handleStop() = done { shellPause() }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int) = done {
        val current = status?.index?.toInt() ?: 0
        when (seekCommand) {
            Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> shellNext()
            Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> shellPrevious()
            else -> {
                if (mediaItemIndex != current && mediaItemIndex >= 0) {
                    shellPlayIndex(mediaItemIndex.toUInt())
                }
                if (positionMs > 0 || mediaItemIndex == current) {
                    shellSeek(positionMs.coerceAtLeast(0).toULong())
                }
            }
        }
    }
}
