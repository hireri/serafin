package dev.metrolist.desktop

import com.metrolist.music.utils.potoken.PoTokenGenerator
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import kotlin.time.measureTimedValue

class PoTokenTest {
    /** Live: needs SERAFIN_POTOKEN_HELPER (the built helper), a display and YouTube; passes without doing anything otherwise. */
    @Test
    fun `an idle webview is closed and rebuilt by the next request`() = runBlocking {
        if (System.getenv("SERAFIN_POTOKEN_HELPER") == null) return@runBlocking
        PoToken.install()
        PoToken.idleMs = 5_000
        val mint = PoTokenGenerator.provider!!
        repeat(2) { round ->
            val (token, took) = measureTimedValue { mint("dQw4w9WgXcQ", "serafin-test") }
            assertNotNull(token, "no token in round $round")
            // Taken while alive: WebKit's processes would be re-parented, not listed, if they outlived the helper.
            val webview = ProcessHandle.current().descendants().toList()
            assertTrue(webview.isNotEmpty())
            Thread.sleep(PoToken.idleMs + 3_000)
            println("round $round: token in $took, ${webview.size} processes, ${webview.count { it.isAlive }} alive after idle")
            assertTrue(webview.none { it.isAlive }, "webview still running after the idle limit")
        }
    }
}
