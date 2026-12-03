package app.gecko.shell

import androidx.media3.common.Player
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MediaIdsTest {
    @Test
    fun libraryNodesPlayFromTheTop() {
        assertEquals(MediaIds.Play("album:7", 0, false), MediaIds.play("album:7"))
        assertEquals(MediaIds.Play("artist:3", 0, false), MediaIds.play("artist:3"))
        assertEquals(MediaIds.Play("track:12", 0, false), MediaIds.play("track:12"))
    }

    @Test
    fun tracksInAContextPlayTheContextFromThere() {
        val id = MediaIds.inContext("album:7", 4)
        assertEquals(MediaIds.Play("album:7", 4, false), MediaIds.play(id))
        assertEquals(MediaIds.Play("tracks", 120, false), MediaIds.play(MediaIds.inContext("tracks", 120)))
    }

    @Test
    fun shuffleAllShuffles() {
        assertEquals(MediaIds.Play("tracks", 0, true), MediaIds.play(MediaIds.SHUFFLE_ALL))
    }

    @Test
    fun foldersAndJunkDoNotPlay() {
        for (id in listOf("root", "albums", "artists", "recent", "album:", "album:x", "play|album:7", "play|albums|1", "play|album:7|-1", "shuffle:albums", "")) {
            assertNull(id, MediaIds.play(id))
        }
    }

    @Test
    fun queueIds() {
        assertEquals(3, MediaIds.queueIndex(MediaIds.queue(3, "lib:9")))
        assertEquals(0, MediaIds.queueIndex("queue|0|lib:1|odd"))
        assertNull(MediaIds.queueIndex("album:3"))
        assertNull(MediaIds.queueIndex("queue|-2|x"))
    }

    private val results = listOf(
        "artist:1" to "Radiohead",
        "album:4" to "OK Computer",
        "album:5" to "Radiohead Live",
        "track:9" to "Creep",
        "track:10" to "OK Computer",
    )

    @Test
    fun emptyVoiceQueryShufflesEverything() {
        assertEquals(MediaIds.SHUFFLE_ALL, MediaIds.pickVoice("  ", MediaIds.Focus.ANY, results))
    }

    @Test
    fun voicePrefersExactTitlesThenTheAskedKind() {
        assertEquals("artist:1", MediaIds.pickVoice("radiohead", MediaIds.Focus.ANY, results))
        assertEquals("album:4", MediaIds.pickVoice("OK Computer", MediaIds.Focus.ANY, results))
        assertEquals("track:10", MediaIds.pickVoice("OK Computer", MediaIds.focus("vnd.android.cursor.item/audio"), results))
        assertEquals("track:9", MediaIds.pickVoice("creep", MediaIds.Focus.ANY, results))
        val live = listOf("track:20" to "Live Wire", "album:5" to "Radiohead Live")
        assertEquals("album:5", MediaIds.pickVoice("live", MediaIds.Focus.ALBUM, live))
        assertEquals("track:20", MediaIds.pickVoice("live", MediaIds.Focus.ANY, live))
        assertNull(MediaIds.pickVoice("nothing", MediaIds.Focus.ANY, emptyList()))
    }

    @Test
    fun coreStatesMapToMedia3() {
        assertEquals(Player.STATE_BUFFERING, MediaIds.playbackState("loading"))
        assertEquals(Player.STATE_READY, MediaIds.playbackState("playing"))
        assertEquals(Player.STATE_READY, MediaIds.playbackState("paused"))
        assertEquals(Player.STATE_ENDED, MediaIds.playbackState("ended"))
        assertEquals(Player.STATE_IDLE, MediaIds.playbackState("idle"))
        for (name in listOf("off", "one", "all")) {
            assertEquals(name, MediaIds.repeatName(MediaIds.repeatMode(name)))
        }
    }
}
