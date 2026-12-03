package app.gecko.shell

import android.os.Bundle
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaConstants
import app.gecko.core.ShellNode
import app.gecko.core.shellBrowse
import app.gecko.core.shellQueueSongs
import app.gecko.core.shellSearch

/**
 * The library as Android Auto and other media browsers see it, built from
 * the core's browse API (P4.2). Every call reads the core directly, so the
 * car always shows what the phone's library holds right now.
 */
@OptIn(UnstableApi::class)
object LibraryTree {
    /** Android Auto asks for huge pages; the car shows far fewer. */
    private const val MAX_PAGE = 500

    private val tabs = listOf(
        "recent" to "Recently added",
        "albums" to "Albums",
        "artists" to "Artists",
        "tracks" to "Tracks",
    )

    fun root(): MediaItem = folder(MediaIds.ROOT, "Gecko", null, grid = false)

    fun children(parentId: String, page: Int, pageSize: Int): List<MediaItem> {
        val size = pageSize.coerceIn(1, MAX_PAGE)
        val offset = page.coerceAtLeast(0).toLong() * size
        if (parentId == MediaIds.ROOT) {
            if (page > 0) return emptyList()
            val counts = runCatching { shellBrowse("root", 0u, 10u).children.associate { it.id to it.subtitle } }
                .getOrDefault(emptyMap())
            return tabs.map { (id, title) ->
                folder(id, title, counts[id], grid = id == "recent" || id == "albums")
            }
        }
        val p = shellBrowse(parentId, offset.toULong(), size.toULong())
        val out = ArrayList<MediaItem>(p.children.size + 1)
        if (parentId == "tracks" && page == 0 && p.total > 0u) {
            out += shuffleAll(p.total)
        }
        p.children.forEachIndexed { i, node ->
            // Tracks play their whole album, artist or list from where they are.
            val id = if (node.id.startsWith("track:")) MediaIds.inContext(parentId, (offset + i).toInt()) else node.id
            out += item(id, node)
        }
        return out
    }

    fun item(mediaId: String): MediaItem? = runCatching {
        when {
            mediaId == MediaIds.ROOT -> root()
            mediaId == MediaIds.SHUFFLE_ALL -> shuffleAll(null)
            mediaId.startsWith("play|") -> {
                val parts = mediaId.split('|')
                val node = shellBrowse(parts[1], parts[2].toULong(), 1u).children.firstOrNull()
                node?.let { item(mediaId, it) }
            }
            mediaId.startsWith("queue|") -> {
                val i = MediaIds.queueIndex(mediaId) ?: return null
                queueItems().getOrNull(i)
            }
            tabs.any { it.first == mediaId } -> folder(mediaId, tabs.first { it.first == mediaId }.second, null, grid = false)
            else -> item(mediaId, shellBrowse(mediaId, 0u, 1u).node)
        }
    }.getOrNull()

    fun search(query: String, limit: Int): List<MediaItem> =
        runCatching { shellSearch(query, limit.coerceIn(1, 200).toUInt()) }
            .getOrDefault(emptyList())
            .map { item(it.id, it) }

    /** Resolve a voice request to something to play. */
    fun voice(query: String, focus: String?): String? {
        val found = runCatching { shellSearch(query, 20u) }.getOrDefault(emptyList())
        return MediaIds.pickVoice(query, MediaIds.focus(focus), found.map { it.id to it.title })
    }

    /** The core's queue as media items, for playback resumption. */
    fun queueItems(): List<MediaItem> =
        runCatching { shellQueueSongs() }.getOrDefault(emptyList()).mapIndexed { i, s ->
            val meta = MediaMetadata.Builder()
                .setTitle(s.title)
                .setArtist(s.artist)
                .setAlbumTitle(s.album)
                .setSubtitle(s.quality.ifEmpty { null })
                .setArtworkUri(ArtworkProvider.uri(s.artwork))
                .setIsBrowsable(false)
                .setIsPlayable(true)
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .apply { s.durationMs?.let { setDurationMs(it.toLong()) } }
                .build()
            MediaItem.Builder().setMediaId(MediaIds.queue(i, s.id)).setMediaMetadata(meta).build()
        }

    private fun item(id: String, n: ShellNode): MediaItem {
        val type = when (n.id.substringBefore(':')) {
            "album" -> MediaMetadata.MEDIA_TYPE_ALBUM
            "artist" -> MediaMetadata.MEDIA_TYPE_ARTIST
            "track" -> MediaMetadata.MEDIA_TYPE_MUSIC
            else -> MediaMetadata.MEDIA_TYPE_FOLDER_MIXED
        }
        val subtitle = listOfNotNull(n.subtitle, n.quality).joinToString(" · ").ifEmpty { null }
        val meta = MediaMetadata.Builder()
            .setTitle(n.title)
            .setSubtitle(subtitle)
            .setArtist(if (type == MediaMetadata.MEDIA_TYPE_MUSIC) n.subtitle else null)
            .setArtworkUri(ArtworkProvider.uri(n.artwork))
            .setIsBrowsable(n.browsable)
            .setIsPlayable(n.playable)
            .setMediaType(type)
            .apply { n.durationMs?.let { setDurationMs(it.toLong()) } }
            .setExtras(
                Bundle().apply {
                    // An artist's albums show as a grid; an album's tracks as a list.
                    putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
                    putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
                },
            )
            .build()
        return MediaItem.Builder().setMediaId(id).setMediaMetadata(meta).build()
    }

    private fun folder(id: String, title: String, subtitle: String?, grid: Boolean): MediaItem {
        val meta = MediaMetadata.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setIsBrowsable(true)
            .setIsPlayable(false)
            .setMediaType(MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)
            .setExtras(
                Bundle().apply {
                    putInt(
                        MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE,
                        if (grid) MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM else MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM,
                    )
                    putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
                },
            )
            .build()
        return MediaItem.Builder().setMediaId(id).setMediaMetadata(meta).build()
    }

    private fun shuffleAll(total: ULong?): MediaItem {
        val meta = MediaMetadata.Builder()
            .setTitle("Shuffle all")
            .setSubtitle(total?.let { "$it tracks" })
            .setIsBrowsable(false)
            .setIsPlayable(true)
            .setMediaType(MediaMetadata.MEDIA_TYPE_PLAYLIST)
            .build()
        return MediaItem.Builder().setMediaId(MediaIds.SHUFFLE_ALL).setMediaMetadata(meta).build()
    }
}
