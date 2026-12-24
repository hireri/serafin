package dev.metrolist.desktop

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import java.io.File
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class SpotifyAuthTest {
    @Test
    fun cookieEraCredentialsStillLoadAndKeepOtherLogins() {
        val file = File.createTempFile("creds", ".json").apply {
            writeText("""{"youtube":{"cookie":"c"},"spotify":{"spDc":"old"}}""")
            deleteOnExit()
        }
        val creds = CredentialStore(file).load()
        assertEquals("c", creds.youtube?.cookie)
        assertNull(creds.spotify?.login)
    }

    @Test
    fun savedCredentialsStayReadableByOlderReleases() {
        val file = File.createTempFile("creds", ".json").apply { delete(); deleteOnExit() }
        CredentialStore(file).save(StoredCreds(spotify = SpotifyCreds(SpotifyLogin("device", JsonObject(emptyMap())))))
        assert("\"spDc\":\"\"" in file.readText())
    }

    @Test
    fun onlyARefusedLoginIsForgotten() = runBlocking {
        val login = SpotifyLogin("device", JsonObject(emptyMap()))
        var answer = 1 to ""
        var runs = 0
        SpotifyAuth.mint = { runs++; answer }

        SpotifyAuth.set(login)
        assertFailsWith<IOException> { SpotifyAuth.tokens() } // offline: still signed in
        assertFailsWith<IOException> { SpotifyAuth.tokens() }
        assertEquals(1, runs) // and the helper is not started again straight away
        assertEquals(true, SpotifyAuth.signedIn)
        SpotifyAuth.retryAfterMs = 0
        answer = 0 to """{"bearer":"b","clientToken":"c","expiresIn":3600,"premium":false}"""
        assertEquals("b", assertNotNull(SpotifyAuth.tokens()).bearer)
        assertEquals(false, SpotifyAuth.tokens()?.premium)
        SpotifyAuth.tokens()
        assertEquals(2, runs) // cached
        SpotifyAuth.recheckAfterMs = 0
        answer = 0 to """{"bearer":"b","clientToken":"c","expiresIn":3600,"premium":true}"""
        assertEquals(true, SpotifyAuth.tokens(recheck = true)?.premium) // a login check sees an upgrade
        assertEquals(3, runs)
        SpotifyAuth.recheckAfterMs = 10_000

        SpotifyAuth.set(SpotifyLogin("device", JsonObject(emptyMap())))
        answer = 2 to ""
        assertNull(SpotifyAuth.tokens())
        assertNull(SpotifyAuth.tokens())
        assertEquals(4, runs) // a refused login is not retried
        assertEquals(false, SpotifyAuth.signedIn)
        SpotifyAuth.set(null)
        SpotifyAuth.retryAfterMs = 5_000
    }

    @Test
    fun rateLimitsFollowRetryAfterAndKeepWhatWasAlreadyRead() = runBlocking {
        SpotifyAuth.set(null)
        assertEquals("kept", SpotifyAuth.gated("k") { "kept" })
        assertEquals(listOf(1L, 7L, 30L), listOf(SpotifyAuth.rateLimited(null), SpotifyAuth.rateLimited(7), SpotifyAuth.rateLimited(86_400)))
        assertEquals("kept", SpotifyAuth.gated<String>("k") { error("not called") })
        assertFailsWith<IllegalStateException> { SpotifyAuth.gated("new") { "sent while blocked" } }
        SpotifyAuth.set(null)
    }

    @Test
    fun aStaleAnswerIsShownWhileItIsAskedAgain() = runBlocking {
        SpotifyAuth.set(null)
        assertEquals("old", SpotifyAuth.gated("s", keepMs = 0) { "old" })
        val asked = kotlinx.coroutines.CompletableDeferred<Unit>()
        assertEquals("old", SpotifyAuth.gated("s", keepMs = 0) { asked.complete(Unit); "new" })
        kotlinx.coroutines.withTimeout(5_000) { asked.await() }
        kotlinx.coroutines.delay(50)
        assertEquals("new", SpotifyAuth.gated<String>("s") { error("fresh, not asked") })
        SpotifyAuth.set(null)
    }

    @Test
    fun theLyricsCoverComesFromTheTrackImage() {
        assertEquals("ab".repeat(20), spotifyImageId("https://i.scdn.co/image/${"ab".repeat(20)}"))
        assertNull(spotifyImageId("https://i.scdn.co/image/short"))
        assertNull(spotifyImageId(""))
        assertNull(spotifyImageId(null))
    }

    @Test
    fun spotifyLyricsBecomeLrc() {
        fun parse(sync: String) = spotifyLrc(kotlinx.serialization.json.Json.parseToJsonElement(
            """{"lyrics":{"syncType":"$sync","lines":[{"startTimeMs":"1500","words":"Hello"},{"startTimeMs":"62340","words":"\u266a"}]}}""",
        ) as JsonObject)
        assertEquals("[00:01.50]Hello\n[01:02.34]", parse("LINE_SYNCED"))
        assertEquals("Hello\n", parse("UNSYNCED"))
        assertEquals("", spotifyLrc(JsonObject(emptyMap())))
    }
}
