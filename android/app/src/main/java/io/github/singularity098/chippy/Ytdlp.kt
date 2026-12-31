package io.github.singularity098.chippy

import android.annotation.SuppressLint
import android.content.Context
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import io.github.singularity098.chippy.core.YtdlpPrograms
import io.github.singularity098.chippy.core.YtdlpSource
import java.io.File

/**
 * yt-dlp in the package, with its Python and QuickJS. youtubedl-android
 * unpacks them when an address first needs them (which takes some seconds)
 * and fetches newer ones; the engine runs them itself, told here how.
 */
class Ytdlp(private val context: Context) : YtdlpSource {
    // (Called by the engine, on the thread that opens the address.)
    override fun programs(renew: Boolean): YtdlpPrograms? = try {
        YoutubeDL.getInstance().init(context)
        val base = File(context.noBackupFilesDir, "youtubedl-android")
        val script = File(base, "yt-dlp/yt-dlp")
        try {
            useOurs(script)
        } catch (e: Exception) {
            Log.w("chippy", "the newer yt-dlp can't be unpacked", e)
        }
        if (renew) YoutubeDL.getInstance().updateYoutubeDL(context, YoutubeDL.UpdateChannel.STABLE)
        val python = File(base, "packages/python/usr")
        val bin = context.applicationInfo.nativeLibraryDir
        YtdlpPrograms(
            program = "$bin/libpython.so",
            args = listOf(script.path),
            env = mapOf(
                "LD_LIBRARY_PATH" to "$python/lib",
                "SSL_CERT_FILE" to "$python/etc/tls/cert.pem",
                "PYTHONHOME" to python.path,
                "PATH" to "${System.getenv("PATH")}:$bin",
                "HOME" to context.filesDir.path,
                "TMPDIR" to context.cacheDir.path,
                "XDG_CACHE_HOME" to context.cacheDir.path,
            ),
            qjs = "$bin/libqjs.so",
        )
    } catch (e: Throwable) {
        Log.e("chippy", "yt-dlp can't be made ready", e)
        null
    }

    /**
     * The yt-dlp that came with this Chippy (build-apk.sh), if it is newer
     * than the one unpacked before or fetched since.
     */
    @SuppressLint("DiscouragedApi")
    private fun useOurs(script: File) {
        // (By name: a debug build made without a connection has none.)
        val id = context.resources.getIdentifier("ytdlp_version", "raw", context.packageName)
        if (id == 0) return
        val ours = context.resources.openRawResource(id).bufferedReader().use { it.readText().trim() }
        val mark = File(script.parentFile, "unpacked")
        val unpacked = if (mark.exists()) mark.readText() else ""
        val fetched = YoutubeDL.getInstance().version(context).orEmpty()
        // (Dates, as 2026.12.12.)
        if (ours <= maxOf(unpacked, fetched)) return
        val new = File(script.parentFile, "new")
        context.resources.openRawResource(com.yausername.youtubedl_android.R.raw.ytdlp).use { from ->
            new.outputStream().use { from.copyTo(it) }
        }
        check(new.renameTo(script))
        mark.writeText(ours)
    }
}
