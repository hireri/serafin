package dev.metrolist.desktop

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class LinksTest {
    @Test
    fun parses() {
        assertEquals(Links.Link(Links.Service.YOUTUBE, "song", "dQw4w9WgXcQ"), Links.parse("https://youtu.be/dQw4w9WgXcQ?si=x"))
        assertEquals(Links.Link(Links.Service.YOUTUBE, "song", "dQw4w9WgXcQ"), Links.parse("music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD1"))
        assertEquals(Links.Link(Links.Service.YOUTUBE, "playlist", "PL1"), Links.parse("https://www.youtube.com/playlist?list=PL1"))
        assertEquals(Links.Link(Links.Service.YOUTUBE, "album", "MPREb_1"), Links.parse("https://music.youtube.com/browse/MPREb_1"))
        assertEquals(Links.Link(Links.Service.SPOTIFY, "song", "4PTG"), Links.parse("https://open.spotify.com/intl-de/track/4PTG?si=a"))
        assertEquals(Links.Link(Links.Service.SPOTIFY, "album", "6N9"), Links.parse("spotify:album:6N9"))
        assertEquals(Links.Link(Links.Service.APPLE, "song", "2", "de"), Links.parse("https://music.apple.com/de/album/x/1?i=2"))
        assertEquals(Links.Link(Links.Service.APPLE, "album", "1", "us"), Links.parse("https://music.apple.com/us/album/x/1"))
        assertNull(Links.parse("https://music.apple.com/us/playlist/x/pl.abc"))
        assertNull(Links.parse("https://example.com/watch?v=1"))
        assertNull(Links.parse("never gonna give you up"))
    }
}
