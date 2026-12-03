package dev.metrolist.desktop

import com.metrolist.music.lyrics.LrcRedLyricsProvider
import com.metrolist.music.lyrics.LyricsProviderRegistry
import com.metrolist.netease.NetEase
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class LyricsTest {
    private fun after(ms: Long, value: String?): suspend () -> String? = { delay(ms); value }

    @Test
    fun priorityWinsWithinGraceAndLosesPastIt() = runBlocking {
        assertEquals("a", firstByPriority(listOf(after(50, "a"), after(0, "b")), graceMs = 1_000))
        assertEquals("b", firstByPriority(listOf(after(5_000, "a"), after(0, "b")), graceMs = 20))
        assertEquals("b", firstByPriority(listOf(after(0, null), after(10, "b"), after(5_000, "c")), graceMs = 5_000))
        assertNull(firstByPriority(listOf(after(0, null), after(5_000, "late"), { error("boom") }), timeoutMs = 20))
        assertNull(firstByPriority(emptyList<suspend () -> String?>()))
    }

    @Test
    fun savedOrderKeepsSpotifyFirst() {
        assertEquals("Spotify", LyricsProviderRegistry.deserializeProviderOrder("LrcLib,KuGou").first())
        assertEquals("LrcLib", LyricsProviderRegistry.deserializeProviderOrder("LrcLib,Spotify").first())
    }

    @Test
    fun netEaseTakesOnlyAMatchingSong() {
        val cover = NetEase.Song(1, "Idol", listOf(NetEase.Artist("Someone")), 230_000)
        val real = NetEase.Song(2, "Idol", listOf(NetEase.Artist("YOASOBI")), 213_000)
        assertEquals(2, NetEase.pick(listOf(cover, real), "Idol", "YOASOBI", 214)?.id)
        assertNull(NetEase.pick(listOf(cover), "Idol", "YOASOBI", 214))
        assertNull(NetEase.pick(listOf(real), "Another song", "YOASOBI", 213))
        assertEquals("[00:01.00] hi", NetEase.clean("{\"t\":0}\n[00:00.000] 作词 : x\n[00:01.00] hi"))
    }

    @Test
    fun lrcRedPrefersTheOriginalCut() {
        val H = LrcRedLyricsProvider::Hit
        val hits = listOf(H("a", "Blinding Lights (Remix)", "The Weeknd, ROSALÍA", 216.0), H("b", "Smells Like Teen Spirit (Remastered)", "Nirvana", 302.0), H("c", "Blinding Lights", "The Weeknd", 200.0))
        assertEquals("c", LrcRedLyricsProvider.pick(hits, "Blinding Lights", "The Weeknd", 201)?.isrc)
        assertEquals("b", LrcRedLyricsProvider.pick(hits, "Smells Like Teen Spirit", "Nirvana", 301)?.isrc)
        assertNull(LrcRedLyricsProvider.pick(hits, "Blinding Lights", "Someone Else", 200))
    }
}
