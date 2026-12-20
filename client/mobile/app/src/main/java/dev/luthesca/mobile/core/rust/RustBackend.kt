package dev.luthesca.mobile.core.rust

import android.content.Context
import android.util.LruCache
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.em
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.dto.BlockAnchorDto
import dev.luthesca.mobile.feature.reader.novel.parser.ChapterHtmlParser
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import javax.inject.Inject
import javax.inject.Singleton

@Serializable
data class RustCacheStatsDto(
    @SerialName("http_entries") val httpEntries: Long = 0,
    @SerialName("chapter_entries") val chapterEntries: Long = 0,
    @SerialName("total_bytes") val totalBytes: Long = 0,
    @SerialName("http_bytes") val httpBytes: Long = 0,
    @SerialName("chapter_bytes") val chapterBytes: Long = 0,
)

@Serializable
data class RustTextSpanDto(
    val start: Int = 0,
    val end: Int = 0,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val underline: Boolean = false,
    val strike: Boolean = false,
    val mono: Boolean = false,
    val sup: Boolean = false,
    val sub: Boolean = false,
)

@Serializable
data class RustParsedBlockDto(
    val kind: String = "paragraph",
    @SerialName("block_idx") val blockIdx: Int = 0,
    val level: Int = 0,
    val bullet: String = "",
    val text: String = "",
    val spans: List<RustTextSpanDto> = emptyList(),
    @SerialName("image_url") val imageUrl: String = "",
    val alt: String = "",
)

@Serializable
data class RustParsedChapterDto(
    val title: String = "",
    val blocks: List<RustParsedBlockDto> = emptyList(),
    @SerialName("word_count") val wordCount: Int = 0,
    @SerialName("__rust_error") val rustError: String? = null,
)

data class ParsedNovelChapter(
    val title: String,
    val blocks: List<NovelBlock>,
    val wordCount: Int,
)

/**
 * High-level Kotlin facade over the Rust native backend (`libluthesca_core.so`).
 *
 * Provides:
 * - Persistent SQLite WAL cache (HTTP JSON + parsed novel chapters) with ETag/304 & TTL
 * - Native `scraper`/`html5ever` HTML-to-Compose block parsing off the JVM heap
 * - In-memory L1 cache for instant 0ms back-navigation and chapter switching
 */
@Singleton
class RustBackend @Inject constructor(
    @ApplicationContext private val context: Context,
    private val store: ServerCredentialsStore,
    private val json: Json,
) {
    @Volatile
    private var initialized = false

    // Fast bounded L1 in-memory caches so UI reads never cross JNI/disk on warm paths
    // without growing JVM heap unboundedly.
    private data class MemEntry(val payload: String, val expiresAtMs: Long)
    private val memJsonCache = object : LruCache<String, MemEntry>(8 * 1024 * 1024) {
        override fun sizeOf(key: String, value: MemEntry): Int =
            (value.payload.length * 2).coerceAtLeast(1)
    }
    private val memChapterCache = LruCache<String, ParsedNovelChapter>(12)

    val isNativeActive: Boolean get() = RustBackendBridge.isLoaded

    fun ensureInitialized() {
        val url = store.cachedUrl.orEmpty()
        val key = store.cachedToken.orEmpty()
        if (!RustBackendBridge.isLoaded) return
        if (!initialized) {
            synchronized(this) {
                if (!initialized) {
                    val dbFile = File(context.noBackupFilesDir, "luthesca_cache.db")
                    RustBackendBridge.nativeInit(dbFile.absolutePath, url, key)
                    initialized = true
                }
            }
        } else {
            RustBackendBridge.nativeUpdateAuth(url, key)
        }
    }

    fun syncAuth(baseUrl: String, apiKey: String) {
        memJsonCache.evictAll()
        if (RustBackendBridge.isLoaded && initialized) {
            RustBackendBridge.nativeUpdateAuth(baseUrl, apiKey)
        }
    }

    @PublishedApi
    internal val serializerJson: Json get() = json

    @PublishedApi
    internal suspend fun fetchRawCachedJson(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean,
    ): String? {
        val now = System.currentTimeMillis()
        val memKey = "${store.cachedUrl.orEmpty()}|$path"
        if (!forceRefresh) {
            memJsonCache.get(memKey)?.let { entry ->
                if (entry.expiresAtMs > now) {
                    return entry.payload
                }
            }
        }
        if (RustBackendBridge.isLoaded) {
            val raw = withContext(Dispatchers.IO) {
                ensureInitialized()
                RustBackendBridge.nativeFetchJson(path, category, ttlSecs, forceRefresh)
            }
            if (!raw.contains("\"__rust_error\"")) {
                memJsonCache.put(memKey, MemEntry(raw, now + ttlSecs * 1000L))
                return raw
            }
        }
        return null
    }

    /**
     * Fetches a JSON payload through L1 memory -> Rust L2 SQLite (with TTL + ETag/304) -> Rust reqwest,
     * falling back to [fallbackFetch] if the native library is not loaded (e.g., JVM unit tests).
     */
    suspend inline fun <reified T> cachedJson(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean = false,
        crossinline fallbackFetch: suspend () -> T,
    ): T {
        val raw = fetchRawCachedJson(path, category, ttlSecs, forceRefresh)
        if (raw != null) {
            runCatching { serializerJson.decodeFromString<T>(raw) }.getOrNull()?.let { return it }
        }
        return fallbackFetch()
    }

    /**
     * Fetches and parses a local or AO3 novel chapter entirely in Rust (with L1 + L2 SQLite caching),
     * falling back cleanly to [fallbackFetchHtml] when running without the native `.so`.
     */
    suspend fun fetchAndParseChapter(
        source: String,
        workId: String,
        chapterIdx: Int,
        forceRefresh: Boolean = false,
        fallbackFetchHtml: suspend () -> Triple<String, String, List<BlockAnchorDto>>,
    ): ParsedNovelChapter {
        val memKey = "$source:$workId:$chapterIdx"
        if (!forceRefresh) {
            memChapterCache.get(memKey)?.let { return it }
        }

        if (RustBackendBridge.isLoaded) {
            val raw = withContext(Dispatchers.IO) {
                ensureInitialized()
                RustBackendBridge.nativeFetchAndParseChapter(source, workId, chapterIdx, forceRefresh)
            }
            val parsedDto = runCatching { json.decodeFromString<RustParsedChapterDto>(raw) }.getOrNull()
            if (parsedDto != null && parsedDto.rustError == null) {
                val result = parsedDto.toDomain()
                memChapterCache.put(memKey, result)
                return result
            }
        }

        // Fallback path (JVM tests or if native fetch errored): fetch via Retrofit & parse on Default dispatcher
        val (title, html, anchors) = fallbackFetchHtml()
        val parsed = withContext(Dispatchers.Default) {
            if (RustBackendBridge.isLoaded) {
                ensureInitialized()
                val anchorsJson = json.encodeToString(ListSerializer(BlockAnchorDto.serializer()), anchors)
                val raw = RustBackendBridge.nativeParseNovelHtml(
                    source = source,
                    workId = workId,
                    chapterIdx = chapterIdx,
                    title = title,
                    html = html,
                    blocksJson = anchorsJson,
                    baseUrl = store.cachedUrl.orEmpty(),
                    etag = "",
                )
                runCatching { json.decodeFromString<RustParsedChapterDto>(raw).toDomain() }
                    .getOrNull()
            } else {
                null
            } ?: run {
                val blocks = ChapterHtmlParser.parse(html, anchors, store.cachedUrl.orEmpty())
                ParsedNovelChapter(
                    title = title.ifBlank { "Chapter $chapterIdx" },
                    blocks = blocks,
                    wordCount = blocks.sumOf { blockWordCount(it) },
                )
            }
        }
        memChapterCache.put(memKey, parsed)
        return parsed
    }

    suspend fun invalidatePrefix(prefix: String) {
        val keys = memJsonCache.snapshot().keys.filter { it.contains(prefix) }
        keys.forEach { memJsonCache.remove(it) }
        if (RustBackendBridge.isLoaded) {
            withContext(Dispatchers.IO) {
                ensureInitialized()
                RustBackendBridge.nativeInvalidatePrefix(prefix)
            }
        }
    }

    suspend fun cacheStats(): RustCacheStatsDto {
        if (!RustBackendBridge.isLoaded) {
            val snap = memJsonCache.snapshot()
            return RustCacheStatsDto(
                httpEntries = snap.size.toLong(),
                chapterEntries = memChapterCache.size().toLong(),
                totalBytes = snap.values.sumOf { it.payload.length.toLong() },
            )
        }
        return withContext(Dispatchers.IO) {
            ensureInitialized()
            runCatching {
                json.decodeFromString<RustCacheStatsDto>(RustBackendBridge.nativeCacheStats())
            }.getOrDefault(RustCacheStatsDto())
        }
    }

    suspend fun clearCache(category: String = "all"): Long {
        if (category == "all" || category == "chapters") {
            memChapterCache.evictAll()
        }
        if (category == "all") {
            memJsonCache.evictAll()
        }
        if (!RustBackendBridge.isLoaded) return 0L
        return withContext(Dispatchers.IO) {
            ensureInitialized()
            RustBackendBridge.nativeClearCache(category)
        }
    }

    suspend fun pruneCache(): Long {
        if (!RustBackendBridge.isLoaded) return 0L
        return withContext(Dispatchers.IO) {
            ensureInitialized()
            RustBackendBridge.nativePruneCache()
        }
    }

    private fun RustParsedChapterDto.toDomain(): ParsedNovelChapter {
        val domainBlocks = blocks.map { b ->
            when (b.kind) {
                "heading" -> NovelBlock.Heading(b.blockIdx, b.level.coerceIn(1, 6), buildStyledText(b.text, b.spans))
                "blockquote" -> NovelBlock.BlockQuote(b.blockIdx, buildStyledText(b.text, b.spans))
                "list_item" -> NovelBlock.ListItem(b.blockIdx, b.bullet.ifEmpty { "•" }, buildStyledText(b.text, b.spans))
                "image" -> NovelBlock.ImageBlock(b.blockIdx, b.imageUrl, b.alt)
                "hr" -> NovelBlock.HorizontalRule(b.blockIdx)
                else -> NovelBlock.Paragraph(b.blockIdx, buildStyledText(b.text, b.spans))
            }
        }
        return ParsedNovelChapter(
            title = title,
            blocks = domainBlocks,
            wordCount = wordCount,
        )
    }

    private fun buildStyledText(text: String, spans: List<RustTextSpanDto>): AnnotatedString {
        if (spans.isEmpty()) return AnnotatedString(text)
        return buildAnnotatedString {
            append(text)
            val maxLen = text.length
            for (sp in spans) {
                val start = sp.start.coerceIn(0, maxLen)
                val end = sp.end.coerceIn(start, maxLen)
                if (end <= start) continue
                val decoration = when {
                    sp.underline && sp.strike -> TextDecoration.combine(
                        listOf(TextDecoration.Underline, TextDecoration.LineThrough),
                    )
                    sp.underline -> TextDecoration.Underline
                    sp.strike -> TextDecoration.LineThrough
                    else -> null
                }
                addStyle(
                    SpanStyle(
                        fontWeight = if (sp.bold) FontWeight.Bold else null,
                        fontStyle = if (sp.italic) FontStyle.Italic else null,
                        textDecoration = decoration,
                        fontFamily = if (sp.mono) FontFamily.Monospace else null,
                        fontSize = if (sp.sup || sp.sub) 0.75.em else androidx.compose.ui.unit.TextUnit.Unspecified,
                        baselineShift = when {
                            sp.sup -> BaselineShift.Superscript
                            sp.sub -> BaselineShift.Subscript
                            else -> null
                        },
                    ),
                    start = start,
                    end = end,
                )
            }
        }
    }

    private fun blockWordCount(block: NovelBlock): Int = when (block) {
        is NovelBlock.Heading -> block.text.text.split(WHITESPACE_REGEX).count { it.isNotBlank() }
        is NovelBlock.Paragraph -> block.text.text.split(WHITESPACE_REGEX).count { it.isNotBlank() }
        is NovelBlock.BlockQuote -> block.text.text.split(WHITESPACE_REGEX).count { it.isNotBlank() }
        is NovelBlock.ListItem -> block.text.text.split(WHITESPACE_REGEX).count { it.isNotBlank() }
        else -> 0
    }

    companion object {
        private val WHITESPACE_REGEX = Regex("\\s+")
    }
}
