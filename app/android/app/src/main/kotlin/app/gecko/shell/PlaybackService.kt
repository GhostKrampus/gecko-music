package app.gecko.shell

import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import app.gecko.core.shellRestoreSession
import app.gecko.core.shellStatusNow
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import java.util.concurrent.Executors

/**
 * Keeps playback alive in the background and serves the library to Android
 * Auto (P4.1, P4.2). The core keeps playing in Rust; this service holds the
 * media session that mirrors it and answers browse, search and voice
 * requests from the core's library. It starts the core itself, so the car,
 * the lockscreen or a Bluetooth play button work with the app closed.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null

    /** Library reads run here, off the main thread. */
    private val io = MoreExecutors.listeningDecorator(Executors.newSingleThreadExecutor())

    override fun onCreate() {
        super.onCreate()
        GeckoShell.startHeadless(application)
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        session = MediaLibrarySession.Builder(this, CorePlayer(Looper.getMainLooper()), Callback())
            .setSessionActivity(open)
            .build()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onTaskRemoved(rootIntent: Intent?) {
        val player = session?.player
        if (player == null || !player.playWhenReady || player.mediaItemCount == 0) {
            stopSelf()
        }
    }

    override fun onDestroy() {
        session?.run {
            player.release()
            release()
        }
        session = null
        io.shutdown()
        super.onDestroy()
    }

    private inner class Callback : MediaLibrarySession.Callback {
        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            val extras = Bundle().apply { putBoolean(SEARCH_SUPPORTED, true) }
            val rootParams = LibraryParams.Builder().setExtras(extras).build()
            return Futures.immediateFuture(LibraryResult.ofItem(LibraryTree.root(), rootParams))
        }

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = io.submit<LibraryResult<ImmutableList<MediaItem>>> {
            runCatching { LibraryTree.children(parentId, page, pageSize) }.fold(
                { LibraryResult.ofItemList(it, params) },
                { LibraryResult.ofError(LibraryResult.RESULT_ERROR_BAD_VALUE) },
            )
        }

        override fun onGetItem(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> = io.submit<LibraryResult<MediaItem>> {
            LibraryTree.item(mediaId)?.let { LibraryResult.ofItem(it, null) }
                ?: LibraryResult.ofError(LibraryResult.RESULT_ERROR_BAD_VALUE)
        }

        override fun onSearch(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> {
            io.execute {
                val count = LibraryTree.search(query, SEARCH_LIMIT).size
                session.notifySearchResultChanged(browser, query, count, params)
            }
            return Futures.immediateFuture(LibraryResult.ofVoid())
        }

        override fun onGetSearchResult(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = io.submit<LibraryResult<ImmutableList<MediaItem>>> {
            val all = LibraryTree.search(query, SEARCH_LIMIT)
            val size = pageSize.coerceAtLeast(1)
            val from = (page.coerceAtLeast(0).toLong() * size).coerceAtMost(all.size.toLong()).toInt()
            LibraryResult.ofItemList(all.subList(from, (from + size).coerceAtMost(all.size)), params)
        }

        /**
         * Items from a browser or a voice request. A voice request comes as
         * an item with only a search query ("play Radiohead"), which is
         * resolved here against the library. Everything else keeps its id;
         * [CorePlayer] turns ids into play commands.
         */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = io.submit<MutableList<MediaItem>> {
            mediaItems.mapNotNull { item ->
                val query = item.requestMetadata.searchQuery
                if (query != null) {
                    val focus = item.requestMetadata.extras?.getString(FOCUS_EXTRA)
                    LibraryTree.voice(query, focus)?.let { id -> LibraryTree.item(id) ?: MediaItem.Builder().setMediaId(id).build() }
                } else if (item.mediaId.isNotEmpty()) {
                    LibraryTree.item(item.mediaId) ?: item
                } else {
                    null
                }
            }.toMutableList()
        }

        /**
         * The lockscreen, a Bluetooth play button or the car asks to resume
         * after the process was gone. The core brings back the last queue
         * paused where it was; hand it to Media3 as it is.
         */
        override fun onPlaybackResumption(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> = io.submit<MediaSession.MediaItemsWithStartPosition> {
            runCatching { shellRestoreSession() }
            val items = LibraryTree.queueItems()
            val status = runCatching { shellStatusNow() }.getOrNull()
            if (items.isEmpty() || status == null) {
                throw IllegalStateException("nothing to resume")
            }
            MediaSession.MediaItemsWithStartPosition(
                items,
                (status.index?.toInt() ?: 0).coerceIn(0, items.size - 1),
                status.positionMs.toLong(),
            )
        }
    }

    private companion object {
        const val SEARCH_LIMIT = 50
        const val SEARCH_SUPPORTED = "android.media.browse.SEARCH_SUPPORTED"
        /** android.provider.MediaStore.EXTRA_MEDIA_FOCUS */
        const val FOCUS_EXTRA = "android.intent.extra.focus"
    }
}
