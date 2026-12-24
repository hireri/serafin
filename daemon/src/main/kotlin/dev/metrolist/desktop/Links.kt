package dev.metrolist.desktop

import io.ktor.client.HttpClient
import io.ktor.client.engine.okhttp.OkHttp
import io.ktor.client.request.get
import io.ktor.client.request.header
import io.ktor.client.statement.bodyAsText
import io.ktor.http.Url
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull

/** A pasted or tapped YouTube / Spotify / Apple Music link, turned into the thing it points at. */
object Links {
    /** `kind` is song | album | playlist | artist. */
    data class Link(val service: Service, val kind: String, val id: String, val country: String = "us")
    enum class Service { YOUTUBE, SPOTIFY, APPLE }

    private val http by lazy { HttpClient(OkHttp) }

    fun parse(text: String): Link? {
        val s = text.trim()
        if (s.startsWith("spotify:")) {
            val p = s.split(':')
            return spotify(p.getOrNull(1), p.getOrNull(2))
        }
        val url = runCatching { Url(if ("://" in s) s else "https://$s") }.getOrNull() ?: return null
        val path = url.rawSegments.filter { it.isNotEmpty() }
        val id = path.getOrNull(1)
        return when (url.host.lowercase().removePrefix("www.").removePrefix("m.")) {
            "open.spotify.com" -> {
                // Localised links carry an `intl-xx` segment first.
                val p = if (path.firstOrNull()?.startsWith("intl-") == true) path.drop(1) else path
                spotify(p.getOrNull(0), p.getOrNull(1))
            }
            "music.apple.com" -> apple(path, url.parameters["i"])
            "youtu.be" -> youtube("song", path.firstOrNull())
            "youtube.com", "music.youtube.com" -> when (path.firstOrNull()) {
                "watch" -> youtube("song", url.parameters["v"])
                "shorts", "live", "embed" -> youtube("song", id)
                "playlist" -> youtube("playlist", url.parameters["list"])
                "channel" -> youtube("artist", id)
                "browse" -> when {
                    id == null -> null
                    id.startsWith("MPRE") -> youtube("album", id)
                    id.startsWith("UC") -> youtube("artist", id)
                    else -> youtube("playlist", id.removePrefix("VL"))
                }
                else -> null
            }
            else -> null
        }
    }

    private val ID = Regex("[A-Za-z0-9_-]+")
    private fun youtube(kind: String, id: String?) = id?.takeIf(ID::matches)?.let { Link(Service.YOUTUBE, kind, it) }
    private fun spotify(type: String?, id: String?): Link? {
        val kind = when (type) { "track" -> "song"; "album", "playlist", "artist" -> type; else -> return null }
        return id?.takeIf(ID::matches)?.let { Link(Service.SPOTIFY, kind, it) }
    }

    /** `/{country}/{type}/{slug}/{id}`; a song inside an album is the album's address plus `?i=`. */
    private fun apple(path: List<String>, track: String?): Link? {
        val kind = when (path.getOrNull(1)) { "song" -> "song"; "album" -> if (track == null) "album" else "song"; "artist" -> "artist"; else -> return null }
        val id = (track ?: path.last()).takeIf { it.isNotEmpty() && it.all(Char::isDigit) } ?: return null
        return Link(Service.APPLE, kind, id, path[0])
    }

    /**
     * The item behind the link. Spotify and Apple Music links need no account: a public page names the song, which is then
     * looked up in the enabled sources. When nothing there matches, the answer is a `query` item for the client to search.
     */
    suspend fun resolve(text: String): ItemDto {
        val l = parse(text) ?: throw IllegalArgumentException("Not a YouTube, Spotify or Apple Music link")
        if (l.service == Service.YOUTUBE) return when (l.kind) {
            "song" -> Services.song(l.id).let {
                ItemDto("song", it.id, it.title, it.artists.joinToString(", "), it.thumbnail, it.durationSec, it.artistId, it.album, it.albumId, it.explicit, it.video)
            }.ns("yt")
            "album" -> Services.album(l.id).item.ns("yt")
            "artist" -> Services.artist(l.id).item.ns("yt")
            else -> Services.playlist(l.id).item.ns("yt")
        }
        if (l.service == Service.SPOTIFY && l.kind != "song" && SpotifyAuth.signedIn) {
            val s = Sources.use("spotify")
            return when (l.kind) {
                "album" -> s.album(l.id)
                "artist" -> s.artist(l.id)
                else -> s.playlist(l.id)
            }.item.ns("spotify")
        }
        require(l.kind != "playlist") { "Sign in to Spotify to open its playlists" }
        val (name, artists, seconds) = if (l.service == Service.APPLE) apple(l) else spotify(l)
        val query = "$name ${artists.substringBefore(",")}".trim()
        val found = when (l.kind) {
            "song" -> {
                Services.pickCopy(Mix.songs(query), name, artists, seconds)?.let {
                    ItemDto("song", it.id, it.title, it.artists.joinToString(", "), it.thumbnail, it.durationSec, it.artistId, it.album, it.albumId, it.explicit, it.video, source = it.source)
                }
            }
            else -> Mix.search(query, l.kind).firstOrNull { Services.normalized(it.title) == Services.normalized(name) }
        }
        return found ?: ItemDto("query", "", query)
    }

    private data class Named(val name: String, val artists: String, val seconds: Int?)

    private fun seconds(millis: kotlinx.serialization.json.JsonElement?) = (millis as? JsonPrimitive)?.longOrNull?.let { (it / 1000).toInt() }

    private suspend fun spotify(l: Link): Named {
        val e = embed(l)
        val name = e.at("name").string() ?: throw NoSuchElementException("Spotify link not found")
        val artists = (e.at("artists") as? JsonArray).orEmpty().mapNotNull { it.at("name").string() }.joinToString(", ")
            .ifEmpty { if (l.kind == "album") e.at("subtitle").string().orEmpty() else "" }
        return Named(name, artists, seconds(e.at("duration")))
    }

    /** Apple's public iTunes lookup; it has no playlists. */
    private suspend fun apple(l: Link): Named {
        val json = http.get("https://itunes.apple.com/lookup?id=${l.id}&country=${l.country.filter(Char::isLetter)}").bodyAsText()
        val r = (Json.parseToJsonElement(json).at("results") as? JsonArray)?.firstOrNull()
        val name = r.at(when (l.kind) { "song" -> "trackName"; "album" -> "collectionName"; else -> "artistName" }).string()
            ?: throw NoSuchElementException("Apple Music link not found")
        return Named(name, if (l.kind == "artist") "" else r.at("artistName").string().orEmpty(), seconds(r.at("trackTimeMillis")))
    }

    private suspend fun embed(l: Link) = http.get("https://open.spotify.com/embed/${if (l.kind == "song") "track" else l.kind}/${l.id}") { header("User-Agent", "Mozilla/5.0") }
        .bodyAsText()
        .substringAfter("<script id=\"__NEXT_DATA__\" type=\"application/json\">").substringBefore("</script>")
        .let { Json.parseToJsonElement(it).at("props", "pageProps", "state", "data", "entity") }

    private fun kotlinx.serialization.json.JsonElement?.string() = (this as? JsonPrimitive)?.content?.takeIf { it.isNotEmpty() }
}
