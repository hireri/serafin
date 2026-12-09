package dev.metrolist.desktop

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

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

    @Test
    fun writesMakeTheFolderFirst() {
        // A fresh install: the data folder is missing, and these are the first plays written into it.
        val dir = File.createTempFile("plays", "").apply { delete(); deleteOnExit() }
        val f = File(dir, "nested/data/plays.jsonl")
        val log = PlayLog(f)
        log.add(track("1", "yt"), 10)
        assertEquals(1, log.import(listOf(PlayDto(20, track("jf:2", "jf"), "a"))))
        assertTrue(f.exists())
        assertEquals(listOf(10L, 20L), PlayLog(f).all().map { it.at })
    }

    @Test
    fun importSkipsPlaysAlreadyLogged() {
        val f = File.createTempFile("plays", ".jsonl").apply { deleteOnExit() }
        val log = PlayLog(f)
        log.add(track("1", "yt"), 10)
        val incoming = listOf(PlayDto(10, track("1", "yt"), "a"), PlayDto(20, track("1", "yt"), "a"), PlayDto(20, track("1", "yt"), "a"))
        assertEquals(1, log.import(incoming))
        assertEquals(0, log.import(incoming))
        assertEquals(listOf(10L, 20L), log.all().map { it.at })
    }
}
