package dev.metrolist.desktop

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlin.test.Test
import kotlin.test.assertEquals

class RadioTest {
    private fun track(id: String, title: String = id) = TrackDto(id, title, listOf("Band"), source = "x")

    private class Fake(id: String, val own: (Seed, String) -> List<TrackDto>?) : MusicSource {
        override val config = SourceConfig(id, "bandcamp", id)
        override val kind = Kind.CATALOG
        override val caps = setOf(Cap.SEARCH, Cap.RADIO)
        override suspend fun test() = TestResultDto(true)
        override suspend fun stream(id: String): StreamDto = unsupported()
        override suspend fun search(q: String, type: String) = listOf(ItemDto("song", "copy", "Tune", "Band"))
        override suspend fun album(id: String) = PageDto(ItemDto("album", id, "LP"), tracks = listOf(TrackDto("s1", "One", emptyList(), source = "a"), TrackDto("s2", "Two", emptyList(), source = "a")))
        override suspend fun radio(kind: Seed, id: String) = own(kind, id)
    }

    @Test
    fun `own radio drops the seed song and is namespaced`() = runBlocking<Unit> {
        val src = Fake("a") { _, _ -> listOf(track("seed"), track("next")) }
        assertEquals(listOf("a:next"), Radio.of(src, emptyList(), Seed.SONG, "seed", null, null).map { it.id })
    }

    @Test
    fun `an album without a radio mixes its songs' radios`() = runBlocking<Unit> {
        val src = Fake("a") { kind, id -> if (kind == Seed.SONG) listOf(track("$id-r"), track("shared")) else null }
        assertEquals(setOf("a:s1-r", "a:s2-r", "a:shared"), Radio.of(src, emptyList(), Seed.ALBUM, "lp", null, null).map { it.id }.toSet())
    }

    @Test
    fun `a source with no radio borrows the same song's from another`() = runBlocking<Unit> {
        val none = Fake("a") { _, _ -> null }
        val other = Fake("b") { _, id -> listOf(track("after-$id")) }
        assertEquals(listOf("b:after-copy"), Radio.of(none, listOf(other), Seed.SONG, "x", "Tune", "Band").map { it.id })
    }

    @Test
    fun `spotify's reply gives the playlist id, and a station is not one`() {
        fun id(uri: String) = spotifyRadioId(Json.parseToJsonElement("""{"total":1,"mediaItems":[{"uri":"$uri"}]}""").jsonObject)
        assertEquals("37i9dQZF1E8abc", id("spotify:playlist:37i9dQZF1E8abc"))
        assertEquals("", id("spotify:station:playlist:37i9d"))
    }
}
