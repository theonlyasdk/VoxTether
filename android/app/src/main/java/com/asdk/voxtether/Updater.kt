package com.asdk.voxtether

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.Locale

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

internal data class DownloadProgress(
    val downloadedBytes: Long,
    val totalBytes: Long,
    val bytesPerSecond: Long,
) {
    val fraction: Float?
        get() = if (totalBytes > 0L) (downloadedBytes.toFloat() / totalBytes.toFloat()).coerceIn(0f, 1f) else null
}

internal fun formatBytes(bytes: Long): String {
    if (bytes < 0L) return "–"
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) {
        return if (kb < 100.0) String.format(Locale.US, "%.1f KB", kb)
        else String.format(Locale.US, "%.0f KB", kb)
    }
    val mb = kb / 1024.0
    if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
    val gb = mb / 1024.0
    return String.format(Locale.US, "%.2f GB", gb)
}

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

internal fun Context.protocolVersion(): Int =
    runCatching {
        assets.open("protocol_version.txt").bufferedReader().use { it.readText().trim().toInt() }
    }.getOrDefault(1).coerceAtLeast(1)

private fun extractAssetVersion(assetName: String): String? {
    val stem = assetName.replace(Regex("""\.apk$""", RegexOption.IGNORE_CASE), "")
    for (part in stem.split('_')) {
        val candidate = part.trimStart('v', 'V')
        val core = candidate.substringBefore('-')
        val nums = core.split('.')
        if (nums.size == 3 && nums.all { it.isNotEmpty() && it.all(Char::isDigit) }) {
            return candidate
        }
    }
    return null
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
            if (remoteVersion.isEmpty()) {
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
            val effectiveVersion = extractAssetVersion(chosen.optString("name")) ?: remoteVersion
            if (compareSemver(effectiveVersion, currentVersion) <= 0) {
                return@withContext null
            }
            val downloadUrl = chosen.optString("browser_download_url")
            if (!downloadUrl.startsWith("https://")) return@withContext null
            ReleaseUpdate(
                version = effectiveVersion,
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
    onProgress: (DownloadProgress) -> Unit,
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
        withContext(Dispatchers.Main) { onProgress(DownloadProgress(0L, expected, 0L)) }
        conn.inputStream.use { input ->
            FileOutputStream(partFile).use { output ->
                val buffer = ByteArray(16 * 1024)
                var total = 0L
                val startNs = System.nanoTime()
                var lastReportNs = startNs
                var lastReportBytes = 0L
                var smoothedBps = 0.0
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    output.write(buffer, 0, read)
                    total += read
                    val nowNs = System.nanoTime()
                    val elapsedNs = nowNs - lastReportNs
                    if (elapsedNs >= 200_000_000L || (expected > 0 && total == expected)) {
                        val deltaBytes = total - lastReportBytes
                        val safeNs = elapsedNs.coerceAtLeast(1_000_000L)
                        val instantBps = deltaBytes * 1_000_000_000.0 / safeNs
                        smoothedBps = if (smoothedBps <= 0.0) instantBps
                        else smoothedBps * 0.6 + instantBps * 0.4
                        val fallbackAvg = if (nowNs > startNs) total * 1_000_000_000.0 / (nowNs - startNs) else 0.0
                        val bps = (if (smoothedBps > 0.0) smoothedBps else fallbackAvg).toLong().coerceAtLeast(0L)
                        lastReportNs = nowNs
                        lastReportBytes = total
                        val snapshot = DownloadProgress(total, expected, bps)
                        withContext(Dispatchers.Main) { onProgress(snapshot) }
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
        val finalSize = targetFile.length()
        val resolvedTotal = if (expected > 0L) expected else finalSize
        withContext(Dispatchers.Main) { onProgress(DownloadProgress(finalSize, resolvedTotal, 0L)) }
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

private sealed interface MarkdownBlock {
    data class Heading(val level: Int, val text: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
    data class Bullet(val indent: Int, val text: String) : MarkdownBlock
    data class Numbered(val number: String, val indent: Int, val text: String) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class Code(val code: String) : MarkdownBlock
    data object Divider : MarkdownBlock
}

private val OrderedListRegex = Regex("""^(\s*)(\d+)\.\s+(.*)$""")
private val BulletListRegex = Regex("""^(\s*)[-*+]\s+(.*)$""")
private val HeadingRegex = Regex("""^(#{1,4})\s+(.*)$""")
private val DividerRegex = Regex("""^(\*{3,}|-{3,}|_{3,})\s*$""")

private fun parseMarkdownBlocks(raw: String): List<MarkdownBlock> {
    val lines = raw.replace("\r\n", "\n").replace('\r', '\n').lines()
    val blocks = mutableListOf<MarkdownBlock>()
    val paragraphLines = mutableListOf<String>()
    var inCodeBlock = false
    val codeLines = mutableListOf<String>()

    fun flushParagraph() {
        if (paragraphLines.isNotEmpty()) {
            blocks += MarkdownBlock.Paragraph(paragraphLines.joinToString(" "))
            paragraphLines.clear()
        }
    }

    for (line in lines) {
        val trimmed = line.trim()
        if (trimmed.startsWith("```")) {
            flushParagraph()
            if (inCodeBlock) {
                blocks += MarkdownBlock.Code(codeLines.joinToString("\n"))
                codeLines.clear()
                inCodeBlock = false
            } else {
                inCodeBlock = true
            }
            continue
        }
        if (inCodeBlock) {
            codeLines += line
            continue
        }
        if (trimmed.isEmpty()) {
            flushParagraph()
            continue
        }
        if (DividerRegex.matches(trimmed)) {
            flushParagraph()
            blocks += MarkdownBlock.Divider
            continue
        }
        HeadingRegex.matchEntire(trimmed)?.let { match ->
            flushParagraph()
            blocks += MarkdownBlock.Heading(match.groupValues[1].length, match.groupValues[2].trim())
            return@let
        }?.also { continue }
        BulletListRegex.matchEntire(line)?.let { match ->
            flushParagraph()
            val indent = (match.groupValues[1].length / 2).coerceAtMost(3)
            blocks += MarkdownBlock.Bullet(indent, match.groupValues[2].trim())
            return@let
        }?.also { continue }
        OrderedListRegex.matchEntire(line)?.let { match ->
            flushParagraph()
            val indent = (match.groupValues[1].length / 2).coerceAtMost(3)
            blocks += MarkdownBlock.Numbered(match.groupValues[2], indent, match.groupValues[3].trim())
            return@let
        }?.also { continue }
        if (trimmed.startsWith(">")) {
            flushParagraph()
            blocks += MarkdownBlock.Quote(trimmed.removePrefix(">").trim())
            continue
        }
        paragraphLines += trimmed
    }
    if (inCodeBlock && codeLines.isNotEmpty()) {
        blocks += MarkdownBlock.Code(codeLines.joinToString("\n"))
    }
    flushParagraph()
    return blocks
}

private fun parseInlineMarkdown(
    text: String,
    strongColor: Color,
    codeBg: Color,
    linkColor: Color,
): AnnotatedString = buildAnnotatedString {
    var i = 0
    val len = text.length

    fun isWordChar(c: Char): Boolean = c.isLetterOrDigit()

    while (i < len) {
        when {
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i + 2) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = strongColor)) {
                        append(parseInlineMarkdown(text.substring(i + 2, end), strongColor, codeBg, linkColor))
                    }
                    i = end + 2
                } else {
                    append("**")
                    i += 2
                }
            }
            text.startsWith("__", i) -> {
                val end = text.indexOf("__", i + 2)
                if (end > i + 2) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = strongColor)) {
                        append(parseInlineMarkdown(text.substring(i + 2, end), strongColor, codeBg, linkColor))
                    }
                    i = end + 2
                } else {
                    append("__")
                    i += 2
                }
            }
            text.startsWith("~~", i) -> {
                val end = text.indexOf("~~", i + 2)
                if (end > i + 2) {
                    withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                        append(parseInlineMarkdown(text.substring(i + 2, end), strongColor, codeBg, linkColor))
                    }
                    i = end + 2
                } else {
                    append("~~")
                    i += 2
                }
            }
            text[i] == '`' -> {
                val end = text.indexOf('`', i + 1)
                if (end > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            background = codeBg,
                            color = strongColor,
                        ),
                    ) {
                        append(text.substring(i + 1, end))
                    }
                    i = end + 1
                } else {
                    append('`')
                    i += 1
                }
            }
            text[i] == '[' -> {
                val labelEnd = text.indexOf(']', i + 1)
                if (labelEnd > i + 1 && labelEnd + 1 < len && text[labelEnd + 1] == '(') {
                    val urlEnd = text.indexOf(')', labelEnd + 2)
                    if (urlEnd > labelEnd + 2) {
                        val label = text.substring(i + 1, labelEnd)
                        val url = text.substring(labelEnd + 2, urlEnd).trim()
                        if (url.startsWith("https://") || url.startsWith("http://")) {
                            withLink(
                                LinkAnnotation.Url(
                                    url = url,
                                    styles = TextLinkStyles(
                                        style = SpanStyle(
                                            color = linkColor,
                                            textDecoration = TextDecoration.Underline,
                                        ),
                                    ),
                                ),
                            ) {
                                append(parseInlineMarkdown(label, linkColor, codeBg, linkColor))
                            }
                        } else {
                            append(label)
                        }
                        i = urlEnd + 1
                        continue
                    }
                }
                append('[')
                i += 1
            }
            text[i] == '*' -> {
                val end = text.indexOf('*', i + 1)
                if (end > i + 1 && !text.startsWith("*", i + 1)) {
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append(parseInlineMarkdown(text.substring(i + 1, end), strongColor, codeBg, linkColor))
                    }
                    i = end + 1
                } else {
                    append('*')
                    i += 1
                }
            }
            text[i] == '_' && (i == 0 || !isWordChar(text[i - 1])) -> {
                val end = text.indexOf('_', i + 1)
                val validBoundaryAfter = end > i + 1 && (end + 1 >= len || !isWordChar(text[end + 1]))
                if (validBoundaryAfter && !text.startsWith("_", i + 1)) {
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append(parseInlineMarkdown(text.substring(i + 1, end), strongColor, codeBg, linkColor))
                    }
                    i = end + 1
                } else {
                    append('_')
                    i += 1
                }
            }
            else -> {
                append(text[i])
                i += 1
            }
        }
    }
}

@Composable
internal fun MarkdownText(
    markdown: String,
    modifier: Modifier = Modifier,
    baseStyle: TextStyle = MaterialTheme.typography.bodySmall,
    color: Color = MaterialTheme.colorScheme.onSurfaceVariant,
) {
    val scheme = MaterialTheme.colorScheme
    val typography = MaterialTheme.typography
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }
    val codeBg = scheme.surfaceContainerHighest
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        blocks.forEachIndexed { index, block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    val headingStyle = when (block.level) {
                        1, 2 -> typography.titleMedium.copy(fontWeight = FontWeight.SemiBold)
                        else -> typography.titleSmall.copy(fontWeight = FontWeight.SemiBold)
                    }
                    val headingColor = if (block.level <= 2) scheme.onSurface else scheme.primary
                    Text(
                        text = remember(block.text, headingColor, codeBg) {
                            parseInlineMarkdown(block.text, headingColor, codeBg, scheme.primary)
                        },
                        style = headingStyle,
                        color = headingColor,
                        modifier = Modifier.padding(top = if (index == 0) 0.dp else 4.dp),
                    )
                }
                is MarkdownBlock.Paragraph -> {
                    Text(
                        text = remember(block.text, scheme.onSurface, codeBg) {
                            parseInlineMarkdown(block.text, scheme.onSurface, codeBg, scheme.primary)
                        },
                        style = baseStyle,
                        color = color,
                    )
                }
                is MarkdownBlock.Bullet -> {
                    Row(
                        modifier = Modifier.padding(start = (block.indent * 12).dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("•", style = baseStyle, color = scheme.primary)
                        Text(
                            text = remember(block.text, scheme.onSurface, codeBg) {
                                parseInlineMarkdown(block.text, scheme.onSurface, codeBg, scheme.primary)
                            },
                            style = baseStyle,
                            color = color,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Numbered -> {
                    Row(
                        modifier = Modifier.padding(start = (block.indent * 12).dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text("${block.number}.", style = baseStyle, color = scheme.primary)
                        Text(
                            text = remember(block.text, scheme.onSurface, codeBg) {
                                parseInlineMarkdown(block.text, scheme.onSurface, codeBg, scheme.primary)
                            },
                            style = baseStyle,
                            color = color,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Quote -> {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 2.dp)
                            .height(IntrinsicSize.Min),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            Modifier
                                .width(3.dp)
                                .fillMaxHeight()
                                .clip(RoundedCornerShape(2.dp))
                                .background(scheme.primary.copy(alpha = 0.6f)),
                        )
                        Text(
                            text = remember(block.text, scheme.onSurface, codeBg) {
                                parseInlineMarkdown(block.text, scheme.onSurface, codeBg, scheme.primary)
                            },
                            style = baseStyle,
                            color = color,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Code -> {
                    Surface(
                        color = codeBg,
                        shape = RoundedCornerShape(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = block.code,
                            style = typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                            color = scheme.onSurface,
                            modifier = Modifier.padding(10.dp),
                        )
                    }
                }
                MarkdownBlock.Divider -> {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = 2.dp),
                        color = scheme.outlineVariant,
                    )
                }
            }
        }
    }
}
