package com.metrolist.innertubex.utils

import io.ktor.util.sha1 as ktorSha1

public actual fun sha1(input: String): String =
    ktorSha1(input.encodeToByteArray()).joinToString("") { (it.toInt() and 0xFF).toString(16).padStart(2, '0') }
