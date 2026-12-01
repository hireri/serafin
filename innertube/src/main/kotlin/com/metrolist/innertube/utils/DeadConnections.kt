package com.metrolist.innertube.utils

import okhttp3.ConnectionPool
import okhttp3.OkHttpClient
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * After a network route change (VPN up/down, reconnect) pooled keep-alive connections are black-holed and every
 * request on them hangs until a timeout. HTTP/2 pings find dead connections in seconds, and a failed call empties
 * the pool so the next one dials fresh over the new route. Cancelled calls (a superseded search, say) don't count.
 */
fun OkHttpClient.Builder.dropDeadConnections(pool: ConnectionPool = ConnectionPool()): OkHttpClient.Builder =
    connectionPool(pool)
        .pingInterval(10, TimeUnit.SECONDS)
        .addInterceptor { chain ->
            try {
                chain.proceed(chain.request())
            } catch (e: IOException) {
                if (!chain.call().isCanceled()) pool.evictAll()
                throw e
            }
        }
