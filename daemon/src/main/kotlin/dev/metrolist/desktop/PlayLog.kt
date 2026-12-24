package dev.metrolist.desktop

import com.metrolist.music.utils.DesktopPaths
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File

/** One counted play from any source. `at` is epoch milliseconds, stamped here rather than trusted from the client. `dev` is the device it was played on when synced from another; null means this one. */
@Serializable data class PlayDto(val at: Long, val track: TrackDto, val dev: String? = null)

/** Append-only JSON lines of counted plays, for the History & stats page. */
class PlayLog(private val file: File = File(DesktopPaths.dataDir, "plays.jsonl")) {
    private val json = Json { ignoreUnknownKeys = true }
    private var cache: MutableList<PlayDto>? = null

    private fun ensureLoaded(): MutableList<PlayDto> =
        cache ?: (if (!file.exists()) mutableListOf() else file.useLines { l ->
            l.mapNotNull { runCatching { json.decodeFromString<PlayDto>(it) }.getOrNull() }.toMutableList()
        }).also { cache = it }

    @Synchronized fun add(track: TrackDto, at: Long = System.currentTimeMillis()) {
        val entry = PlayDto(at, track)
        append(json.encodeToString(entry) + "\n")
        cache?.add(entry)
    }

    /** Appends, making the folder first: a fresh install has none yet and the play would be lost. */
    private fun append(text: String) {
        file.parentFile?.mkdirs()
        file.appendText(text)
    }

    /** Oldest first. A line cut short by a crash is skipped rather than losing the rest. */
    @Synchronized fun all(): List<PlayDto> = ensureLoaded().toList()

    /** Appends the plays not already logged (same time and track), returning how many were new. */
    @Synchronized fun import(plays: List<PlayDto>): Int {
        val current = ensureLoaded()
        val seen = current.mapTo(HashSet()) { it.at to it.track.id }
        val fresh = plays.filter { seen.add(it.at to it.track.id) }
        if (fresh.isNotEmpty()) {
            append(fresh.joinToString("") { json.encodeToString(it) + "\n" })
            current.addAll(fresh)
        }
        return fresh.size
    }

    companion object {
        val default by lazy { PlayLog() }
    }
}
