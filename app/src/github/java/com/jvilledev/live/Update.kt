package com.jvilledev.live

import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject

private const val REPO = "JvilleDev/live"
private const val APK = "live-remote-android.apk"
private const val MAX_SIZE = 512L * 1024 * 1024

/** A published release newer than the installed app. */
data class Update(val version: String, val size: Long, val sha256: String?) {
    val url get() = "https://github.com/$REPO/releases/download/v$version/$APK"
}

private fun numbers(version: String): List<Int>? {
    if (!Regex("""\d+\.\d+\.\d+""").matches(version)) return null
    return version.split('.').map { it.toIntOrNull() ?: return null }
}

/** Both as `X.Y.Z`; anything else is never newer. */
fun isNewer(version: String, installed: String): Boolean {
    val a = numbers(version) ?: return false
    val b = numbers(installed) ?: return false
    val i = a.indices.firstOrNull { a[it] != b[it] } ?: return false
    return a[i] > b[i]
}

/** The answer of GitHub's `releases/latest`; `null` when there is nothing to offer. */
fun parseRelease(json: String, installed: String): Update? = try {
    val release = JSONObject(json)
    val tag = release.getString("tag_name")
    val version = tag.removePrefix("v")
    val assets = release.getJSONArray("assets")
    val asset = (0 until assets.length()).map(assets::getJSONObject).firstOrNull { it.optString("name") == APK }
    val size = asset?.optLong("size") ?: 0
    val digest = asset?.takeUnless { it.isNull("digest") }?.getString("digest")
    val sha256 = digest?.let { Regex("sha256:([0-9a-fA-F]{64})").matchEntire(it)?.groupValues?.get(1)?.lowercase() }
    // A checksum that can't be read can't be checked, so that release is skipped.
    val usable = tag.startsWith("v") && isNewer(version, installed) && size in 1..MAX_SIZE &&
        (digest == null || sha256 != null)
    if (usable) Update(version, size, sha256) else null
} catch (_: JSONException) {
    null
}

private fun open(url: String): HttpURLConnection {
    // Redirects from HTTPS to HTTP are not followed by HttpURLConnection.
    val http = URL(url).openConnection() as HttpURLConnection
    http.connectTimeout = 10_000
    http.readTimeout = 30_000
    http.setRequestProperty("User-Agent", "LiveRemote")
    return http
}

/** Silent on any failure: no network is not worth a message. */
suspend fun latestUpdate(installed: String): Update? = withContext(Dispatchers.IO) {
    try {
        val http = open("https://api.github.com/repos/$REPO/releases/latest")
        http.setRequestProperty("Accept", "application/vnd.github+json")
        try {
            if (http.responseCode != 200) return@withContext null
            parseRelease(http.inputStream.bufferedReader().use { it.readText() }, installed)
        } finally {
            http.disconnect()
        }
    } catch (_: IOException) {
        null
    }
}

/** Leaves the APK in [file] only if it is complete and matches the release. */
suspend fun downloadUpdate(update: Update, file: File, progress: (Float) -> Unit) = withContext(Dispatchers.IO) {
    var complete = false
    val http = open(update.url)
    try {
        if (http.responseCode != 200) throw IOException("HTTP ${http.responseCode}")
        file.parentFile?.mkdirs()
        val digest = MessageDigest.getInstance("SHA-256")
        var total = 0L
        http.inputStream.use { input ->
            file.outputStream().use { output ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    coroutineContext.ensureActive()
                    val read = input.read(buffer)
                    if (read < 0) break
                    total += read
                    if (total > update.size) throw IOException("Too large")
                    output.write(buffer, 0, read)
                    digest.update(buffer, 0, read)
                    progress(total.toFloat() / update.size)
                }
            }
        }
        val sha256 = digest.digest().joinToString("") { "%02x".format(it) }
        if (total != update.size || (update.sha256 != null && sha256 != update.sha256)) {
            throw IOException("Checksum mismatch")
        }
        complete = true
    } finally {
        http.disconnect()
        if (!complete) file.delete()
    }
}
