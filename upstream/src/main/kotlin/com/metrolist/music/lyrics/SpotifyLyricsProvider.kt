package com.metrolist.music.lyrics

import android.content.Context
import com.metrolist.music.constants.EnableSpotifyLyricsKey
import com.metrolist.music.utils.dataStore
import com.metrolist.music.utils.get

/** Spotify's own lyrics. The row that orders and toggles them; the daemon's signed-in Spotify source does the fetching. */
object SpotifyLyricsProvider : LyricsProvider {
    override val name = "Spotify"

    override fun isEnabled(context: Context): Boolean = context.dataStore[EnableSpotifyLyricsKey] ?: true

    override suspend fun getLyrics(context: Context, id: String, title: String, artist: String, duration: Int, album: String?): Result<String> =
        Result.failure(UnsupportedOperationException("Spotify lyrics come from the Spotify source"))
}
