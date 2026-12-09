package dev.metrolist.desktop

import kotlin.test.Test
import kotlin.test.assertEquals

class YouTubeWebTest {
    private fun video(id: String, title: String, owner: String, length: String?) =
        """{"videoRenderer":{"videoId":"$id","title":{"runs":[{"text":"$title"}]},"ownerText":{"runs":[{"text":"$owner"}]}${length?.let { ""","lengthText":{"simpleText":"$it"}""" } ?: ""}}}"""

    @Test
    fun parsesVideosAndSkipsLiveStreamsAndOtherShelves() {
        val json = """{"contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
            {"itemSectionRenderer":{"contents":[${video("a", "Radiohead - Creep", "Radiohead", "3:57")},${video("b", "Radio", "Live", null)},${video("c", "Long", "Mix", "1:02:03")},{"reelShelfRenderer":{}}]}},
            {"continuationItemRenderer":{}}]}}}}}"""
        val out = YouTubeWeb.parse(json)
        assertEquals(listOf("a", "c"), out.map { it.id })
        assertEquals(ItemDto("song", "a", "Radiohead - Creep", "Radiohead", "https://i.ytimg.com/vi/a/mqdefault.jpg", 237, video = true), out[0])
        assertEquals(3723, out[1].durationSec)
    }
}
