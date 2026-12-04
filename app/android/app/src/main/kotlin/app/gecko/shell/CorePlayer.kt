package app.gecko.shell

import android.os.Bundle
import android.os.Looper
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import app.gecko.core.CoreListener
import app.gecko.core.ShellSong
import app.gecko.core.ShellStatus
import app.gecko.core.shellListen
import app.gecko.core.shellNext
import app.gecko.core.shellPause
import app.gecko.core.shellPlay
import app.gecko.core.shellPlayIndex
import app.gecko.core.shellPlayNode
import app.gecko.core.shellPrevious
import app.gecko.core.shellQueueSongs
import app.gecko.core.shellSeek
import app.gecko.core.shellSetRepeat
import app.gecko.core.shellSetShuffle
import app.gecko.core.shellStatusNow
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import org.json.JSONObject

/**
 * A Media3 player that plays nothing itself: it mirrors the Rust core and
 * forwards commands to it (P4.1). The notification, lockscreen, headset
 * buttons, Bluetooth controls and Android Auto all talk to this, so they
 * show exactly what the core is doing, one event behind at most (P4.3).
 */
@OptIn(UnstableApi::class)
class CorePlayer(looper: Looper) : SimpleBasePlayer(looper), CoreListener {
    private val handler = android.os.Handler(looper)
    private var status: ShellStatus? = null
    private var songs: List<ShellSong> = emptyList()

    init {
        refresh(songs = true)
        shellListen(this)
    }

    /** Core event (any thread): re-read state on the player's thread. */
    override fun onEvent(json: String) {
        val type = runCatching { JSONObject(json).optString("type") }.getOrNull()
        if (type == "position") return // Media3 extrapolates position itself.
        // Titles and covers only change with the queue or the library.
        val songs = type in SONG_EVENTS
        handler.post {
            refresh(songs)
            invalidateState()
        }
    }

    private fun refresh(songs: Boolean) {
        status = runCatching { shellStatusNow() }.getOrNull()
        if (songs || this.songs.size != status?.queueLen?.toInt()) {
            this.songs = runCatching { shellQueueSongs() }.getOrDefault(emptyList())
        }
    }

    override fun getState(): State {
        val s = status
        val builder = State.Builder().setAvailableCommands(COMMANDS)
        if (s == null || songs.isEmpty()) {
            return builder.setPlaybackState(Player.STATE_IDLE).build()
        }
        val currentIndex = (s.index?.toInt() ?: 0).coerceIn(0, songs.size - 1)
        val playlist = songs.mapIndexed { i, song ->
            val metadata = MediaMetadata.Builder()
                .setTitle(song.title)
                .setArtist(song.artist)
                .setAlbumTitle(song.album)
                // The quality badge ("FLAC 24/192", "DSD128") shows under the title.
                .setSubtitle(song.quality.ifEmpty { null })
                .setArtworkUri(ArtworkProvider.uri(song.artwork))
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .setIsPlayable(true)
                .setIsBrowsable(false)
                .setExtras(Bundle().apply { putString("quality", song.quality) })
                .build()
            val duration = if (i == currentIndex) s.durationMs ?: song.durationMs else song.durationMs
            MediaItemData.Builder("$i:${song.id}")
                .setMediaItem(
                    MediaItem.Builder().setMediaId(MediaIds.queue(i, song.id)).setMediaMetadata(metadata).build(),
                )
                .apply { if (duration != null) setDurationUs(duration.toLong() * 1000) }
                .build()
        }
        val playing = s.state == "playing" || s.state == "loading"
        return builder
            .setPlaylist(playlist)
            .setCurrentMediaItemIndex(currentIndex)
            .setPlaybackState(MediaIds.playbackState(s.state))
            .setPlayWhenReady(playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setContentPositionMs(s.positionMs.toLong())
            .setShuffleModeEnabled(s.shuffle)
            .setRepeatMode(MediaIds.repeatMode(s.repeat))
            .build()
    }

    /**
     * Run a media command. A failure (a bad index, the core not running) is
     * logged and handed to Media3 as a failed future, like the other shell
     * classes report theirs.
     */
    private fun done(block: () -> Unit): ListenableFuture<*> {
        val result = runCatching(block)
        refresh(songs = false)
        return result.fold(
            onSuccess = { Futures.immediateVoidFuture() },
            onFailure = {
                Log.w(TAG, "media command failed", it)
                Futures.immediateFailedFuture<Unit>(it)
            },
        )
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean) =
        done { if (playWhenReady) shellPlay() else shellPause() }

    override fun handleStop() = done { shellPause() }

    // The core is always ready; resuming a restored queue needs no prepare.
    override fun handlePrepare() = done {}

    override fun handleSetShuffleModeEnabled(shuffleModeEnabled: Boolean) =
        done { shellSetShuffle(shuffleModeEnabled) }

    override fun handleSetRepeatMode(repeatMode: Int) =
        done { shellSetRepeat(MediaIds.repeatName(repeatMode)) }

    /**
     * A browser or voice request chose something to play. Library ids become
     * a play command; queue ids (from playback resumption) point at entries
     * the core already holds.
     */
    override fun handleSetMediaItems(mediaItems: MutableList<MediaItem>, startIndex: Int, startPositionMs: Long) = done {
        val first = mediaItems.getOrNull(startIndex.coerceAtLeast(0)) ?: mediaItems.firstOrNull() ?: return@done
        val queued = MediaIds.queueIndex(first.mediaId)
        if (queued != null) {
            if (queued != status?.index?.toInt()) shellPlayIndex(queued.toUInt())
            if (startPositionMs > 0) shellSeek(startPositionMs.toULong())
            return@done
        }
        val play = MediaIds.play(first.mediaId) ?: return@done
        shellPlayNode(play.node, play.start.toUInt(), play.shuffle)
    }

    // Queue editing stays in the app; car and lockscreen controllers don't edit.
    override fun handleAddMediaItems(index: Int, mediaItems: MutableList<MediaItem>) = done {}
    override fun handleRemoveMediaItems(fromIndex: Int, toIndex: Int) = done {}
    override fun handleMoveMediaItems(fromIndex: Int, toIndex: Int, newIndex: Int) = done {}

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

    private companion object {
        const val TAG = "CorePlayer"

        val SONG_EVENTS = setOf("queue-changed", "track-changed", "library-changed", "started")

        val COMMANDS: Player.Commands = Player.Commands.Builder()
            .addAll(
                Player.COMMAND_PLAY_PAUSE,
                Player.COMMAND_PREPARE,
                Player.COMMAND_STOP,
                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_NEXT,
                Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_PREVIOUS,
                Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                Player.COMMAND_SEEK_TO_MEDIA_ITEM,
                Player.COMMAND_SET_SHUFFLE_MODE,
                Player.COMMAND_SET_REPEAT_MODE,
                Player.COMMAND_SET_MEDIA_ITEM,
                Player.COMMAND_CHANGE_MEDIA_ITEMS,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM,
                Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_METADATA,
            )
            .build()
    }
}
