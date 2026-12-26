package dev.metrolist.desktop

import android.content.Context
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import com.metrolist.innertube.YouTube
import com.metrolist.innertube.models.YouTubeLocale
import com.metrolist.music.constants.AudioQuality
import com.metrolist.music.constants.AudioQualityKey
import com.metrolist.music.constants.ContentCountryKey
import com.metrolist.music.constants.ContentLanguageKey
import com.metrolist.music.constants.CountryCodeToName
import com.metrolist.music.constants.LanguageCodeToName
import com.metrolist.music.constants.ProxyEnabledKey
import com.metrolist.music.constants.ProxyPasswordKey
import com.metrolist.music.constants.ProxyTypeKey
import com.metrolist.music.constants.ProxyUrlKey
import com.metrolist.music.constants.ProxyUsernameKey
import com.metrolist.music.constants.SYSTEM_DEFAULT
import com.metrolist.music.utils.dataStore
import kotlinx.coroutines.flow.first
import kotlinx.serialization.Serializable
import okhttp3.Credentials
import java.net.Authenticator
import java.net.InetSocketAddress
import java.net.PasswordAuthentication
import java.net.Proxy
import java.util.Locale

/** The settings stream and video resolution act on. The engine validates them and sends only what changed. */
@Serializable
data class SettingsDto(
    val audioQuality: String? = null,
    val contentLanguage: String? = null,
    val contentCountry: String? = null,
    val proxy: ProxyDto? = null,
)

@Serializable data class ProxyDto(val enabled: Boolean? = null, val type: String? = null, val url: String? = null, val username: String? = null, val password: String? = null)

object Settings {
    private val store = com.metrolist.music.utils.appContext().dataStore

    private suspend fun prefs() = store.data.first()

    suspend fun audioQuality(): AudioQuality =
        AudioQuality.entries.firstOrNull { it.name == prefs()[AudioQualityKey] } ?: AudioQuality.AUTO

    suspend fun update(req: SettingsDto) {
        store.edit { e ->
            req.audioQuality?.let { e[AudioQualityKey] = it }
            req.contentLanguage?.let { e[ContentLanguageKey] = it }
            req.contentCountry?.let { e[ContentCountryKey] = it }
            req.proxy?.let { p ->
                p.enabled?.let { e[ProxyEnabledKey] = it }
                p.type?.let { e[ProxyTypeKey] = it }
                p.url?.let { e[ProxyUrlKey] = it }
                p.username?.let { e[ProxyUsernameKey] = it }
                p.password?.let { e[ProxyPasswordKey] = it }
            }
        }
        if (req.contentLanguage != null || req.contentCountry != null || req.proxy != null) apply()
    }

    private fun parseAddress(url: String): InetSocketAddress? {
        val host = url.substringBeforeLast(':', "").takeIf { it.isNotBlank() } ?: return null
        val port = url.substringAfterLast(':').toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
        return InetSocketAddress.createUnresolved(host, port)
    }

    /** Mirrors upstream App.kt initializeSettings: locale and proxy of YouTube from the stored preferences. */
    suspend fun apply() {
        val p: Preferences = prefs()
        val locale = Locale.getDefault()
        YouTube.locale = YouTubeLocale(
            gl = p[ContentCountryKey]?.takeIf { it != SYSTEM_DEFAULT } ?: locale.country.takeIf { it in CountryCodeToName } ?: "US",
            hl = p[ContentLanguageKey]?.takeIf { it != SYSTEM_DEFAULT } ?: locale.language.takeIf { it in LanguageCodeToName } ?: "en",
        )

        val type = if (p[ProxyTypeKey] == "SOCKS") Proxy.Type.SOCKS else Proxy.Type.HTTP
        val address = if (p[ProxyEnabledKey] == true) p[ProxyUrlKey]?.let(::parseAddress) else null
        val username = p[ProxyUsernameKey].orEmpty()
        val password = p[ProxyPasswordKey].orEmpty()
        val auth = address != null && (username.isNotEmpty() || password.isNotEmpty())
        YouTube.proxyAuth = if (auth && type == Proxy.Type.HTTP) Credentials.basic(username, password) else null
        Authenticator.setDefault(
            if (auth && type == Proxy.Type.SOCKS) object : Authenticator() {
                override fun getPasswordAuthentication() = PasswordAuthentication(username, password.toCharArray())
            } else null,
        )
        YouTube.proxy = address?.let { Proxy(type, it) }
    }
}
