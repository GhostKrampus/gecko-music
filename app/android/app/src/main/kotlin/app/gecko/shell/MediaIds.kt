package app.gecko.shell

/**
 * Media ids the shell gives Android Auto and other media browsers, and what
 * playing each one means. Pure Kotlin, so it is unit tested on the JVM.
 *
 * - Library nodes keep the core's own ids: `recent`, `albums`, `artists`,
 *   `tracks`, `album:<id>`, `artist:<id>`, `track:<id>`.
 * - A track listed inside an album, artist or "tracks" is
 *   `play|<context>|<index>`: playing it plays the whole context from there.
 * - `shuffle:<node>` plays a node shuffled ("Shuffle all").
 * - `queue|<index>|<entry>` is an entry already in the core's queue
 *   (playback resumption hands these back).
 */
object MediaIds {
    const val ROOT = "root"
    const val SHUFFLE_ALL = "shuffle:tracks"

    /** What to tell the core to play. */
    data class Play(val node: String, val start: Int, val shuffle: Boolean)

    fun inContext(context: String, index: Int): String = "play|$context|$index"

    fun queue(index: Int, entry: String): String = "queue|$index|$entry"

    /** The queue position of a `queue|` id, else null. */
    fun queueIndex(mediaId: String): Int? {
        if (!mediaId.startsWith("queue|")) return null
        return mediaId.split('|', limit = 3).getOrNull(1)?.toIntOrNull()?.takeIf { it >= 0 }
    }

    private val playableKinds = setOf("album", "artist", "track")

    /** The play request for a media id, or null if it can't be played. */
    fun play(mediaId: String): Play? {
        if (mediaId.startsWith("play|")) {
            val parts = mediaId.split('|')
            if (parts.size != 3) return null
            val start = parts[2].toIntOrNull()?.takeIf { it >= 0 } ?: return null
            return if (isPlayableNode(parts[1])) Play(parts[1], start, false) else null
        }
        if (mediaId.startsWith("shuffle:")) {
            val node = mediaId.removePrefix("shuffle:")
            return if (isPlayableNode(node)) Play(node, 0, true) else null
        }
        return if (isPlayableNode(mediaId)) Play(mediaId, 0, false) else null
    }

    private fun isPlayableNode(id: String): Boolean {
        if (id == "tracks") return true
        val kind = id.substringBefore(':', "")
        val num = id.substringAfter(':', "")
        return kind in playableKinds && num.toLongOrNull() != null
    }

    /** What a voice request is about, from Android's media focus extra. */
    enum class Focus { ANY, ARTIST, ALBUM, TRACK }

    fun focus(extra: String?): Focus = when (extra) {
        "vnd.android.cursor.item/artist" -> Focus.ARTIST
        "vnd.android.cursor.item/album" -> Focus.ALBUM
        "vnd.android.cursor.item/audio" -> Focus.TRACK
        else -> Focus.ANY
    }

    private fun kindOf(id: String): Focus = when (id.substringBefore(':')) {
        "artist" -> Focus.ARTIST
        "album" -> Focus.ALBUM
        "track" -> Focus.TRACK
        else -> Focus.ANY
    }

    /**
     * Pick what a voice request plays from search results (`id` to title, in
     * the core's order: artists, albums, tracks). An empty query ("play
     * music on Gecko") shuffles everything. Exact title matches win, then
     * the asked-for kind, then the core's order.
     */
    fun pickVoice(query: String, focus: Focus, results: List<Pair<String, String>>): String? {
        val q = query.trim()
        if (q.isEmpty()) return SHUFFLE_ALL
        if (results.isEmpty()) return null
        fun score(r: Pair<String, String>): Int {
            var s = 0
            if (r.second.equals(q, ignoreCase = true)) s += 4
            if (focus != Focus.ANY && kindOf(r.first) == focus) s += 2
            return s
        }
        // maxBy keeps the first of equal scores, so the core's order breaks ties.
        return results.maxBy(::score).first
    }

    /** The core's state name as a Media3 playback state. */
    fun playbackState(state: String): Int = when (state) {
        "loading" -> androidx.media3.common.Player.STATE_BUFFERING
        "playing", "paused" -> androidx.media3.common.Player.STATE_READY
        "ended" -> androidx.media3.common.Player.STATE_ENDED
        else -> androidx.media3.common.Player.STATE_IDLE
    }

    fun repeatMode(repeat: String): Int = when (repeat) {
        "one" -> androidx.media3.common.Player.REPEAT_MODE_ONE
        "all" -> androidx.media3.common.Player.REPEAT_MODE_ALL
        else -> androidx.media3.common.Player.REPEAT_MODE_OFF
    }

    fun repeatName(mode: Int): String = when (mode) {
        androidx.media3.common.Player.REPEAT_MODE_ONE -> "one"
        androidx.media3.common.Player.REPEAT_MODE_ALL -> "all"
        else -> "off"
    }
}
