package dev.metrolist.desktop

import com.metrolist.innertube.utils.dropDeadConnections
import com.metrolist.music.utils.DesktopPaths
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/** librespot's reusable login, as the sign-in helper made it. `credentials` is passed back to the helper unread. */
@Serializable data class SpotifyLogin(val deviceId: String, val credentials: JsonObject)

/**
 * Spotify's web-player API ("pathfinder") with tokens minted by `serafin-login spotify-token` from the saved librespot
 * login. The login is only reported as lost when Spotify refuses it; a network or rate-limit failure keeps it.
 */
object SpotifyAuth {
    private const val PROFILE_HASH = "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0"
    private const val GQL = "https://api-partner.spotify.com/pathfinder/v2/query"
    private const val COLLECTION_PROTO = "application/vnd.collection-v2.spotify.proto"
    private const val UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36"
    /** The helper's exit code for a login Spotify no longer accepts. */
    private const val REJECTED = 2
    private const val UNREACHABLE = "Couldn't reach Spotify. Try again in a moment."
    private val json = Json { ignoreUnknownKeys = true }
    private val http = Http.client.newBuilder().connectTimeout(20, TimeUnit.SECONDS).readTimeout(30, TimeUnit.SECONDS)
        .dropDeadConnections(Http.client.connectionPool).build()

    class Tokens(val bearer: String, val clientToken: String?, val premium: Boolean? = null)
    private class Token(val login: SpotifyLogin, val tokens: Tokens, val expiresAt: Long, val mintedAt: Long = System.currentTimeMillis())

    @Volatile private var login: SpotifyLogin? = null
    @Volatile private var refused: SpotifyLogin? = null
    @Volatile private var cached: Token? = null
    private val lock = Mutex()
    private var mintFailedAt = 0L
    internal var retryAfterMs = 5_000L
    /** A login check asks Spotify for the account type again once the token is this old. */
    internal var recheckAfterMs = 10_000L

    // Spotifast's policy for Pathfinder: up to six requests at once with no spacing, and after a 429 nothing is sent
    // for Retry-After (1 s if absent, 30 s at most); older answers are shown meanwhile.
    private val inFlight = Semaphore(6)
    private const val MAX_RETRY_AFTER_S = 30L
    @Volatile private var blockedUntil = 0L
    private val answers = ConcurrentHashMap<String, Pair<Long, Any>>()
    private val refreshing = ConcurrentHashMap.newKeySet<String>()
    private val background = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private const val KEEP_MS = 5 * 60_000L
    /** The account's own pages, kept on disk so a restart shows them at once (Spotifast's account snapshots). */
    private val SNAPSHOT = setOf("profileAttributes", "libraryV3", "fetchLibraryTracks", "fetchPlaylist", "homeSection")
    private val snapshotRoot = File(DesktopPaths.dataDir, "cache/spotify")

    /** Runs the helper with the login: its exit code and standard output. Replaced in tests. */
    internal var mint: suspend (SpotifyLogin) -> Pair<Int, String> = ::runHelper

    fun set(value: SpotifyLogin?) {
        login = value
        refused = null
        cached = null
        mintFailedAt = 0
        blockedUntil = 0
        answers.clear()
    }

    val signedIn: Boolean get() = login != null && refused !== login

    /** Null when signed out or the login was refused; throws when Spotify cannot be reached right now. */
    suspend fun tokens(recheck: Boolean = false): Tokens? = lock.withLock {
        val current = login ?: return null
        if (refused === current) return null
        cached?.takeIf { it.login === current && System.currentTimeMillis() < it.expiresAt - 60_000 && !(recheck && System.currentTimeMillis() - it.mintedAt >= recheckAfterMs) }?.let { return it.tokens }
        // Offline: don't start the helper again for every request that arrives meanwhile.
        if (System.currentTimeMillis() - mintFailedAt < retryAfterMs) throw IOException(UNREACHABLE)
        val (code, out) = mint(current)
        // Signed out or in again while the helper ran: its answer belongs to the old login.
        if (login !== current) return null
        if (code == REJECTED) {
            refused = current
            return null
        }
        if (code != 0) {
            mintFailedAt = System.currentTimeMillis()
            // An IOException so the gate treats it as the network being down, not as Spotify pushing back.
            throw IOException(UNREACHABLE)
        }
        val body = json.parseToJsonElement(out).jsonObject
        val tokens = Tokens(body.getValue("bearer").jsonPrimitive.content, body["clientToken"]?.jsonPrimitive?.contentOrNull, body["premium"]?.jsonPrimitive?.booleanOrNull)
        cached = Token(current, tokens, System.currentTimeMillis() + (body["expiresIn"]?.jsonPrimitive?.longOrNull ?: 3600) * 1000)
        tokens
    }

    private suspend fun runHelper(login: SpotifyLogin): Pair<Int, String> = withContext(Dispatchers.IO) {
        val helper = System.getenv("SERAFIN_LOGIN_HELPER")?.takeIf { File(it).isFile } ?: error("The Spotify sign-in helper (serafin-login) is missing")
        val process = ProcessBuilder(helper, "spotify-token").redirectError(ProcessBuilder.Redirect.PIPE)
            .apply { environment()["SPOTIFY_LOGIN"] = json.encodeToString(SpotifyLogin.serializer(), login) }.start()
        // The helper gives up by itself after 20 s; this only covers one that hangs.
        if (!process.waitFor(30, TimeUnit.SECONDS)) {
            process.destroyForcibly()
            System.err.println("spotify-token: helper hung and was killed")
            return@withContext 1 to ""
        }
        val code = process.exitValue()
        // The helper's own reason ("timed out", a connection error), so a failure is not just "couldn't reach Spotify".
        if (code != 0) process.errorStream.bufferedReader().readText().trim().lineSequence().lastOrNull()?.let { System.err.println("spotify-token (exit $code): $it") }
        code to process.inputStream.bufferedReader().readText()
    }

    /**
     * Every call to Spotify goes through here. A fresh answer is reused; a stale one is returned at once and asked
     * again behind it; nothing is sent while Spotify says to wait.
     */
    @Suppress("UNCHECKED_CAST")
    suspend fun <T : Any> gated(key: String, keepMs: Long = KEEP_MS, block: suspend () -> T): T {
        val old = answers[key]
        if (old != null) {
            if (System.currentTimeMillis() - old.first >= keepMs && refreshing.add(key)) {
                background.launch { try { fetch(key, block) } catch (_: Exception) {} finally { refreshing.remove(key) } }
            }
            return old.second as T
        }
        return fetch(key, block)
    }

    private suspend fun <T : Any> fetch(key: String, block: suspend () -> T): T {
        val wait = (blockedUntil - System.currentTimeMillis()) / 1000
        if (wait > 0) error("Spotify asked Serafin to slow down. Try again in ${wait + 1} s.")
        val value = inFlight.withPermit { block() }
        if (answers.size > 200) answers.clear()
        answers[key] = System.currentTimeMillis() to value
        return value
    }

    /** A 429: wait as long as Spotify says, 1 s if it doesn't, 30 s at most. Returns the seconds waited out. */
    internal fun rateLimited(retryAfter: Long?): Long {
        val seconds = (retryAfter ?: 1L).coerceIn(0, MAX_RETRY_AFTER_S)
        blockedUntil = maxOf(blockedUntil, System.currentTimeMillis() + seconds * 1000)
        return seconds
    }

    /** The signed-in account's id, as playlist owners are named. */
    val username: String? get() = login?.credentials?.get("username")?.jsonPrimitive?.contentOrNull

    private fun snapshotFile(key: String): File? {
        val account = username ?: return null
        val digest = java.security.MessageDigest.getInstance("SHA-1").digest(key.toByteArray()).joinToString("") { "%02x".format(it) }
        return File(snapshotRoot, "${account.hashCode().toUInt()}/$digest.json")
    }

    /** One pathfinder query with the current tokens; returns its `data`. */
    suspend fun query(operation: String, hash: String, variables: JsonObject): JsonObject {
        val key = "$operation $variables"
        val file = if (operation in SNAPSHOT) snapshotFile(key) else null
        // A snapshot counts as an answer from when it was written, so a restart shows it and asks again behind it.
        if (file != null && !answers.containsKey(key)) runCatching { answers.putIfAbsent(key, file.lastModified() to json.parseToJsonElement(file.readText()).jsonObject) }
        return gated(key, keepFor(operation)) {
            // Signed in to another account meanwhile: this answer isn't theirs to keep.
            send(operation, hash, variables).also { data -> file?.takeIf { it == snapshotFile(key) }?.let { save(it, data) } }
        }
    }

    private fun save(file: File, data: JsonObject) = runCatching {
        file.parentFile.mkdirs()
        val tmp = File(file.parentFile, file.name + ".tmp").apply { writeText(data.toString()) }
        java.nio.file.Files.move(tmp.toPath(), file.toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING, java.nio.file.StandardCopyOption.ATOMIC_MOVE)
    }

    private suspend fun send(operation: String, hash: String, variables: JsonObject): JsonObject {
        val tokens = tokens() ?: error("Sign in to Spotify under Settings")
        val payload = buildJsonObject {
            put("variables", variables)
            put("operationName", operation)
            put("extensions", buildJsonObject { put("persistedQuery", buildJsonObject { put("version", 1); put("sha256Hash", hash) }) })
        }
        return withContext(Dispatchers.IO) {
            val request = Request.Builder().url(GQL)
                .header("Authorization", "Bearer ${tokens.bearer}").header("app-platform", "WebPlayer")
                .header("Origin", "https://open.spotify.com").header("User-Agent", UA)
                .apply { tokens.clientToken?.let { header("Client-Token", it) } }
                .post(payload.toString().toRequestBody("application/json".toMediaType())).build()
            http.newCall(request).execute().use { response ->
                if (response.code == 429) rateLimited(response.header("Retry-After")?.toLongOrNull())
                check(response.isSuccessful) { "Spotify $operation failed (${response.code})" }
                val root = json.parseToJsonElement(response.body.string()).jsonObject
                (root["data"] as? JsonObject) ?: error("Spotify $operation: ${root["errors"]?.jsonArray?.firstOrNull() ?: "no data"}")
            }
        }
    }

    /**
     * A song's lyrics from Spotify's own lyrics service, as LRC; empty when it has none. Lyrics don't change, so kept a
     * day. [cover] is the track's image URL: the official client names the album cover in the request, and every lookup
     * without it comes back 404.
     */
    suspend fun lyrics(trackId: String, cover: String? = null): String = gated("lyrics2 $trackId ${spotifyImageId(cover).orEmpty()}", 24 * 60 * 60_000L) {
        val tokens = tokens() ?: error("Sign in to Spotify under Settings")
        val image = spotifyImageId(cover)?.let { "/image/spotify:image:$it" }.orEmpty()
        withContext(Dispatchers.IO) {
            val request = Request.Builder().url("https://spclient.wg.spotify.com/color-lyrics/v2/track/$trackId$image?format=json&vocalRemoval=false&market=from_token")
                .header("Authorization", "Bearer ${tokens.bearer}").header("app-platform", "WebPlayer").header("User-Agent", UA)
                .apply { tokens.clientToken?.let { header("Client-Token", it) } }.build()
            http.newCall(request).execute().use { response ->
                if (response.code == 429) rateLimited(response.header("Retry-After")?.toLongOrNull())
                if (response.code == 404) return@use ""
                check(response.isSuccessful) { "Spotify lyrics failed (${response.code})" }
                spotifyLrc(json.parseToJsonElement(response.body.string()).jsonObject)
            }
        }
    }

    /** The id of the radio playlist Spotify makes for a track, album or artist; null when it makes none. */
    suspend fun radioPlaylist(uri: String): String? = gated("radio $uri", 60 * 60_000L) {
        val tokens = tokens() ?: error("Sign in to Spotify under Settings")
        withContext(Dispatchers.IO) {
            val request = Request.Builder().url("https://spclient.wg.spotify.com/inspiredby-mix/v2/seed_to_playlist/$uri?response-format=json")
                .header("Authorization", "Bearer ${tokens.bearer}").header("app-platform", "WebPlayer").header("User-Agent", UA)
                .apply { tokens.clientToken?.let { header("Client-Token", it) } }.build()
            http.newCall(request).execute().use { response ->
                if (response.code == 429) rateLimited(response.header("Retry-After")?.toLongOrNull())
                if (response.code == 404) return@use ""
                check(response.isSuccessful) { "Spotify radio failed (${response.code})" }
                spotifyRadioId(json.parseToJsonElement(response.body.string()).jsonObject)
            }
        }
    }.ifEmpty { null }

    private suspend fun <T> postCollection(
        url: String,
        op: String,
        payload: (user: String) -> ByteArray,
        read: (okhttp3.ResponseBody) -> T,
    ): T {
        val tokens = tokens() ?: error("Sign in to Spotify under Settings")
        val user = username ?: error("Spotify username unavailable")
        val body = payload(user)
        return withContext(Dispatchers.IO) {
            val request = Request.Builder().url(url)
                .header("Authorization", "Bearer ${tokens.bearer}").header("app-platform", "WebPlayer").header("User-Agent", UA)
                .header("Content-Type", COLLECTION_PROTO).header("Accept", COLLECTION_PROTO)
                .apply { tokens.clientToken?.let { header("Client-Token", it) } }
                .post(body.toRequestBody(COLLECTION_PROTO.toMediaType())).build()
            http.newCall(request).execute().use { response ->
                if (response.code == 429) rateLimited(response.header("Retry-After")?.toLongOrNull())
                check(response.isSuccessful) { "Spotify $op failed (${response.code})" }
                read(response.body)
            }
        }
    }

    /** Adds or removes a track, album (`set = "collection"`) or artist (`set = "artist"`) in Spotify's collection. */
    suspend fun collectionWrite(set: String, uri: String, on: Boolean) {
        postCollection("https://spclient.wg.spotify.com/collection/v2/write", "collection write", { user ->
            encodeCollectionWrite(user, set, uri, on)
        }) {}
    }

    /** Reports whether [uri] is in Spotify's collection [set] (`"collection"` or `"artist"`). */
    suspend fun collectionContains(set: String, uri: String): Boolean =
        postCollection("https://spclient.wg.spotify.com/collection/v2/contains", "collection contains", { user ->
            encodeCollectionContains(user, set, uri)
        }) { decodeCollectionContains(it.bytes()) }

    /** The catalogue barely changes; a person's own library and playlists do. */
    private fun keepFor(operation: String) = when (operation) {
        "getAlbum" -> 6 * 60 * 60_000L
        "queryArtistOverview", "queryArtistDiscographyAll" -> 60 * 60_000L
        "homeSection", "queryWhatsNewFeed" -> 15 * 60_000L
        else -> KEEP_MS
    }

    suspend fun status(): ServiceStatus {
        if (login == null) return ServiceStatus(false)
        return try {
            val premium = (tokens(recheck = true) ?: return ServiceStatus(false, error = "Sign in to Spotify again")).premium
            val profile = query("profileAttributes", PROFILE_HASH, buildJsonObject {})["me"]?.jsonObject?.get("profile")?.jsonObject
            val name = profile?.get("name")?.jsonPrimitive?.contentOrNull ?: profile?.get("username")?.jsonPrimitive?.contentOrNull ?: "Spotify"
            val avatar = (profile?.get("avatar") as? JsonObject)?.get("sources")?.jsonArray
                ?.maxByOrNull { it.jsonObject["width"]?.jsonPrimitive?.longOrNull ?: 0 }?.jsonObject?.get("url")?.jsonPrimitive?.contentOrNull
            ServiceStatus(true, UserDto(name, null, avatar), premium = premium)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // Still signed in: the saved login is fine, Spotify just can't be reached.
            ServiceStatus(true, error = e.message ?: e::class.simpleName)
        }
    }
}

/** The album cover's file id, which the lyrics endpoint names: a Spotify image URL ends in its 40 hexadecimal digits. */
internal fun spotifyImageId(url: String?): String? = url?.substringAfterLast('/')
    ?.takeIf { it.length == 40 && it.all { c -> c.isDigit() || c.lowercaseChar() in 'a'..'f' } }

/** The playlist id in a `seed_to_playlist` reply, or empty. */
internal fun spotifyRadioId(root: JsonObject): String = (root["mediaItems"] as? kotlinx.serialization.json.JsonArray).orEmpty()
    .firstNotNullOfOrNull { ((it as? JsonObject)?.get("uri") as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.takeIf { u -> u.startsWith("spotify:playlist:") } }
    ?.substringAfterLast(':').orEmpty()

/** Spotify's `color-lyrics` reply as LRC, timestamped when its lines are synced. */
internal fun spotifyLrc(root: JsonObject): String {
    val lyrics = root["lyrics"] as? JsonObject ?: return ""
    val synced = lyrics["syncType"]?.jsonPrimitive?.contentOrNull == "LINE_SYNCED"
    return (lyrics["lines"] as? kotlinx.serialization.json.JsonArray).orEmpty().mapNotNull { it as? JsonObject }.joinToString("\n") { l ->
        val words = l["words"]?.jsonPrimitive?.contentOrNull.orEmpty().replace("\u266a", "")
        val start = l["startTimeMs"]?.jsonPrimitive?.contentOrNull?.toLongOrNull()
        (if (synced && start != null) "[${lrcTimestamp(start)}]" else "") + words
    }.takeIf { it.isNotBlank() }.orEmpty()
}

/** Encodes a `collection2v2.WriteRequest` protobuf payload for Spotify's `collection/v2/write` endpoint. */
internal fun encodeCollectionWrite(
    username: String,
    set: String,
    uri: String,
    on: Boolean,
    nowSec: Long = System.currentTimeMillis() / 1000L,
): ByteArray {
    val item = ByteArrayOutputStream().apply {
        writeBytesField(0x0A, uri.toByteArray(Charsets.UTF_8))
        if (on) {
            write(0x10)
            writeVarint(nowSec)
        } else {
            write(0x18)
            writeVarint(1L)
        }
    }.toByteArray()
    return ByteArrayOutputStream().apply {
        writeBytesField(0x0A, username.toByteArray(Charsets.UTF_8))
        writeBytesField(0x12, set.toByteArray(Charsets.UTF_8))
        writeBytesField(0x1A, item)
    }.toByteArray()
}

/** Encodes a `collection2v2.ContainsRequest` protobuf payload for Spotify's `collection/v2/contains` endpoint. */
internal fun encodeCollectionContains(username: String, set: String, uri: String): ByteArray =
    ByteArrayOutputStream().apply {
        writeBytesField(0x0A, username.toByteArray(Charsets.UTF_8))
        writeBytesField(0x12, set.toByteArray(Charsets.UTF_8))
        writeBytesField(0x1A, uri.toByteArray(Charsets.UTF_8))
    }.toByteArray()

/** Decodes field 1 (`found`, repeated bool) from `collection2v2.ContainsResponse`. */
internal fun decodeCollectionContains(bytes: ByteArray): Boolean {
    var pos = 0
    fun readVarint(): Long? {
        var result = 0L
        var shift = 0
        while (pos < bytes.size) {
            val b = bytes[pos++].toInt() and 0xFF
            result = result or ((b and 0x7F).toLong() shl shift)
            if ((b and 0x80) == 0) return result
            shift += 7
            if (shift >= 64) return null
        }
        return null
    }
    while (pos < bytes.size) {
        val tag = readVarint()?.toInt() ?: return false
        val field = tag ushr 3
        val wire = tag and 0x07
        if (field == 1 && wire == 0) {
            val v = readVarint() ?: return false
            if (v != 0L) return true
        } else if (field == 1 && wire == 2) {
            val len = readVarint()?.toInt() ?: return false
            if (len < 0 || len > bytes.size - pos) return false
            if (len >= 1 && bytes[pos] != 0.toByte()) return true
            pos += len
        } else when (wire) {
            0 -> readVarint() ?: return false
            1 -> {
                if (bytes.size - pos < 8) return false
                pos += 8
            }
            2 -> {
                val len = readVarint()?.toInt() ?: return false
                if (len < 0 || len > bytes.size - pos) return false
                pos += len
            }
            5 -> {
                if (bytes.size - pos < 4) return false
                pos += 4
            }
            else -> return false
        }
    }
    return false
}

private fun ByteArrayOutputStream.writeBytesField(tag: Int, bytes: ByteArray) {
    write(tag)
    writeVarint(bytes.size.toLong())
    write(bytes)
}

private fun ByteArrayOutputStream.writeVarint(value: Long) {
    var v = value
    while (true) {
        if ((v and 0x7FL.inv()) == 0L) {
            write(v.toInt())
            return
        }
        write((v.toInt() and 0x7F) or 0x80)
        v = v ushr 7
    }
}
