package com.metrolist.netease

import io.ktor.client.HttpClient
import io.ktor.client.engine.okhttp.OkHttp
import io.ktor.client.request.get
import io.ktor.client.request.header
import io.ktor.client.request.parameter
import io.ktor.client.statement.bodyAsText
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlin.math.abs

/** NetEase Cloud Music's public web API: search, then the song's LRC. Replies are JSON sent as text/plain. */
object NetEase {
    @Serializable data class Artist(val name: String = "")
    @Serializable data class Song(val id: Long, val name: String = "", val artists: List<Artist> = emptyList(), val duration: Long = 0)
    @Serializable private data class Found(val songs: List<Song> = emptyList())
    @Serializable private data class SearchReply(val result: Found? = null)
    @Serializable private data class Lrc(val lyric: String = "")
    @Serializable private data class LyricReply(val lrc: Lrc? = null)

    private val json = Json { ignoreUnknownKeys = true; coerceInputValues = true }
    private val client by lazy { HttpClient(OkHttp) { expectSuccess = true } }

    private suspend fun get(path: String, vararg params: Pair<String, Any>): String =
        client.get("https://music.163.com/api/$path") {
            header("Referer", "https://music.163.com")
            params.forEach { (k, v) -> parameter(k, v) }
        }.bodyAsText()

    suspend fun getLyrics(title: String, artist: String, duration: Int): Result<String> = runCatching {
        val reply = get("search/get", "s" to "$title $artist", "type" to 1, "limit" to 10)
        val song = pick(json.decodeFromString<SearchReply>(reply).result?.songs.orEmpty(), title, artist, duration) ?: error("no match")
        val lrc = json.decodeFromString<LyricReply>(get("song/lyric", "id" to song.id, "lv" to 1)).lrc?.lyric.orEmpty()
        clean(lrc).ifBlank { error("no lyrics") }
    }

    private fun norm(s: String) = s.lowercase().replace(Regex("""\(.*?\)|\[.*?]|（.*?）"""), "").filter { it.isLetterOrDigit() }

    private fun overlap(a: String, b: String) = a.isNotEmpty() && b.isNotEmpty() && (a in b || b in a)

    /** The title must match, and so must the runtime or, when it is unknown, the artist: search always returns something. */
    fun pick(songs: List<Song>, title: String, artist: String, duration: Int): Song? {
        val wanted = norm(title)
        val by = norm(artist)
        fun sameArtist(s: Song) = s.artists.any { overlap(norm(it.name), by) }
        fun off(s: Song) = abs(s.duration / 1000 - duration)
        return songs
            .filter { overlap(norm(it.name), wanted) && if (duration > 0) off(it) <= if (sameArtist(it)) 5 else 2 else sameArtist(it) }
            .sortedWith(compareBy({ !sameArtist(it) }, { if (duration > 0) off(it) else 0L }))
            .firstOrNull()
    }

    private val credit = Regex("""^(\[[\d:.]+])*\s*(作词|作詞|作曲|编曲|編曲|制作人|混音|母带)\s*[:：].*""")

    /** Drops the JSON metadata rows, the composer credits and the "instrumental, enjoy" placeholder. */
    fun clean(lrc: String): String =
        lrc.lines().filterNot { it.startsWith("{") || credit.matches(it) || "纯音乐，请欣赏" in it }.joinToString("\n").trim()
}
