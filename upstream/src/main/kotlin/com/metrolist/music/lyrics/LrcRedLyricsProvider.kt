package com.metrolist.music.lyrics

import android.content.Context
import com.metrolist.music.betterlyrics.TTMLParser
import com.metrolist.music.constants.EnableLrcRedKey
import com.metrolist.music.utils.dataStore
import com.metrolist.music.utils.get
import io.ktor.client.HttpClient
import io.ktor.client.engine.okhttp.OkHttp
import io.ktor.client.plugins.HttpTimeout
import io.ktor.client.request.get
import io.ktor.client.request.parameter
import io.ktor.client.statement.bodyAsText
import io.ktor.http.isSuccess
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlin.math.abs

/** lrc.red: community word-timed TTML (with duet agents), keyed by ISRC; we find the ISRC by search. No auth. */
object LrcRedLyricsProvider : LyricsProvider {
    override val name = "LrcRed"

    @Serializable data class Hit(val isrc: String, val title: String, val artist: String, val duration: Double = 0.0)
    @Serializable private data class Search(val hits: List<Hit> = emptyList())

    private val json = Json { ignoreUnknownKeys = true }
    private val client by lazy {
        HttpClient(OkHttp) {
            install(HttpTimeout) { requestTimeoutMillis = 15000 }
            expectSuccess = false
        }
    }

    override fun isEnabled(context: Context): Boolean = context.dataStore[EnableLrcRedKey] ?: true

    private fun norm(s: String) = s.lowercase().replace(Regex("\\s*[(\\[].*?[)\\]]"), "").replace(Regex("\\s+-\\s+.*$"), "").trim()

    /** Same artist, within 5s; the plain title beats remasters and remixes. */
    fun pick(hits: List<Hit>, title: String, artist: String, duration: Int): Hit? {
        val a = artist.lowercase().split(',', '&').first().trim()
        val ok = hits.filter { h ->
            h.artist.lowercase().contains(a) && (duration <= 0 || abs(h.duration - duration) <= 5) && norm(h.title) == norm(title)
        }
        return ok.firstOrNull { it.title.equals(title, ignoreCase = true) } ?: ok.firstOrNull()
    }

    override suspend fun getLyrics(context: Context, id: String, title: String, artist: String, duration: Int, album: String?): Result<String> = runCatching {
        val res = client.get("https://lrc.red/search.json") { parameter("q", "$title $artist") }
        check(res.status.isSuccess()) { "lrc.red search ${res.status}" }
        val hit = pick(json.decodeFromString<Search>(res.bodyAsText()).hits, title, artist, duration) ?: error("no match")
        val ttml = client.get("https://lrc.red/s/${hit.isrc}.ttml")
        check(ttml.status.isSuccess()) { "lrc.red ttml ${ttml.status}" }
        TTMLParser.toLRC(TTMLParser.parseTTML(ttml.bodyAsText()).ifEmpty { error("empty") })
    }
}
