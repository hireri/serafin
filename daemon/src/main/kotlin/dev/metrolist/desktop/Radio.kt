package dev.metrolist.desktop

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withTimeout

/**
 * Radio for any song, album, artist or playlist: the source's own, else a mix of a few of its songs' radios, else (for a song)
 * the radio of the same song on another source. Results are namespaced.
 */
object Radio {
    private const val SEEDS = 5
    private const val TIMEOUT_MS = 30_000L
    /** Shorter, so one slow seed drops out of a mix instead of timing out the whole of it. */
    private const val SEED_MS = 15_000L

    suspend fun of(src: String, kind: Seed, id: String, title: String? = null, artist: String? = null): List<TrackDto> =
        // A song from a turned-off source (an imported Spotify list, say) still gets a radio, without reaching that service.
        if (kind == Seed.SONG && Sources.configs().any { it.id == src && !it.enabled }) borrow(others(src), title, artist)
        else of(Sources.use(src), others(src), kind, id, title, artist)

    private fun others(src: String): List<MusicSource> = Sources.configs().filter { it.enabled && it.id != src }
        .map { Sources.get(it.id) }.filter { Cap.RADIO in it.caps && Cap.SEARCH in it.caps }
        .sortedBy { it.config.id != "yt" }

    internal suspend fun of(source: MusicSource, others: List<MusicSource>, kind: Seed, id: String, title: String?, artist: String?): List<TrackDto> {
        val own = attempt { source.radio(kind, id)?.let { tracks -> tracks.map { it.of(source) } } }
        val first = own.getOrNull().orEmpty().filterNot { kind == Seed.SONG && it.id == Sources.fullId(source.config.id, id) }
        if (first.isNotEmpty()) return first
        val made = attempt {
            if (kind == Seed.SONG) borrow(others, title, artist) else mix(source, others, kind, id)
        }
        made.getOrNull()?.takeIf { it.isNotEmpty() }?.let { return it }
        // With nothing at all, the first real failure says more than an empty queue.
        (own.exceptionOrNull() ?: made.exceptionOrNull())?.let { throw it }
        return emptyList()
    }

    private suspend fun <T> attempt(ms: Long = TIMEOUT_MS, block: suspend () -> T): Result<T> = try {
        Result.success(withTimeout(ms) { block() })
    } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
        Result.failure(IllegalStateException("The radio took too long"))
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result.failure(e)
    }

    private suspend fun mix(source: MusicSource, others: List<MusicSource>, kind: Seed, id: String): List<TrackDto> = coroutineScope {
        val radios = seeds(source, kind, id).shuffled().take(SEEDS).map { s ->
            async { attempt(SEED_MS) { of(source, others, Seed.SONG, s.id, s.title, s.artists.firstOrNull()) }.getOrNull().orEmpty() }
        }.awaitAll()
        Mix.interleave(radios).distinctBy { it.id }.take(50)
    }

    /** The songs on the item's page, un-namespaced. An artist page without top songs offers its first album's. */
    private suspend fun seeds(source: MusicSource, kind: Seed, id: String): List<TrackDto> {
        val page = when (kind) {
            Seed.ALBUM -> source.album(id)
            Seed.PLAYLIST -> source.playlist(id)
            Seed.ARTIST -> source.artist(id)
            Seed.SONG -> return emptyList()
        }
        val items = page.sections.flatMap { it.items }
        return page.tracks.ifEmpty {
            items.filter { it.type == "song" }.map { TrackDto(it.id, it.title, listOfNotNull(it.subtitle), durationSec = it.durationSec, source = source.config.id) }
        }.ifEmpty { items.firstOrNull { it.type == "album" }?.let { source.album(it.id).tracks }.orEmpty() }
    }

    private suspend fun borrow(others: List<MusicSource>, title: String?, artist: String?): List<TrackDto> {
        if (title.isNullOrBlank()) return emptyList()
        var failure: Throwable? = null
        for (other in others) {
            val found = attempt {
                val hits = other.search("$title ${artist.orEmpty()}".trim(), "song")
                    .map { TrackDto(it.id, it.title, it.subtitle?.split(", ").orEmpty(), durationSec = it.durationSec, source = other.config.id) }
                val copy = Services.pickCopy(hits, title, artist.orEmpty(), null) ?: return@attempt emptyList()
                other.radio(Seed.SONG, copy.id).orEmpty().map { it.of(other) }
            }
            found.getOrNull()?.takeIf { it.isNotEmpty() }?.let { return it }
            failure = failure ?: found.exceptionOrNull()
        }
        failure?.let { throw it }
        return emptyList()
    }

    /** Mixed and borrowed tracks arrive namespaced; a source's own do not. */
    private fun TrackDto.of(source: MusicSource) = if (source.config.id == "yt") this else ns(source.config.id)
}
