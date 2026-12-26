package com.metrolist.innertubex.models

// Every request carries the locale the app chose, so this is only InnerTubeX's starting value.
internal actual fun defaultYouTubeLocale(): YouTubeLocale = YouTubeLocale(gl = "US", hl = "en")
