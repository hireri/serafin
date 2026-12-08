package dev.metrolist.desktop

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import kotlinx.coroutines.runBlocking
import java.net.InetSocketAddress
import java.util.Collections
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class JellyfinSourceTest {
    private val seen = Collections.synchronizedList(mutableListOf<String>())
    private var logins = 0
    private var added = ""
    private var rejectNext = false
    private var password = "pw"
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/") { x ->
            seen += "${x.requestMethod} ${x.requestURI}"
            val path = x.requestURI.path
            val body = x.requestBody.readBytes().decodeToString()
            if (path.startsWith("/Sessions/Playing")) seen += body
            when {
                path == "/System/Info/Public" -> x.reply(200, """{"ProductName":"Jellyfin Server","Version":"10.9.11"}""")
                path == "/Users/AuthenticateByName" -> if (body.contains("\"Pw\":\"$password\"")) {
                    logins++
                    x.reply(200, """{"AccessToken":"tok$logins","User":{"Id":"u1"}}""")
                } else x.reply(401, "")
                rejectNext && x.requestHeaders.getFirst("X-Emby-Token") == "tok1" -> { rejectNext = false; x.reply(401, "") }
                path == "/Items" && x.requestURI.query.contains("AlbumArtistIds=ar1") -> x.reply(200, """{"Items":[$ALBUM]}""")
                path == "/Items/a1" -> x.reply(200, ALBUM)
                path == "/Items/p1" -> x.reply(200, """{"Id":"p1","Name":"MyMix","Type":"Playlist","UserData":{"IsFavorite":true}}""")
                path == "/Items/ar1" -> x.reply(200, """{"Id":"ar1","Name":"Main","Type":"MusicArtist"}""")
                path == "/Items/ar2" -> x.reply(200, """{"Id":"ar2","Name":"Fav","Type":"MusicArtist","UserData":{"IsFavorite":true}}""")
                path == "/Items" && x.requestURI.query.contains("SortBy=DateCreated") -> x.reply(200, """{"Items":[$added]}""")
                path == "/Items" && x.requestURI.query.contains("Audio") -> x.reply(200, ITEMS)
                path == "/Items" && x.requestURI.query.contains("Ids=") -> x.reply(200, """{"Items":[$SONG2,$SONG]}""")
                path == "/Items/s1" -> x.reply(200, SONG)
                path == "/Items/s1/InstantMix" -> x.reply(200, ITEMS)
                path.startsWith("/Sessions/") || path.startsWith("/UserFavoriteItems/") -> x.reply(204, "")
                else -> x.reply(200, """{"Items":[]}""")
            }
        }
        start()
    }
    private fun HttpExchange.reply(code: Int, s: String) {
        val b = s.toByteArray()
        sendResponseHeaders(code, if (code == 204) -1 else b.size.toLong())
        if (code != 204) responseBody.use { it.write(b) }
        close()
    }
    private fun source() = JellyfinSource(SourceConfig("jellyfin-t", "jellyfin", "J", "http://127.0.0.1:${server.address.port}/", "aveline", "pw"))

    @AfterTest fun stop() = server.stop(0)

    @Test fun testReportsVersionAndWrongPassword() = runBlocking {
        val ok = source().test()
        assertTrue(ok.ok); assertEquals("Jellyfin 10.9.11 as aveline", ok.detail)
        password = "other"
        val bad = source().test()
        assertFalse(bad.ok); assertEquals("Wrong username or password", bad.error)
    }

    @Test fun reauthenticatesOnceOn401() = runBlocking {
        val s = source()
        s.search("x", "song")
        rejectNext = true
        s.search("x", "song")
        assertEquals(2, logins)
    }

    @Test fun searchMapsSongs() = runBlocking {
        val r = source().search("hey", "song").single()
        assertEquals("song", r.type); assertEquals("s1", r.id); assertEquals("Artist", r.subtitle)
        assertEquals(215, r.durationSec); assertEquals("a1", r.albumId); assertEquals("ar1", r.artistId)
        assertTrue(r.thumbnail!!.contains("/Items/s1/Images/Primary") && !r.thumbnail!!.contains("api_key"))
        assertTrue(seen.any { it.contains("searchTerm=hey") && it.contains("IncludeItemTypes=Audio") })
    }

    @Test fun streamIsProgressiveOriginal() = runBlocking {
        val s = source().stream("s1")
        assertTrue(s.url.endsWith("/Audio/s1/stream?static=true&api_key=tok1"))
        assertEquals("audio/flac", s.mimeType); assertEquals(215, s.durationSec); assertEquals(900000, s.bitrate)
        assertEquals(-10.0, s.loudnessLufs); assertTrue(s.headers.isEmpty()); assertFalse(s.useRangeChunks)
    }

    @Test fun homeSkipsEmptyShelvesAndReportsPlay() = runBlocking {
        val src = source()
        val shelves = src.home().mapNotNull { it.shelf }
        assertEquals(listOf("continue", "played", "mixes"), shelves)
        src.reportPlay("s1", "stop", 0.0)
        assertTrue(seen.any { it.startsWith("POST /Sessions/Playing/Stopped") })
    }

    @Test fun reportsStartProgressPausedAndStopWithPosition() = runBlocking {
        val src = source()
        src.reportPlay("s1", "start", 12.5)
        src.reportPlay("s1", "progress", 20.0, paused = true)
        src.reportPlay("s1", "stop", 30.0)
        val i = seen.indexOfFirst { it == "POST /Sessions/Playing" }
        assertTrue(seen[i + 1].contains("\"PositionTicks\":125000000") && seen[i + 1].contains("\"IsPaused\":false"))
        val p = seen.indexOfFirst { it.startsWith("POST /Sessions/Playing/Progress") }
        assertTrue(seen[p + 1].contains("\"PositionTicks\":200000000") && seen[p + 1].contains("\"IsPaused\":true"))
        val s = seen.indexOfFirst { it.startsWith("POST /Sessions/Playing/Stopped") }
        assertTrue(seen[s + 1].contains("\"PositionTicks\":300000000"))
    }

    @Test fun homeAsksJellyfinForRecentlyPlayedAndAddedTracks() = runBlocking {
        source().home()
        assertTrue(seen.any { it.contains("SortBy=DateCreated") && it.contains("IncludeItemTypes=Audio") })
        assertTrue(seen.any { it.contains("SortBy=DatePlayed") && it.contains("Filters=IsPlayed") })
        assertFalse(seen.any { it.contains("/UserItems/Resume") })
    }

    @Test fun recentlyAddedGroupsByAlbumAndKeepsPlayedTracks() = runBlocking {
        fun t(id: String, album: String) = """{"Id":"$id","Name":"$id","Type":"Audio","AlbumId":"$album","Album":"LP $album","AlbumArtist":"Main","AlbumPrimaryImageTag":"g","UserData":{"Played":true}}"""
        added = listOf(t("n1", "x"), t("n2", "y"), t("n3", "x")).joinToString(",")
        val recent = source().home().single { it.shelf == "recent" }.items
        assertEquals(listOf("album x LP x", "song n2 n2"), recent.map { "${it.type} ${it.id} ${it.title}" })
        assertEquals("Main", recent.first().subtitle); assertTrue(recent.first().thumbnail!!.contains("/Items/x/Images/Primary"))
        assertFalse(seen.any { it.contains("/Items/Latest") })
    }

    @Test fun artistPageIsShelvesNotATrackList() = runBlocking {
        val p = source().artist("s1")
        assertTrue(p.tracks.isEmpty())
        assertEquals("Top songs", p.sections.first().title)
        assertTrue(seen.any { it.contains("AlbumArtistIds=s1") } && seen.any { it.contains("ContributingArtistIds=s1") })
    }

    @Test fun albumShowsItsAlbumArtistAndDiscographyHasTracks() = runBlocking {
        val d = source().discography("ar1").single()
        assertEquals("Main · 2021", d.item.subtitle); assertEquals("main1", d.item.artistId)
        assertEquals(listOf("s1"), d.tracks.map { it.id })
    }

    @Test fun favoritesIsAPlaylist() = runBlocking {
        val s = source()
        assertEquals("favorites", s.library("playlists").first().id)
        assertEquals(listOf("s1"), s.playlist("favorites").tracks.map { it.id })
        assertTrue(seen.any { it.contains("Filters=IsFavorite") })
    }

    @Test fun randomDrawsFromTheWholeServerNotJustFavorites() = runBlocking {
        val s = source()
        assertTrue(Cap.RANDOM in s.caps)
        assertEquals(listOf("s1"), s.random().map { it.id })
        val q = seen.last { it.startsWith("GET /Items?") }
        assertTrue("SortBy=Random" in q && "IsFavorite" !in q)
    }

    @Test fun tracksByIdsKeepsRequestedOrderAndSkipsUnknown() = runBlocking {
        val r = source().tracksByIds(listOf("jellyfin-t:s1", "jellyfin-t:nope", "jellyfin-t:s2"))
        assertEquals(listOf("s1", "s2"), r.map { it.id })
        assertEquals(1, seen.count { it.startsWith("GET /Items?") && it.contains("Ids=s1%2Cnope%2Cs2") })
    }

    @Test fun saveAndSubscribeFollowJellyfinFavorites() = runBlocking {
        val s = source()
        val fav = s.library("playlists").first()
        assertFalse(fav.savable)
        assertFalse(s.playlist("favorites").item.savable)
        assertFailsWith<UnsupportedOperationException> { s.save("playlists", "favorites", true) }

        val alb = s.album("a1").item
        assertTrue(alb.savable); assertEquals(false, alb.saved)
        val pl = s.playlist("p1").item
        assertTrue(pl.savable); assertEquals(true, pl.saved)

        s.save("albums", "a1", true)
        s.save("albums", "a1", false)
        assertTrue(seen.any { it.startsWith("POST /UserFavoriteItems/a1?") })
        assertTrue(seen.any { it.startsWith("DELETE /UserFavoriteItems/a1?") })

        val ar1 = s.artist("ar1")
        assertEquals("ar1", ar1.channelId); assertFalse(ar1.subscribed)
        val ar2 = s.artist("ar2")
        assertEquals("ar2", ar2.channelId); assertTrue(ar2.subscribed)

        s.subscribe("ar1", true)
        s.subscribe("ar1", false)
        assertTrue(seen.any { it.startsWith("POST /UserFavoriteItems/ar1?") })
        assertTrue(seen.any { it.startsWith("DELETE /UserFavoriteItems/ar1?") })
    }

    private companion object {
        const val SONG2 = """{"Id":"s2","Name":"Two","Type":"Audio","Artists":["Artist"]}"""
        const val SONG = """{"Id":"s1","Name":"Hey","Type":"Audio","Artists":["Artist"],"ArtistItems":[{"Id":"ar1","Name":"Artist"}],"Album":"Alb","AlbumId":"a1","RunTimeTicks":2150000000,"ImageTags":{"Primary":"x"},"NormalizationGain":-8.0,"MediaSources":[{"Container":"flac","Bitrate":900000}]}"""
        const val ALBUM = """{"Id":"a1","Name":"Alb","Type":"MusicAlbum","ProductionYear":2021,"AlbumArtist":"Main","AlbumArtists":[{"Id":"main1","Name":"Main"}],"Artists":["Guest"],"ArtistItems":[{"Id":"g1","Name":"Guest"}]}"""
        const val ITEMS = """{"Items":[$SONG]}"""
    }
}
