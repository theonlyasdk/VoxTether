package com.asdk.voxtether

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL

private const val LATEST_RELEASE_URL =
    "https://api.github.com/repos/theonlyasdk/VoxTether/releases/latest"

internal data class ReleaseUpdate(
    val version: String,
    val assetName: String,
    val downloadUrl: String,
    val sizeBytes: Long,
    val notes: String,
    val htmlUrl: String,
)

internal fun Context.appVersionName(): String {
    val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        packageManager.getPackageInfo(packageName, PackageManager.PackageInfoFlags.of(0))
    } else {
        @Suppress("DEPRECATION")
        packageManager.getPackageInfo(packageName, 0)
    }
    return info.versionName?.trim().orEmpty().ifEmpty { "0.0.0" }
}

internal fun compareSemver(a: String, b: String): Int {
    fun parse(raw: String): Pair<List<Int>, String> {
        val cleaned = raw.trim().trimStart('v', 'V')
        val core = cleaned.substringBefore('+').substringBefore('-')
        val pre = cleaned.substringBefore('+').substringAfter('-', "")
        val nums = core.split('.').map { it.toIntOrNull() ?: 0 }
        return listOf(
            nums.getOrElse(0) { 0 },
            nums.getOrElse(1) { 0 },
            nums.getOrElse(2) { 0 },
        ) to pre
    }
    val (na, pa) = parse(a)
    val (nb, pb) = parse(b)
    for (i in 0..2) {
        if (na[i] != nb[i]) return na[i].compareTo(nb[i])
    }
    if (pa.isEmpty() && pb.isNotEmpty()) return 1
    if (pa.isNotEmpty() && pb.isEmpty()) return -1
    return pa.compareTo(pb)
}

private fun openHttpsFollowingRedirects(
    urlString: String,
    accept: String,
    userAgent: String,
): HttpURLConnection {
    var current = urlString
    repeat(6) {
        require(current.startsWith("https://")) { "Update URL must use HTTPS" }
        val conn = (URL(current).openConnection() as HttpURLConnection).apply {
            instanceFollowRedirects = false
            connectTimeout = 10_000
            readTimeout = 25_000
            setRequestProperty("Accept", accept)
            setRequestProperty("User-Agent", userAgent)
        }
        val code = conn.responseCode
        if (code in 300..399) {
            val location = conn.getHeaderField("Location")
            conn.disconnect()
            check(!location.isNullOrBlank()) { "Redirect missing Location header" }
            current = URL(URL(current), location).toString()
            return@repeat
        }
        return conn
    }
    error("Too many redirects while fetching update")
}

internal suspend fun checkLatestRelease(currentVersion: String): ReleaseUpdate? =
    withContext(Dispatchers.IO) {
        val conn = openHttpsFollowingRedirects(
            LATEST_RELEASE_URL,
            accept = "application/vnd.github+json",
            userAgent = "VoxTether-Android/$currentVersion",
        )
        try {
            check(conn.responseCode in 200..299) {
                "Update check failed (HTTP ${conn.responseCode})"
            }
            val payload = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(payload)
            val tag = json.optString("tag_name").trim()
            val remoteVersion = tag.trimStart('v', 'V')
            if (remoteVersion.isEmpty() || compareSemver(remoteVersion, currentVersion) <= 0) {
                return@withContext null
            }
            val assets = json.optJSONArray("assets") ?: return@withContext null
            var best: JSONObject? = null
            for (i in 0 until assets.length()) {
                val asset = assets.getJSONObject(i)
                val name = asset.optString("name")
                if (!name.endsWith(".apk", ignoreCase = true)) continue
                val isDebug = name.contains("debug", ignoreCase = true)
                if (best == null || (!isDebug && best.optString("name").contains("debug", ignoreCase = true))) {
                    best = asset
                }
                if (name.contains("android", ignoreCase = true) && !isDebug) {
                    best = asset
                    break
                }
            }
            val chosen = best ?: return@withContext null
            val downloadUrl = chosen.optString("browser_download_url")
            if (!downloadUrl.startsWith("https://")) return@withContext null
            ReleaseUpdate(
                version = remoteVersion,
                assetName = chosen.optString("name"),
                downloadUrl = downloadUrl,
                sizeBytes = chosen.optLong("size", -1L),
                notes = json.optString("body").trim(),
                htmlUrl = json.optString("html_url").trim(),
            )
        } finally {
            conn.disconnect()
        }
    }

internal suspend fun downloadUpdateApk(
    context: Context,
    update: ReleaseUpdate,
    currentVersion: String,
    onProgress: (Float?) -> Unit,
): File = withContext(Dispatchers.IO) {
    val dir = File(context.cacheDir, "updates").apply { mkdirs() }
    dir.listFiles()?.forEach { old -> old.delete() }
    val safeName = update.assetName.replace(Regex("[^A-Za-z0-9._-]"), "_")
        .ifBlank { "VoxTether_${update.version}.apk" }
    val partFile = File(dir, "$safeName.part")
    val targetFile = File(dir, safeName)
    val conn = openHttpsFollowingRedirects(
        update.downloadUrl,
        accept = "application/octet-stream",
        userAgent = "VoxTether-Android/$currentVersion",
    )
    try {
        check(conn.responseCode in 200..299) {
            "Download failed (HTTP ${conn.responseCode})"
        }
        val expected = conn.contentLengthLong.takeIf { it > 0 } ?: update.sizeBytes.takeIf { it > 0 } ?: -1L
        withContext(Dispatchers.Main) { onProgress(if (expected > 0) 0f else null) }
        conn.inputStream.use { input ->
            FileOutputStream(partFile).use { output ->
                val buffer = ByteArray(16 * 1024)
                var total = 0L
                var lastReport = 0L
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    output.write(buffer, 0, read)
                    total += read
                    if (expected > 0 && (total - lastReport >= 64 * 1024 || total == expected)) {
                        lastReport = total
                        val fraction = (total.toFloat() / expected.toFloat()).coerceIn(0f, 1f)
                        withContext(Dispatchers.Main) { onProgress(fraction) }
                    }
                }
            }
        }
        check(partFile.length() > 0L) { "Downloaded update is empty" }
        if (update.sizeBytes > 0L) {
            check(partFile.length() == update.sizeBytes) {
                "Downloaded file size mismatch (${partFile.length()} of ${update.sizeBytes} bytes)"
            }
        }
        if (targetFile.exists()) targetFile.delete()
        check(partFile.renameTo(targetFile)) { "Could not prepare installer file" }
        withContext(Dispatchers.Main) { onProgress(1f) }
        targetFile
    } catch (error: Throwable) {
        partFile.delete()
        throw error
    } finally {
        conn.disconnect()
    }
}

internal fun installUpdateApk(context: Context, apkFile: File) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", apkFile)
    val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, "application/vnd.android.package-archive")
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    context.startActivity(intent)
}
