package dev.metrolist.desktop

import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import com.metrolist.innertube.YouTubeConstants
import android.content.Context
import android.net.ConnectivityManager
import com.metrolist.innertube.YouTube
import com.metrolist.innertube.models.AlbumItem
import com.metrolist.innertube.models.ArtistItem
import com.metrolist.innertube.models.EpisodeItem
import com.metrolist.innertube.models.PodcastItem
import com.metrolist.innertube.models.YTItem
import com.metrolist.innertube.utils.completed
import com.metrolist.innertube.models.PlaylistItem
import com.metrolist.innertube.models.SongItem
import com.metrolist.innertube.models.WatchEndpoint
import com.metrolist.music.lyrics.LyricsProviderRegistry
import com.metrolist.music.lyrics.LyricsUtils
import com.metrolist.music.utils.InnerTubeXPlayer
import com.metrolist.innertubex.extraction.AudioQuality as InnerTubeXAudioQuality
import com.metrolist.innertubex.extraction.ContentHints
import com.metrolist.innertubex.extraction.InnerTubeExtractor
import com.metrolist.innertubex.extraction.generateClientPlaybackNonce
import com.metrolist.innertubex.sabr.SabrBootstrap
import com.metrolist.innertubex.sabr.SabrVideoStream
import kotlinx.coroutines.flow.Flow
import java.text.Normalizer
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlin.math.abs

object Services {
    /** Upstream code wants a Context; on desktop it is the shim. */
    val context = com.metrolist.music.utils.appContext()

    private val matchGate = RateGate(permits = 2, spacingMs = 350)
    private val writeGate = RateGate(permits = 1, spacingMs = 200, backoffBaseMs = 2_000)
    private val matchCache = MatchCache()

    init {
        InnerTubeXPlayer.initialize(context)
        PoToken.install()
    }

    suspend fun search(query: String): List<TrackDto> = ytSearch(query, "song", 0).filterIsInstance<SongItem>().map { it.toDto() }

    /**
     * The YouTube Music song that is the Spotify track, or null if none is close enough. The first search hit is
     * not trusted: title, version markers, artists and duration decide, and a different-artist row only wins
     * when its runtime is identical (a cover can share a title and a length by coincidence, rarely both closely).
     */
    suspend fun matchTrack(id: String?, title: String, artist: String, durationSec: Int?, album: String?): Result<TrackDto?> {
        val key = matchKey(id, title, artist, durationSec, album)
        matchCache.get(key)?.let { return Result.success(it.track) }

        val primary = artist.split(",").firstOrNull()?.trim().orEmpty()
        val queries = listOf(listOf(title, primary).filter { it.isNotBlank() }.joinToString(" "), title.trim())
            .filter { it.isNotBlank() }.distinct()
        var failed = false
        for (query in queries) {
            val result = matchGate.run {
                YouTube.search(query, YouTube.SearchFilter.FILTER_SONG).map { p -> p.items.filterIsInstance<SongItem>() }
            }
            if (result.isFailure) {
                failed = true
                break
            }
            val hits = result.getOrDefault(emptyList())
            val best = hits.mapNotNull { s -> matchScore(s.title, s.artists.map { it.name }, s.duration, s.album?.name, title, artist, durationSec, album)?.let { s to it } }.maxByOrNull { it.second }
            if (best != null) {
                val track = best.first.toDto()
                matchCache.put(key, track)
                return Result.success(track)
            }
        }
        if (failed) return Result.failure(IllegalStateException("YouTube search failed"))
        matchCache.put(key, null)
        return Result.success(null)
    }

    private fun matchKey(id: String?, title: String, artist: String, durationSec: Int?, album: String?): String {
        // The source's ids arrive as `spotify:<id>`, the import page's bare: both are the same track.
        if (!id.isNullOrBlank()) return "spotify:${id.removePrefix("spotify:")}"
        return "meta:${normalized(title)}|${normalized(artist)}|${durationSec ?: ""}|${normalized(album.orEmpty())}"
    }

    private suspend fun createEmptyPlaylist(title: String): String = writeGate.run {
        runCatching { YouTube.createPlaylist(title) }
    }.getOrElse { throw IllegalStateException("Could not create the playlist: ${it.message ?: "YouTube refused"}") }
        .also { if (it.isBlank()) throw IllegalStateException("YouTube did not return a playlist id") }

    /** Creates a private playlist and seeds it in as few requests as possible, falling back to paced single adds. */
    suspend fun createPlaylist(title: String, videoIds: List<String>): CreatedPlaylistDto {
        val ids = videoIds.distinct()
        val stored = CredentialStore().load().youtube
        if (stored != null) {
            runCatching { YouTubeWrite.createPlaylist(title, ids, stored.cookie, stored.visitorData, stored.dataSyncId) }
                .getOrNull()?.let { return CreatedPlaylistDto(id = it, added = ids.size, total = ids.size) }
        }
        val id = createEmptyPlaylist(title)
        var added = 0
        if (ids.isNotEmpty() && stored != null) {
            added = runCatching { YouTubeWrite.addAll(id, ids, stored.cookie, stored.visitorData, stored.dataSyncId) }.getOrNull() ?: 0
        }
        if (added == 0 && ids.isNotEmpty()) {
            for (videoId in ids) {
                val ok = writeGate.run { YouTube.addToPlaylist(id, videoId) }.isSuccess
                if (ok) added++
            }
        }
        return CreatedPlaylistDto(id = id, added = added, total = ids.size)
    }

    suspend fun renamePlaylist(id: String, title: String) {
        writeGate.run { YouTube.renamePlaylist(id.removePrefix("VL"), title) }.getOrThrow()
    }

    suspend fun addToPlaylist(id: String, videoIds: List<String>, top: Boolean = false) {
        val pid = id.removePrefix("VL")
        for (v in videoIds) writeGate.run { YouTube.addToPlaylist(pid, v) }.getOrThrow()
        if (!top) return
        // YouTube always appends: find the new entries at the tail and move each ahead of the old first one.
        // ponytail: reloads the whole playlist; fine for normal sizes, slow for thousands of songs.
        val all = YouTube.playlist(pid).completed().getOrThrow().songs
        val first = all.firstOrNull()?.setVideoId ?: return
        for (e in all.takeLast(videoIds.size).filter { it.id in videoIds && it.setVideoId != null && it.setVideoId != first }) {
            writeGate.run { YouTube.moveSongPlaylist(pid, e.setVideoId!!, first) }.getOrThrow()
        }
    }

    /** YouTube removes an entry by its per-playlist `setVideoId`, which only the playlist page knows. */
    suspend fun removeFromPlaylist(id: String, videoIds: List<String>) {
        val pid = id.removePrefix("VL")
        val entries = YouTube.playlist(pid).completed().getOrThrow().songs.filter { it.id in videoIds }
        for (e in entries) writeGate.run { YouTube.removeFromPlaylist(pid, e.id, e.setVideoId ?: error("YouTube gave no entry id for ${e.title}")) }.getOrThrow()
    }

    suspend fun setPlaylistImage(id: String, bytes: ByteArray) {
        writeGate.run { YouTube.uploadCustomThumbnailLink(id.removePrefix("VL"), bytes) }.getOrThrow()
    }

    suspend fun deletePlaylist(id: String) {
        writeGate.run { YouTube.deletePlaylist(id.removePrefix("VL")) }.getOrThrow()
    }

    private val versionWords = listOf("remix", "live", "acoustic", "instrumental", "unplugged", "extended", "sped up", "slowed", "nightcore", "karaoke", "cover")

    internal fun normalized(s: String) = Normalizer.normalize(s, Normalizer.Form.NFKD)
        .replace(Regex("\\p{M}+"), "")
        .lowercase(Locale.ROOT)
        .replace(Regex("[^a-z0-9]+"), " ")
        .trim()

    private fun titleCore(raw: String, artist: String): String {
        var s = raw
        repeat(3) { s = s.replace(Regex("""[\(\[\{][^\)\]\}]*[\)\]\}]"""), " ") }
        val nArtist = normalized(artist)
        val cut = s.split(" - ", limit = 2)
        if (cut.size == 2) {
            val head = normalized(cut[0])
            s = if (nArtist.isNotEmpty() && (head == nArtist || nArtist.contains(head) || head.contains(nArtist))) cut[1] else cut[0]
        }
        return normalized(s)
    }

    private fun versions(s: String): Set<String> {
        val n = normalized(s)
        return versionWords.filter { Regex("""\b${Regex.escape(it)}\b""").containsMatchIn(n) }.toSet()
    }

    private fun artistNames(raw: String): Set<String> =
        raw.split(Regex("""(?i)\s*(?:,|&|/|\bfeat\.?\b|\bft\.?\b|\bfeaturing\b|\sx\s)\s*"""))
            .map(::normalized)
            .filter { it.isNotEmpty() }
            .toSet()

    /** The best of `hits` that is the same edit of a party's song, for a listener YouTube cannot play it to. */
    fun pickCopy(hits: List<TrackDto>, title: String, artist: String, durationSec: Int?): TrackDto? =
        hits.filter { durationSec == null || it.durationSec == null || abs(durationSec - it.durationSec) <= 5 }
            .mapNotNull { h -> matchScore(h.title, h.artists, h.durationSec, h.album, title, artist, durationSec, null)?.let { h to it } }
            .maxByOrNull { it.second }?.first

    private fun matchScore(hitTitle: String, hitArtists: List<String>, hitDuration: Int?, hitAlbum: String?, title: String, artist: String, durationSec: Int?, album: String?): Int? {
        val want = titleCore(title, artist)
        val got = titleCore(hitTitle, artist)
        if (want.isBlank() || got.isBlank()) return null
        val exact = want == got
        val contained = want.length > 3 && got.length > 3 && (want.contains(got) || got.contains(want))
        if (!exact && !contained) return null
        if (versions(title) != versions(hitTitle)) return null
        val shared = artistNames(artist).any { a -> artistNames(hitArtists.joinToString()).any { it == a } }
        val drift = if (durationSec != null && hitDuration != null) abs(durationSec - hitDuration) else null
        if (drift != null && drift > 30) return null
        if (!shared && !(exact && drift != null && drift <= 2)) return null
        var score = if (exact) 100 else 60
        if (shared) score += 40
        score += when {
            drift == null -> 0
            drift <= 3 -> 25
            drift <= 10 -> 15
            else -> 5
        }
        if (!album.isNullOrBlank() && hitAlbum != null && normalized(hitAlbum) == normalized(album)) score += 10
        return score
    }

    suspend fun youtubePlaylists(): List<PlaylistDto> =
        YouTube.library("FEmusic_liked_playlists").getOrThrow().items.mapNotNull {
            when (it) {
                is PlaylistItem -> PlaylistDto(it.id, it.title, it.author?.name, it.thumbnail, "youtube")
                is AlbumItem -> PlaylistDto(it.playlistId, it.title, it.artists?.joinToString { a -> a.name }, it.thumbnail, "youtube")
                else -> null
            }
        }

    suspend fun youtubePlaylistTracks(id: String): List<TrackDto> =
        YouTube.playlist(id).getOrThrow().songs.map { it.toDto() }

    suspend fun spotifyPlaylists(): List<PlaylistDto> =
        SpotifySource.playlists().map { PlaylistDto(it.id, it.title, it.subtitle, it.thumbnail, "spotify") }

    suspend fun spotifyTracks(id: String): List<TrackDto> = SpotifySource.tracks(id)

    /** The stream URL plus the headers the player must send with it (upstream InnerTubeXPlayer, unmodified). */
    suspend fun stream(videoId: String): StreamDto {
        val data = InnerTubeXPlayer.playerResponseForPlayback(videoId, null, Settings.audioQuality(), com.metrolist.music.utils.AppContext.connectivity ?: ConnectivityManager()).getOrThrow()
        return StreamDto(
            url = data.streamUrl,
            headers = data.streamHeaders,
            mimeType = data.format.mimeType,
            expiresInSeconds = data.streamExpiresInSeconds,
            client = data.streamClient,
            requireBoundedRange = data.requireBoundedRange,
            rangeChunkSizeBytes = data.rangeChunkSizeBytes,
            useRangeChunks = data.useRangeChunks,
            bitrate = data.format.bitrate,
            loudnessLufs = data.audioConfig?.let { it.perceptualLoudnessDb ?: it.loudnessDb?.plus(-7.0) },
            durationSec = data.videoDetails?.lengthSeconds?.toIntOrNull()?.takeIf { it > 0 }
                ?: data.format.approxDurationMs?.toLongOrNull()?.div(1000)?.toInt(),
        )
    }

    private val videoBootstraps = ConcurrentHashMap<String, Pair<Long, SabrBootstrap>>()

    /**
     * SABR session for a song's video track, cached ten minutes per song so seeks and quality changes don't re-extract (~3-10 s).
     * YouTube serves video only over SABR here.
     * Upstream's `InnerTubeXPlayer` keeps its extractor private and drops video, so it is read by reflection after `prewarm()` builds it.
     * ponytail: reflection on upstream internals; breaks loudly if they are renamed, swap for an upstream API if one appears.
     */
    suspend fun videoBootstrap(videoId: String, maxHeight: Int): SabrBootstrap {
        val b = videoBootstraps[videoId]?.takeIf { System.currentTimeMillis() - it.first < 10 * 60_000 }?.second
            ?: extractVideo(videoId).also { videoBootstraps[videoId] = System.currentTimeMillis() to it }
        // The desktop client decodes with stock ffmpeg: prefer H.264, then VP9 (AV1 decoders are rarely installed), tallest within the cap.
        val pick = b.videoVariants.filter { it.height <= maxHeight && !it.mimeType.contains("av01") }
            .maxWithOrNull(compareBy({ it.mimeType.contains("avc1") }, { it.height }))
        return pick?.let {
            b.copy(selectedVideoFormat = it.format, selectedVideoWidth = it.width, selectedVideoHeight = it.height,
                selectedVideoMimeType = it.mimeType, selectedVideoContentLengthBytes = it.contentLengthBytes, selectedVideoBitrate = it.bitrate)
        } ?: b
    }

    private suspend fun extractVideo(videoId: String): SabrBootstrap {
        InnerTubeXPlayer.prewarm()
        val bundle = InnerTubeXPlayer::class.java.getDeclaredField("currentBundle").apply { isAccessible = true }.get(InnerTubeXPlayer)
            ?: error("extractor not ready")
        val extractor = bundle.javaClass.getDeclaredField("extractor").apply { isAccessible = true }.get(bundle) as InnerTubeExtractor
        // The client's tallest choice, so every quality it offers is among the variants.
        val hints = ContentHints(wantVideo = true, maxVideoHeight = 1080).withStreamCapabilities(allowHls = false, allowSabr = true, allowBoundedRange = true)
        val s = extractor.extract(videoId, hints, emptySet(), InnerTubeXAudioQuality.LOW, generateClientPlaybackNonce()) ?: error("no stream for $videoId")
        return s.sabrVideoBootstrap ?: error("no video stream for $videoId")
    }

    /** The video track as one progressive stream from `startMs`. The HTTP response's backpressure paces it to the client. */
    fun videoBytes(b: SabrBootstrap, startMs: Long): Flow<ByteArray> {
        val t0 = System.currentTimeMillis()
        return SabrVideoStream(
            httpClient = YouTube.extractionTransport().httpClient,
            bootstrap = b,
            playbackPositionMs = { startMs + System.currentTimeMillis() - t0 },
            initialPlayerTimeMs = startMs,
        ).bytes()
    }

    /** The earliest provider (in the stored order) that has lyrics. Upstream's LyricsHelper is DB-bound, so this is the thin desktop equivalent. */
    /** [vid] is the YouTube match of a song from another source, so YouTube's providers can still look it up. */
    suspend fun lyrics(id: String, title: String, artist: String, durationSec: Int, album: String?, vid: String? = null, cover: String? = null): LyricsDto? {
        // A server's own lyrics come before any provider.
        serverLyrics(id)?.let { return it }
        return firstByPriority(providerLookups(id, title, artist, durationSec, album, vid, cover))
    }

    /** Every provider's answer (the server's first, then the stored order) as each one arrives; `i` is its place in that order. */
    fun lyricsAll(id: String, title: String, artist: String, durationSec: Int, album: String?, vid: String? = null, cover: String? = null): Flow<LyricsPart> = channelFlow {
        val lookups = listOf<suspend () -> LyricsDto?>({ serverLyrics(id) }) + providerLookups(id, title, artist, durationSec, album, vid, cover)
        lookups.forEachIndexed { i, l ->
            launch {
                val found = try {
                    withTimeoutOrNull(10_000) { l() }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                }
                found?.let { send(LyricsPart(i, it.provider, it.lrc)) }
            }
        }
    }

    private suspend fun serverLyrics(id: String): LyricsDto? {
        val (src, raw) = Sources.parse(id)
        if (src == "yt" || src == "spotify") return null
        return try {
            val server = Sources.use(src)
            server.lyrics(raw)?.takeIf { it.isNotBlank() }?.let { LyricsDto(server.config.name, LyricsUtils.filterLyricsCreditLines(it)) }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }

    /** Spotify's are a provider like the rest, for its songs only. */
    private suspend fun providerLookups(id: String, title: String, artist: String, durationSec: Int, album: String?, vid: String?, cover: String?): List<suspend () -> LyricsDto?> {
        val (src, raw) = Sources.parse(id)
        // YouTube-id providers must not see a namespaced id like "navidrome-x:123".
        val ytId = vid?.takeIf { it.isNotEmpty() } ?: if (id.contains(':')) "" else id
        val cleaned = LyricsUtils.cleanTitleForSearch(title)
        return Settings.lyricsOrder().mapNotNull { name ->
            // YouTube's providers look songs up by video id; a server's song has none, and must not reach YouTube.
            if (ytId.isEmpty() && name.startsWith("YouTube")) return@mapNotNull null
            if (name == "Spotify" && src != "spotify") return@mapNotNull null
            val provider = LyricsProviderRegistry.getProviderByName(name)?.takeIf { it.isEnabled(context) } ?: return@mapNotNull null
            suspend {
                val text = if (name == "Spotify") Sources.use(src).lyrics(raw, cover)
                else provider.getLyrics(context, ytId, cleaned, artist, durationSec, album).getOrNull()
                text?.takeIf { it.isNotBlank() }?.let { LyricsDto(name, LyricsUtils.filterLyricsCreditLines(it)) }
            }
        }
    }

    private fun YTItem.toItem(): ItemDto? = when (this) {
        is SongItem -> ItemDto("song", id, title, artists.joinToString { it.name }, fullFrame(thumbnail), duration, artistId = artists.firstOrNull()?.id, album = album?.name, albumId = album?.id, explicit = explicit, video = isVideoSong)
        is AlbumItem -> ItemDto("album", browseId, title, listOfNotNull(artists?.joinToString { it.name }, year?.toString()).joinToString(" · "), thumbnail, savable = true)
        is PlaylistItem -> ItemDto("playlist", id, title, author?.name, thumbnail, editable = isEditable, savable = isSavable && !isEditable)
        is ArtistItem -> ItemDto("artist", id, title, null, thumbnail)
        // A podcast opens like a playlist whose tracks are its episodes (see `playlist`); an episode plays like a song.
        is PodcastItem -> ItemDto("playlist", id, title, listOfNotNull("Podcast", author?.name).joinToString(" · "), thumbnail)
        is EpisodeItem -> asSongItem().toItem()
        else -> null
    }

    /** The first page is a handful of shelves; Metrolist's home keeps pulling continuations, so do the same (bounded). */
    suspend fun home(maxPages: Int = 4): List<SectionDto> {
        var page = YouTube.home().getOrThrow()
        val sections = page.sections.toMutableList()
        var n = 1
        while (page.continuation != null && n++ < maxPages) {
            page = YouTube.home(continuation = page.continuation).getOrNull() ?: break
            sections += page.sections
        }
        return sections.map { s -> SectionDto(s.title, s.items.mapNotNull { it.toItem() }) }.filter { it.items.isNotEmpty() }
    }

    /** Typed search: song | video | album | artist | playlist. Same ItemDto shape as home/library, so cards render the same. */
    suspend fun searchItems(query: String, type: String, page: Int = 0): List<ItemDto> {
        val music = (if (type != "top") ytSearch(query, type, page) else if (page == 0) topResults(query) else emptyList()).mapNotNull { it.toItem() }
        // Videos also come from youtube.com itself, after YouTube Music's; the first page only, and a failure there is not the search's.
        if (type != "video" || page != 0) return music
        return (music + runCatching { YouTubeWeb.videos(query) }.getOrDefault(emptyList())).distinctBy { it.id }
    }

    /** The "Top result" card of the unfiltered search: often something the per-type searches rank low or leave out. */
    private suspend fun topResults(query: String) = YouTube.searchSummary(query).getOrThrow().summaries
        .firstOrNull { it.title == YouTubeConstants.DEFAULT_TOP_RESULT }?.items.orEmpty()

    /** "type/page/query" to the continuation that fetches that page. ponytail: never evicted, a few short strings per search. */
    private val searchTokens = ConcurrentHashMap<String, String>()

    private suspend fun ytSearch(query: String, type: String, page: Int): List<YTItem> {
        val f = when (type) {
            "song" -> YouTube.SearchFilter.FILTER_SONG
            "album" -> YouTube.SearchFilter.FILTER_ALBUM
            "artist" -> YouTube.SearchFilter.FILTER_ARTIST
            "playlist" -> YouTube.SearchFilter.FILTER_COMMUNITY_PLAYLIST
            "video" -> YouTube.SearchFilter.FILTER_VIDEO
            "podcast" -> YouTube.SearchFilter.FILTER_PODCAST
            else -> return emptyList()
        }
        val result = if (page == 0) YouTube.search(query, f) else YouTube.searchContinuation(searchTokens["$type/$page/$query"] ?: return emptyList())
        val r = result.getOrThrow()
        r.continuation?.let { searchTokens["$type/${page + 1}/$query"] = it }
        return r.items
    }

    suspend fun suggest(query: String): SuggestDto = coroutineScope {
        val top = async { runCatching { topResults(query) }.getOrDefault(emptyList()) }
        val s = YouTube.searchSuggestions(query).getOrThrow()
        val items = (top.await().take(1) + s.recommendedItems + top.await().drop(1)).distinctBy { it.id }
        SuggestDto(s.queries, items.mapNotNull { it.toItem() })
    }

    suspend fun explore(): List<SectionDto> = coroutineScope {
        val explore = async { YouTube.explore() }
        val charts = async { YouTube.getChartsPage() }
        val (e, c) = explore.await() to charts.await()
        // Either half failing leaves the other; only both failing is an error.
        if (e.isFailure && c.isFailure) throw e.exceptionOrNull()!!
        val shelves = mutableListOf<SectionDto>()
        e.getOrNull()?.let { shelves += SectionDto("New releases", it.newReleaseAlbums.mapNotNull { a -> a.toItem() }) }
        c.getOrNull()?.sections?.forEach { shelves += SectionDto(it.title, it.items.mapNotNull { i -> i.toItem() }) }
        shelves.filter { it.items.isNotEmpty() }
    }

    /** One song with its album (feed items often lack it). */
    suspend fun song(videoId: String): TrackDto =
        YouTube.queue(listOf(videoId)).getOrThrow().firstOrNull()?.toDto() ?: throw NoSuchElementException("song not found")

    /** What YouTube Music would play after a song (its "RDAMVM" radio mix), without the seed itself: feeds endless mode. */
    suspend fun radio(videoId: String): List<TrackDto> =
        YouTube.next(WatchEndpoint(videoId = videoId, playlistId = "RDAMVM$videoId")).getOrThrow().items.filter { it.id != videoId }.map { it.toDto() }

    /** Radio for any seed; null for an artist YouTube Music offers none for. */
    suspend fun radio(kind: Seed, id: String): List<TrackDto>? {
        suspend fun list(playlist: String) = YouTube.next(WatchEndpoint(playlistId = "RDAMPL$playlist", params = "wAEB8gECeAE%3D")).getOrThrow().items.map { it.toDto() }
        return when (kind) {
            Seed.SONG -> radio(id)
            Seed.ALBUM -> list(YouTube.album(id, withSongs = false).getOrThrow().album.playlistId)
            Seed.PLAYLIST -> list(id.removePrefix("VL"))
            Seed.ARTIST -> YouTube.artist(id).getOrThrow().artist.radioEndpoint?.let { e -> YouTube.next(e).getOrThrow().items.map { it.toDto() } }
        }
    }

    /** Likes or unlikes a song on YouTube Music. */
    suspend fun like(videoId: String, on: Boolean) {
        YouTube.likeVideo(videoId, on).getOrThrow()
    }

    /** Saves or removes an album or playlist. Albums are saved through their playlist id, which the album page carries. */
    suspend fun save(kind: String, id: String, on: Boolean) {
        val playlistId = if (kind == "albums") YouTube.album(id).getOrThrow().album.playlistId else id
        YouTube.likePlaylist(playlistId, on).getOrThrow()
    }

    /** Subscribes or unsubscribes a channel (artist). */
    suspend fun subscribe(channelId: String, on: Boolean) {
        YouTube.subscribeChannel(channelId, on).getOrThrow()
    }

    /** Registers a play with YouTube so it enters the account history; a no-op when signed out or the setting is off. */
    suspend fun registerPlayback(videoId: String) {
        val on = Settings.reportHistory()
        YouTube.registerPlayback(videoId, generateClientPlaybackNonce()) { on }.getOrThrow()
    }

    suspend fun history(): List<SectionDto> =
        YouTube.musicHistory().getOrThrow().sections.orEmpty().map { s -> SectionDto(s.title, s.songs.mapNotNull { it.toItem() }) }

    /** kind: songs | albums | artists | playlists, mapped to the same browse ids the Android app uses. */
    suspend fun library(kind: String): List<ItemDto> {
        val id = when (kind) {
            "songs" -> "FEmusic_liked_videos"
            "albums" -> "FEmusic_liked_albums"
            "artists" -> "FEmusic_library_corpus_artists"
            else -> "FEmusic_liked_playlists"
        }
        return YouTube.library(id).completed().getOrThrow().items.mapNotNull { it.toItem() }
    }

    suspend fun album(browseId: String): PageDto {
        val p = YouTube.album(browseId).getOrThrow()
        return PageDto(
            p.album.toItem()!!,
            tracks = p.songs.map { it.toDto() },
            sections = listOf(SectionDto("Other versions", p.otherVersions.mapNotNull { it.toItem() })).filter { it.items.isNotEmpty() },
        )
    }

    suspend fun playlist(id: String): PageDto {
        if (id.startsWith("MPSP")) {
            val p = YouTube.podcast(id).getOrThrow()
            return PageDto(ItemDto("playlist", p.podcast.id, p.podcast.title, p.podcast.author?.name, p.podcast.thumbnail, author = p.podcast.author?.name), tracks = p.episodes.map { it.asSongItem().toDto() })
        }
        val p = YouTube.playlist(id).completed().getOrThrow()
        val item = p.playlist.toItem()!!.copy(artistId = p.playlist.author?.id, author = p.playlist.author?.name, authorAvatar = p.playlist.authorAvatarUrl)
        return PageDto(item, tracks = p.songs.map { it.toDto() })
    }

    suspend fun artist(id: String): PageDto {
        val p = YouTube.artist(id).getOrThrow()
        val item = p.artist.toItem()!!
        // The header picture is wide: it is the page's banner, and the circle gets the channel's square avatar, or failing
        // that a square crop of the same picture.
        val avatar = (p.artist.channelId ?: id.takeIf { it.startsWith("UC") })?.let { ChannelAvatar.of(it) }
        return PageDto(
            item.copy(
                subtitle = p.subscriberCountText,
                thumbnail = avatar ?: item.thumbnail?.replace(Regex("=w\\d+-h\\d+"), "=w1200-h1200"),
                banner = item.thumbnail?.takeIf(::isWide),
            ),
            description = p.description,
            channelId = p.artist.channelId,
            subscribed = p.isSubscribed,
            monthlyListeners = p.monthlyListenerCount,
            sections = p.sections.map { s -> SectionDto(s.title, s.items.mapNotNull { it.toItem() }) }.filter { it.items.isNotEmpty() },
        )
    }

    /** A ytimg thumbnail's `sqp` query is a server-side crop; without it the picture is the whole 16:9 frame (hq720 where offered, else mqdefault). */
    private fun fullFrame(url: String?): String? {
        val id = url?.let { Regex("^(https://i\\.ytimg\\.com/vi/[^/]+)/(\\w+)\\.jpg").find(it) } ?: return url
        return id.groupValues[1] + "/" + (if (id.groupValues[2] == "hq720") "hq720" else "mqdefault") + ".jpg"
    }

    private fun isWide(url: String) =
        Regex("=w(\\d+)-h(\\d+)").find(url)?.destructured?.let { (w, h) -> w.toInt() > h.toInt() } == true

    private fun SongItem.toDto() = TrackDto(id, title, artists.map { it.name }, album?.name, duration, thumbnail, "youtube", artists.firstOrNull()?.id, album?.id, explicit, isVideoSong)
}
