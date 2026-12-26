import io.ktor.client.HttpClient
import io.ktor.client.engine.darwin.Darwin
import kotlinx.coroutines.runBlocking
import kotlin.experimental.ExperimentalNativeApi

private val streams by lazy { Streams { HttpClient(Darwin, it) } }

/** Blocks. */
@OptIn(ExperimentalNativeApi::class)
@CName("serafin_stream")
fun stream(id: String): String = runBlocking { streams.resolve(id) }
