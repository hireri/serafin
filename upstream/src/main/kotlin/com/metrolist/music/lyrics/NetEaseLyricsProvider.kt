package com.metrolist.music.lyrics

import android.content.Context
import com.metrolist.music.constants.EnableNetEaseKey
import com.metrolist.music.utils.dataStore
import com.metrolist.music.utils.get
import com.metrolist.netease.NetEase

object NetEaseLyricsProvider : LyricsProvider {
    override val name = "NetEase"

    override fun isEnabled(context: Context): Boolean = context.dataStore[EnableNetEaseKey] ?: true

    override suspend fun getLyrics(context: Context, id: String, title: String, artist: String, duration: Int, album: String?): Result<String> =
        NetEase.getLyrics(title, artist, duration)
}
