package dev.metrolist.desktop

import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertTrue

class MatchCacheTest {
    @Test
    fun `puts are saved, including ones made after an earlier save`() {
        val dir = Files.createTempDirectory("matches").toFile()
        val file = dir.resolve("matches.json")
        val cache = MatchCache(file)
        fun awaitSaved(key: String) {
            val end = System.currentTimeMillis() + 10_000
            while (!(file.exists() && "\"$key\"" in file.readText()) && System.currentTimeMillis() < end) Thread.sleep(50)
            assertTrue("\"$key\"" in file.readText(), "$key was never saved")
        }
        cache.put("a", null)
        cache.put("b", null)
        awaitSaved("b")
        cache.put("c", null) // the debounce must re-arm
        awaitSaved("c")
        dir.deleteRecursively()
    }
}
