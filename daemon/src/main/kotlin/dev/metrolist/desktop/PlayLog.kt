package dev.metrolist.desktop

import com.metrolist.music.utils.DesktopPaths
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File

/** One counted play from any source. `at` is epoch milliseconds, stamped here rather than trusted from the client. */
@Serializable data class PlayDto(val at: Long, val track: TrackDto)

/** Append-only JSON lines of counted plays, for the History & stats page. ponytail: read whole per request, index or trim if it passes ~100k plays. */
class PlayLog(private val file: File = File(DesktopPaths.dataDir, "plays.jsonl")) {
    private val json = Json { ignoreUnknownKeys = true }

    @Synchronized fun add(track: TrackDto, at: Long = System.currentTimeMillis()) {
        file.appendText(json.encodeToString(PlayDto(at, track)) + "\n")
    }

    /** Oldest first. A line cut short by a crash is skipped rather than losing the rest. */
    @Synchronized fun all(): List<PlayDto> =
        if (!file.exists()) emptyList() else file.useLines { l -> l.mapNotNull { runCatching { json.decodeFromString<PlayDto>(it) }.getOrNull() }.toList() }

    companion object {
        val default by lazy { PlayLog() }
    }
}
