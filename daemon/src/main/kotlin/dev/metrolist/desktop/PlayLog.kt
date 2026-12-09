package dev.metrolist.desktop

import com.metrolist.music.utils.DesktopPaths
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File

/** One counted play from any source. `at` is epoch milliseconds, stamped here rather than trusted from the client. `dev` is the device it was played on when synced from another; null means this one. */
@Serializable data class PlayDto(val at: Long, val track: TrackDto, val dev: String? = null)

/** Append-only JSON lines of counted plays, for the History & stats page. ponytail: read whole per request, index or trim if it passes ~100k plays. */
class PlayLog(private val file: File = File(DesktopPaths.dataDir, "plays.jsonl")) {
    private val json = Json { ignoreUnknownKeys = true }

    @Synchronized fun add(track: TrackDto, at: Long = System.currentTimeMillis()) {
        append(json.encodeToString(PlayDto(at, track)) + "\n")
    }

    /** Appends, making the folder first: a fresh install has none yet and the play would be lost. */
    private fun append(text: String) {
        file.parentFile?.mkdirs()
        file.appendText(text)
    }

    /** Oldest first. A line cut short by a crash is skipped rather than losing the rest. */
    @Synchronized fun all(): List<PlayDto> =
        if (!file.exists()) emptyList() else file.useLines { l -> l.mapNotNull { runCatching { json.decodeFromString<PlayDto>(it) }.getOrNull() }.toList() }

    /** Appends the plays not already logged (same time and track), returning how many were new. */
    @Synchronized fun import(plays: List<PlayDto>): Int {
        val seen = all().mapTo(HashSet()) { it.at to it.track.id }
        val fresh = plays.filter { seen.add(it.at to it.track.id) }
        if (fresh.isNotEmpty()) append(fresh.joinToString("") { json.encodeToString(it) + "\n" })
        return fresh.size
    }

    companion object {
        val default by lazy { PlayLog() }
    }
}
