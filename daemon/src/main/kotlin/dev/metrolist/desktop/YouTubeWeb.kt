package dev.metrolist.desktop

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/** Videos from youtube.com itself: plenty of songs exist only there, not in YouTube Music's catalogue. */
object YouTubeWeb {
    private const val VIDEOS_ONLY = "EgIQAQ%3D%3D"

    suspend fun videos(query: String): List<ItemDto> = withContext(Dispatchers.IO) {
        val body = buildJsonObject {
            put("context", buildJsonObject { put("client", buildJsonObject { put("clientName", "WEB"); put("clientVersion", "2.20250101.00.00"); put("hl", "en"); put("gl", "US") }) })
            put("query", query)
            put("params", VIDEOS_ONLY)
        }.toString()
        val req = Request.Builder().url("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
            .post(body.toRequestBody("application/json".toMediaType())).build()
        Http.client.newCall(req).execute().use { r ->
            check(r.isSuccessful) { "YouTube search failed (${r.code})" }
            parse(r.body!!.string())
        }
    }

    internal fun parse(json: String): List<ItemDto> {
        fun JsonElement?.obj() = this as? JsonObject
        fun JsonElement?.arr() = this as? JsonArray
        fun JsonElement?.text() = (this as? JsonPrimitive)?.contentOrNull
        fun JsonObject?.runs(k: String) = this?.get(k).obj()?.get("runs").arr()?.firstOrNull().obj()?.get("text").text()
        val sections = Json.parseToJsonElement(json).obj()?.get("contents").obj()?.get("twoColumnSearchResultsRenderer").obj()
            ?.get("primaryContents").obj()?.get("sectionListRenderer").obj()?.get("contents").arr().orEmpty()
        return sections.flatMap { it.obj()?.get("itemSectionRenderer").obj()?.get("contents").arr().orEmpty() }.mapNotNull { c ->
            val v = c.obj()?.get("videoRenderer").obj() ?: return@mapNotNull null
            val id = v["videoId"].text() ?: return@mapNotNull null
            val title = v.runs("title") ?: return@mapNotNull null
            // Live streams have no length; they are not songs.
            val secs = v["lengthText"].obj()?.get("simpleText").text()?.let(::seconds) ?: return@mapNotNull null
            ItemDto("song", id, title, v.runs("ownerText"), "https://i.ytimg.com/vi/$id/mqdefault.jpg", secs, video = true)
        }
    }

    /** "3:57" or "1:02:03". */
    private fun seconds(s: String): Int? = s.split(':').map { it.toIntOrNull() ?: return null }.fold(0) { acc, n -> acc * 60 + n }
}
