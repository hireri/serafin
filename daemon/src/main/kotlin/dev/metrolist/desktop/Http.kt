package dev.metrolist.desktop

import okhttp3.OkHttpClient

/** Shared OkHttp client so callers reuse one connection pool, dispatcher, and task runner. */
object Http {
    val client: OkHttpClient = OkHttpClient.Builder().build()
}
