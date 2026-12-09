package dev.metrolist.desktop

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class HomeMixTest {
    @Test
    fun youtubeTitlesMapToShelves() {
        val cases = mapOf("Listen again" to "continue", "Your forgotten favorites" to "played", "New releases" to "recent", "Supermix" to "mixes",
            "Picks for you" to "mixes", "Trending" to "discover", "Top charts" to "discover", "Quick picks" to "mixes", "Jazz classics" to null)
        cases.forEach { (t, shelf) -> assertEquals(shelf, ytShelf(t), t) }
        assertNull(ytShelf(""))
    }

    private fun item(id: String) = ItemDto(id = id, type = "album", title = id)
    private fun sec(src: String, title: String, shelf: String?, vararg ids: String) = SectionDto(title, ids.map(::item), shelf).ns(src)

    private val yt = listOf(sec("yt", "Listen again", "continue", "y1", "y2"), sec("yt", "Jazz", null, "y3"))
    private val nd = listOf(sec("nd", "Continue listening", "continue", "n1", "n2"), sec("nd", "Recently added", "recent", "n3"))

    @Test
    fun mixedInterleavesTypedShelvesThenLeftovers() {
        val out = Mix.mixHome(listOf(yt, nd), separate = false)
        assertEquals(listOf("Continue listening", "Recently added", "Jazz"), out.map { it.title })
        assertEquals(listOf("y1", "nd:n1", "y2", "nd:n2").map { it.removePrefix("nd:") }, out[0].items.map { it.id.removePrefix("nd:") })
        assertNull(out[0].source)
        assertEquals("yt", out[2].source)
    }

    @Test
    fun separateKeepsEachSourcesSectionsWithTheirSource() {
        val out = Mix.mixHome(listOf(yt, nd), separate = true)
        assertEquals(listOf("Listen again", "Jazz", "Continue listening", "Recently added"), out.map { it.title })
        assertEquals(listOf("yt", "yt", "nd", "nd"), out.map { it.source })
        assertEquals("continue", out[0].shelf)
    }

    @Test
    fun dedupeIgnoresCaseAccentsAndPunctuationButKeepsVersions() {
        fun song(id: String, title: String, by: String) = ItemDto(id = id, type = "song", title = title, subtitle = by)
        val out = Mix.dedupe(listOf(song("a", "Café del Mar", "Energy 52"), song("b", "cafe del mar!", "ENERGY 52"), song("c", "Café del Mar (Live)", "Energy 52")))
        assertEquals(listOf("a", "c"), out.map { it.id })
    }

    @Test
    fun rankPutsTheExactMatchFirstAndMergesArtistsAcrossSources() {
        fun item(id: String, type: String, title: String, by: String?, video: Boolean = false) = ItemDto(id = id, type = type, title = title, subtitle = by, video = video)
        val library = true to listOf(item("j1", "song", "Creep (Acoustic Cover)", "Someone Else"), item("j2", "artist", "Radiohead", "Rock"))
        val yt = false to listOf(item("y1", "song", "Creep - Lyrics", "Fan Channel", video = true), item("y2", "song", "Creep", "Radiohead"), item("y3", "artist", "Radiohead", null))
        val out = Mix.rank("radiohead creep", listOf(library, yt))
        assertEquals("y2", out.first().id)
        assertEquals(listOf("j2"), out.filter { it.type == "artist" }.map { it.id })
    }
}
