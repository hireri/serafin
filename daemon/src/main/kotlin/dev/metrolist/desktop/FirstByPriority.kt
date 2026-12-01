package dev.metrolist.desktop

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.TimeSource

/**
 * Runs every lookup at once and returns the answer of the earliest in the list that has one. Once any has answered,
 * the earlier ones get [graceMs] more before the best answer in hand wins.
 * ponytail: fixed grace and timeout; a slow preferred provider loses to a faster one past them.
 */
suspend fun <T : Any> firstByPriority(lookups: List<suspend () -> T?>, graceMs: Long = 2_000, timeoutMs: Long = 10_000): T? = coroutineScope {
    val done = Channel<Pair<Int, T?>>(Channel.UNLIMITED)
    val jobs = lookups.mapIndexed { i, lookup ->
        launch {
            var found: T? = null
            try {
                found = withTimeoutOrNull(timeoutMs) { lookup() }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // counts as no answer
            } finally {
                done.trySend(i to found)
            }
        }
    }
    val answers = HashMap<Int, T?>()
    var best: Int? = null
    var deadline: TimeSource.Monotonic.ValueTimeMark? = null
    while (answers.size < lookups.size && best?.let { b -> (0 until b).all { it in answers } } != true) {
        val left = deadline?.let { -it.elapsedNow() }
        val (i, answer) = (if (left == null) done.receive() else withTimeoutOrNull(left) { done.receive() }) ?: break
        answers[i] = answer
        if (answer != null) {
            if (best == null) deadline = TimeSource.Monotonic.markNow() + graceMs.milliseconds
            best = minOf(i, best ?: i)
        }
    }
    jobs.forEach { it.cancel() }
    best?.let { answers[it] }
}
