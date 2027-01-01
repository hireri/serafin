package dev.metrolist.desktop

import com.metrolist.innertube.YouTube

/** Mirrors what upstream App.kt does when the stored cookie / visitorData / dataSyncId change. */
object YouTubeAuth {
    suspend fun apply(creds: YouTubeCreds?) {
        if (creds == null) {
            YouTube.cookie = null
            YouTube.dataSyncId = null
            return
        }
        YouTube.useLoginForBrowse = true
        YouTube.cookie = creds.cookie
        YouTube.visitorData = creds.visitorData?.takeIf { it.isNotBlank() && it != "null" }
            ?: YouTube.visitorData().getOrNull()
        YouTube.dataSyncId = creds.dataSyncId?.let {
            // `channel||account` for a secondary channel, `account||` for the main one.
            it.substringBefore("||")
        }
    }
}
