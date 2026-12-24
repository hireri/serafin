package dev.metrolist.desktop

import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import android.content.Context
import com.metrolist.music.utils.DesktopPaths
import com.metrolist.music.utils.dataStore
import com.sun.net.httpserver.HttpServer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import javax.net.ssl.SSLHandshakeException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import java.io.File
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.security.MessageDigest
import java.security.SecureRandom
import java.time.Duration
import java.util.Base64
import java.util.Properties
import java.util.Timer
import kotlin.concurrent.schedule

@Serializable data class ListenBrainzCreds(val access: String, val refresh: String, val expiresAt: Long, val username: String)
@Serializable data class ListenBrainzDto(val configured: Boolean = false, val loggedIn: Boolean = false, val username: String? = null, val enabled: Boolean = false, val nowPlaying: Boolean = true, val error: String? = null)
@Serializable data class ListenBrainzReply(val query: String)
@Serializable data class ListenBrainzSettingsReq(val enabled: Boolean? = null, val nowPlaying: Boolean? = null)

/**
 * ListenBrainz scrobbling through MetaBrainz OAuth2 (authorization code + PKCE, loopback redirect).
 * The client id and secret are not in the sources: LISTENBRAINZ_CLIENT_ID / LISTENBRAINZ_CLIENT_SECRET in the environment,
 * or the same names in `listenbrainz.properties` in the data directory (or bundled in the daemon jar by release builds).
 * The client's play timer is shared with Last.fm and posts to the `/listenbrainz` routes the same way (see `LastFmTrackReq`).
 * ponytail: no likes (feedback needs a recording MBID) and no custom server URL.
 */
object ListenBrainz {
    private const val API = "https://api.listenbrainz.org/1"
    private const val OAUTH = "https://metabrainz.org/oauth2"
    // The registered redirect must match exactly, so the port is fixed.
    private const val PORT = 43821
    private const val REDIRECT = "http://127.0.0.1:$PORT/callback"
    private const val SCOPE = "profile listenbrainz:submit-listens"
    private val EnabledKey = booleanPreferencesKey("listenbrainzScrobblingEnable")
    private val NowPlayingKey = booleanPreferencesKey("listenbrainzUseNowPlaying")
    private val store = com.metrolist.music.utils.appContext().dataStore
    private val creds = CredentialStore()
    private val http = Http.client.newBuilder().connectTimeout(Duration.ofSeconds(10)).callTimeout(Duration.ofSeconds(15)).build()
    private val refreshLock = Mutex()
    @Volatile private var server: HttpServer? = null
    @Volatile private var error: String? = null
    /** The running sign-in's state and PKCE verifier. */
    @Volatile private var pending: Pair<String, String>? = null

    private fun key(name: String): String {
        val props = Properties().apply { runCatching { File(DesktopPaths.dataDir, "listenbrainz.properties").inputStream().use(::load) } }
        val bundled = Properties().apply { runCatching { ListenBrainz::class.java.getResourceAsStream("/listenbrainz.properties")?.use(::load) } }
        return listOf(System.getenv(name), props.getProperty(name), bundled.getProperty(name)).firstOrNull { !it.isNullOrBlank() }.orEmpty().trim()
    }

    private fun clientId() = key("LISTENBRAINZ_CLIENT_ID")
    private fun clientSecret() = key("LISTENBRAINZ_CLIENT_SECRET")

    private fun form(vararg kv: Pair<String, String>) = kv.joinToString("&") { (k, v) -> "$k=${URLEncoder.encode(v, "UTF-8")}" }

    /** A request in the shape the callers below build (OkHttp underneath; java.net.http does not exist on Android). */
    private class Req(val url: String) {
        val headers = LinkedHashMap<String, String>()
        var body: String? = null
        fun header(k: String, v: String) = apply { headers[k] = v }
        fun POST(b: String) = apply { body = b }
        fun GET() = this
    }

    private class Resp(val code: Int, val text: String) {
        fun statusCode() = code
        fun body() = text
    }

    private fun execute(req: Req): Resp {
        val type = req.headers.entries.firstOrNull { it.key.equals("Content-Type", true) }?.value?.toMediaTypeOrNull()
        val b = Request.Builder().url(req.url)
        req.headers.filterKeys { !it.equals("Content-Type", true) }.forEach { (k, v) -> b.header(k, v) }
        b.method(if (req.body == null) "GET" else "POST", req.body?.toByteArray()?.toRequestBody(type))
        return http.newCall(b.build()).execute().use { Resp(it.code, it.body.string()) }
    }

    /** MetaBrainz's servers drop roughly a third of new TLS connections during the handshake, before any request is sent, so retrying is safe. */
    private suspend fun send(req: Req): Resp = withContext(Dispatchers.IO) {
        repeat(4) {
            try {
                return@withContext execute(req)
            } catch (e: SSLHandshakeException) {
                delay(300)
            }
        }
        execute(req)
    }

    private suspend fun tokenRequest(vararg kv: Pair<String, String>): JsonObject {
        val res = send(Req("$OAUTH/token").header("Content-Type", "application/x-www-form-urlencoded")
            .POST((form("client_id" to clientId(), "client_secret" to clientSecret(), *kv))))
        val j = runCatching { Json.parseToJsonElement(res.body()).jsonObject }.getOrNull()
        require(res.statusCode() in 200..299 && j != null) { j?.get("error_description")?.jsonPrimitive?.content ?: "MetaBrainz answered ${res.statusCode()}" }
        return j
    }

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    suspend fun get(): ListenBrainzDto {
        val p = store.data.first()
        val c = creds.load().listenbrainz
        return ListenBrainzDto(clientId().isNotEmpty() && clientSecret().isNotEmpty(), c != null, c?.username, p[EnabledKey] ?: false, p[NowPlayingKey] ?: true, error)
    }

    suspend fun update(r: ListenBrainzSettingsReq): ListenBrainzDto {
        store.edit { e ->
            r.enabled?.let { e[EnabledKey] = it }
            r.nowPlaying?.let { e[NowPlayingKey] = it }
        }
        return get()
    }

    private fun b64(b: ByteArray) = Base64.getUrlEncoder().withoutPadding().encodeToString(b)

    /** Opens the loopback listener and returns the MetaBrainz page the user approves on; the sign-in completes in the background. */
    fun start(): LastFmAuthUrl {
        require(clientId().isNotEmpty() && clientSecret().isNotEmpty()) { "No ListenBrainz client id: set LISTENBRAINZ_CLIENT_ID and LISTENBRAINZ_CLIENT_SECRET (see listenbrainz.properties in the data folder)" }
        server?.stop(0)
        error = null
        val rnd = SecureRandom()
        val (state, verifier) = List(2) { b64(ByteArray(32).also(rnd::nextBytes)) }
        val challenge = b64(MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray()))
        pending = state to verifier
        // Android has no such class: there the app's own sign-in page catches the redirect and posts it to `/listenbrainz/auth/finish`.
        try { server = listen() } catch (e: NoClassDefFoundError) { }
        val url = "$OAUTH/authorize?" + form("response_type" to "code", "client_id" to clientId(), "redirect_uri" to REDIRECT, "scope" to SCOPE, "state" to state, "code_challenge" to challenge, "code_challenge_method" to "S256")
        return LastFmAuthUrl(url)
    }

    private fun listen(): HttpServer {
        val srv = try {
            HttpServer.create(InetSocketAddress(InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)), PORT), 0)
        } catch (e: java.io.IOException) {
            throw IllegalArgumentException("Port $PORT is in use, so ListenBrainz sign-in can't listen for the reply")
        }
        srv.createContext("/callback") { ex ->
            val msg = runCatching { runBlocking { reply(ex.requestURI.rawQuery.orEmpty()) } }.fold({ "Signed in. You can close this tab." }, { "Sign-in failed: ${it.message}" })
            val body = "<!doctype html><meta charset=utf-8><title>Serafin</title><body style=\"font:16px sans-serif;padding:2em\">${msg.replace("<", "&lt;")}</body>".toByteArray()
            ex.responseHeaders.add("Content-Type", "text/html; charset=utf-8")
            ex.sendResponseHeaders(200, body.size.toLong())
            ex.responseBody.use { it.write(body) }
            srv.stop(0)
        }
        srv.start()
        Timer(true).schedule(5 * 60_000L) { srv.stop(0) }
        return srv
    }

    /** Completes the sign-in from the query MetaBrainz put on the redirect; throws, and keeps the reason in [error], when it can't. */
    suspend fun reply(rawQuery: String) {
        val q = rawQuery.split("&").mapNotNull { it.split("=", limit = 2).takeIf { p -> p.size == 2 } }.associate { (k, v) -> k to URLDecoder.decode(v, "UTF-8") }
        try {
            val (state, verifier) = requireNotNull(pending) { "The sign-in took too long; start again" }
            require(q["state"] == state) { "The sign-in reply didn't match; start again" }
            val code = q["code"] ?: throw IllegalArgumentException(q["error_description"] ?: q["error"] ?: "ListenBrainz sign-in was cancelled")
            pending = null
            finish(code, verifier)
        } catch (e: Exception) {
            error = e.message ?: "ListenBrainz sign-in failed"
            throw e
        }
    }

    private suspend fun finish(code: String, verifier: String) {
        val t = tokenRequest("grant_type" to "authorization_code", "code" to code, "redirect_uri" to REDIRECT, "code_verifier" to verifier)
        val access = t.str("access_token")
        val info = send(Req("$OAUTH/userinfo").header("Authorization", "Bearer $access").GET())
        require(info.statusCode() in 200..299) { "Couldn't read your MetaBrainz profile (${info.statusCode()})" }
        val name = Json.parseToJsonElement(info.body()).jsonObject.str("username")
        creds.update { it.copy(listenbrainz = ListenBrainzCreds(access, t.str("refresh_token"), expiry(t), name)) }
    }

    private fun expiry(t: JsonObject) = System.currentTimeMillis() + (t["expires_in"]?.jsonPrimitive?.long ?: 3600L) * 1000

    /** The access token, refreshed first when it is about to expire. Refresh tokens rotate, so the new one is saved at once. */
    private suspend fun token(): String? = refreshLock.withLock {
        val c = creds.load().listenbrainz ?: return null
        if (c.expiresAt - System.currentTimeMillis() > 60_000) return c.access
        val t = try {
            tokenRequest("grant_type" to "refresh_token", "refresh_token" to c.refresh)
        } catch (e: IllegalArgumentException) {
            // A refused refresh token means the grant is gone; signing out lets the user sign in again.
            creds.update { it.copy(listenbrainz = null) }
            return null
        }
        val n = c.copy(access = t.str("access_token"), refresh = t["refresh_token"]?.jsonPrimitive?.content ?: c.refresh, expiresAt = expiry(t))
        creds.update { it.copy(listenbrainz = n) }
        n.access
    }

    suspend fun logout(): ListenBrainzDto {
        server?.stop(0)
        error = null
        creds.update { it.copy(listenbrainz = null) }
        return get()
    }

    /** True when the call went out and ListenBrainz accepted it; false when the setting or the login says to skip. */
    private suspend fun send(type: String, r: LastFmTrackReq, gate: (ListenBrainzDto) -> Boolean): Boolean {
        val s = get()
        if (!s.loggedIn || !s.enabled || !gate(s)) return false
        val token = token() ?: return false
        val listen = buildJsonObject {
            // playing_now must not carry listened_at.
            if (type == "single") put("listened_at", r.timestamp ?: (System.currentTimeMillis() / 1000))
            put("track_metadata", buildJsonObject {
                put("artist_name", r.artist)
                put("track_name", r.track)
                r.album?.let { put("release_name", it) }
                put("additional_info", buildJsonObject {
                    put("media_player", "Serafin")
                    put("submission_client", "Serafin")
                    r.duration?.let { put("duration", it) }
                })
            })
        }
        val body = buildJsonObject { put("listen_type", type); put("payload", buildJsonArray { add(listen) }) }
        val res = send(Req("$API/submit-listens").header("Authorization", "Bearer $token").header("Content-Type", "application/json").POST((body.toString())))
        check(res.statusCode() in 200..299) { "ListenBrainz answered ${res.statusCode()}" }
        return true
    }

    suspend fun nowPlaying(r: LastFmTrackReq) = send("playing_now", r) { it.nowPlaying }

    suspend fun scrobble(r: LastFmTrackReq) = send("single", r) { true }
}
