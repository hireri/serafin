package dev.metrolist.desktop

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals

class PlayLogTest {
    private fun track(id: String, src: String) = TrackDto(id, "t $id", listOf("a"), source = src)

    @Test
    fun keepsPlaysInOrderAndSkipsATornLine() {
        val f = File.createTempFile("plays", ".jsonl").apply { deleteOnExit() }
        val log = PlayLog(f)
        log.add(track("1", "yt"), 10)
        log.add(track("jf:2", "jf"), 20)
        f.appendText("{\"at\":30,\"tra")
        assertEquals(listOf("1" to 10L, "jf:2" to 20L), log.all().map { it.track.id to it.at })
    }
}
