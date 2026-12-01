package dev.metrolist.desktop

import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class RateGateTest {
    @Test
    fun onlyServerFailuresPauseTheGate() = runBlocking {
        val gate = RateGate(permits = 1, spacingMs = 0, backoffBaseMs = 10_000)
        gate.run { Result.failure<Unit>(IOException("offline")) }
        assertNotNull(withTimeoutOrNull(500) { gate.run { Result.success(Unit) } }) // network back: no pause
        gate.run { Result.failure<Unit>(IllegalStateException("failed (503)")) }
        assertNull(withTimeoutOrNull(500) { gate.run { Result.success(Unit) } }) // server pushback: paused
    }
}
