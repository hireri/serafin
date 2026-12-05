package android.content

import android.content.pm.PackageManager
import com.metrolist.music.utils.DesktopPaths
import java.io.File
import java.util.Properties

/**
 * Minimal desktop stand-in for android.content.Context. Upstream code only ever asks it for
 * app metadata, shared preferences, or passes it through to preference lookups; widen it only
 * when the compiler asks.
 */
open class Context {
    open val packageName: String = "com.metrolist.desktop"
    open val packageManager: PackageManager = PackageManager()
    open val applicationContext: Context get() = this

    private val prefs = HashMap<String, SharedPreferences>()

    @Synchronized
    open fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
        prefs.getOrPut(name) { FilePreferences(File(DesktopPaths.dataDir, "$name.properties")) }

    companion object {
        const val MODE_PRIVATE = 0
    }
}

/** Same shape as the Android interface, so bytecode compiled against this shim also links against the real one (invokeinterface). */
interface SharedPreferences {
    fun getString(key: String, defValue: String?): String?
    fun getLong(key: String, defValue: Long): Long
    fun getBoolean(key: String, defValue: Boolean): Boolean
    fun edit(): Editor

    interface Editor {
        fun putString(key: String, value: String?): Editor
        fun putLong(key: String, value: Long): Editor
        fun putBoolean(key: String, value: Boolean): Editor
        fun remove(key: String): Editor
        fun apply()
    }
}

/** Properties-file backed SharedPreferences, enough for the string/long/boolean reads upstream does. */
internal class FilePreferences(private val file: File) : SharedPreferences {
    private val props = Properties().apply { if (file.exists()) file.inputStream().use(::load) }

    @Synchronized override fun getString(key: String, defValue: String?): String? = props.getProperty(key, defValue)
    @Synchronized override fun getLong(key: String, defValue: Long): Long = props.getProperty(key)?.toLongOrNull() ?: defValue
    @Synchronized override fun getBoolean(key: String, defValue: Boolean): Boolean = props.getProperty(key)?.toBooleanStrictOrNull() ?: defValue

    override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
        private val pending = LinkedHashMap<String, String?>()
        override fun putString(key: String, value: String?) = apply { pending[key] = value }
        override fun putLong(key: String, value: Long) = apply { pending[key] = value.toString() }
        override fun putBoolean(key: String, value: Boolean) = apply { pending[key] = value.toString() }
        override fun remove(key: String) = apply { pending[key] = null }
        override fun apply() = synchronized(this@FilePreferences) {
            pending.forEach { (k, v) -> if (v == null) props.remove(k) else props.setProperty(k, v) }
            file.outputStream().use { props.store(it, null) }
        }
    }
}
