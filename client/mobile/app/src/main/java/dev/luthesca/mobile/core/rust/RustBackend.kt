package dev.luthesca.mobile.core.rust

import android.content.Context
import android.util.Log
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
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.ResponseBody.Companion.toResponseBody
import retrofit2.HttpException
import retrofit2.Response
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

/**
 * Structured JNI result envelope produced by `nativeFetchJson` and
 * `nativeFetchAndParseChapter`: `{body, etag, http_status, is_stale, error, error_kind,
 * retry_after_secs}`.
 */
@Serializable
internal data class RustJniEnvelope(
    val body: String? = null,
    val etag: String? = null,
    @SerialName("http_status") val httpStatus: Int = 0,
    @SerialName("is_stale") val isStale: Boolean = false,
    val error: String? = null,
    @SerialName("error_kind") val errorKind: String? = null,
    @SerialName("retry_after_secs") val retryAfterSecs: Long? = null,
) {
    /** True when [body] carries usable payload (fresh success or stale fallback). */
    val hasUsableBody: Boolean
        get() = body != null && (httpStatus in 200..299 || isStale)
}

data class ParsedNovelChapter(
    val title: String,
    val blocks: List<NovelBlock>,
    val wordCount: Int,
)

/**
 * High-level Kotlin facade over the Rust native backend (`libluthesca_core.so`).
 *
 * Provides:
 * - Persistent SQLite WAL cache (HTTP JSON + parsed novel chapters) with ETag/304 & TTL,
 *   account-scoped by `(server_origin, account_fingerprint)` and cleared on auth change
 * - Native `scraper`/`html5ever` HTML-to-Compose block parsing off the JVM heap
 * - In-memory L1 cache for instant 0ms back-navigation and chapter switching
 * - Structured status propagation (`http_status`, `is_stale`, `body`); permanent auth /
 *   permission / not-found responses never silently fall back to Retrofit
 */
@Singleton
class RustBackend @Inject constructor(
    @ApplicationContext private val context: Context,
    private val store: ServerCredentialsStore,
    private val json: Json,
) {
    @Volatile
    private var initialized = false

    @Volatile
    private var lastSyncedAuth: Pair<String, String>? = null

    /** Credentials most recently pushed to the native HTTP client (may include a probe). */
    @Volatile
    private var nativeAuth: Pair<String, String>? = null

    // Fast bounded L1 in-memory caches so UI reads never cross JNI/disk on warm paths
    // without growing JVM heap unboundedly.
    private data class MemEntry(val payload: String, val expiresAtMs: Long)
    private val memJsonCache = object : LruCache<String, MemEntry>(8 * 1024 * 1024) {
        override fun sizeOf(key: String, value: MemEntry): Int =
            (value.payload.length * 2).coerceAtLeast(1)
    }
    private val memChapterCache = LruCache<String, ParsedNovelChapter>(12)

    val isNativeActive: Boolean get() = RustBackendBridge.isLoaded

    /**
     * Initializes the native backend. The `initialized` flag is only set after
     * `nativeInit` reports `"ok"`; a failed init is retried on the next call and never
     * silently marks the native path ready.
     */
    fun ensureInitialized(): Boolean {
        if (!RustBackendBridge.isLoaded) return false
        val url = store.cachedUrl.orEmpty().trim().trimEnd('/')
        val key = store.cachedToken.orEmpty().trim()
        // Do not initialize/probe the native client before a server is configured; a blank
        // URL would otherwise seed an empty cache scope and force a spurious cache clear.
        if (url.isBlank()) return false
        val current = url to key
        if (!initialized) {
            synchronized(this) {
                if (!initialized) {
                    val dbFile = File(context.noBackupFilesDir, "luthesca_cache.db")
                    val result = RustBackendBridge.nativeInit(dbFile.absolutePath, url, key)
                    if (result == "ok") {
                        initialized = true
                        lastSyncedAuth = current
                        nativeAuth = current
                    } else {
                        Log.w(TAG, "Native cache init failed: ${result.take(200)}")
                        return false
                    }
                }
            }
            return initialized
        }
        // Cheap change detection so a routine API call does not rewrite native auth, and a
        // transient ConnectScreen probe never clears the signed-in account's cache.
        if (nativeAuth != current) {
            RustBackendBridge.nativeUpdateAuth(url, key)
            nativeAuth = current
        }
        return true
    }

    /**
     * Synchronizes the native client's credentials with [store]. When the server origin or
     * API key/account changed, both the in-memory chapter cache and the native SQLite
     * caches are cleared so no content from the previous account can be served.
     */
    fun syncAuth(baseUrl: String, apiKey: String) {
        val current = baseUrl.trim().trimEnd('/') to apiKey.trim()
        val previous = lastSyncedAuth
        val changed = previous != null && previous != current
        if (changed) {
            memJsonCache.evictAll()
            memChapterCache.evictAll()
        }
        lastSyncedAuth = current
        if (RustBackendBridge.isLoaded && initialized) {
            if (nativeAuth != current) {
                RustBackendBridge.nativeUpdateAuth(current.first, current.second)
                nativeAuth = current
            }
            if (changed) {
                // Confirmed server/account change: clear both SQLite caches as well as the
                // in-memory chapter cache so no content from the previous account survives.
                RustBackendBridge.nativeClearCache("all")
            }
        }
    }

    @PublishedApi
    internal val serializerJson: Json get() = json

    /**
     * Non-inline core of [cachedJson]; `@PublishedApi` so the public inline wrapper can call
     * it while all envelope/exception handling stays private to this class.
     */
    @PublishedApi
    internal suspend fun <T> cachedJsonWith(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean,
        decode: (String) -> T?,
        fallbackFetch: suspend () -> T,
    ): T {
        val envelope = fetchEnvelope(path, category, ttlSecs, forceRefresh)
        if (envelope != null) {
            val raw = envelope.body
            if (raw != null && envelope.hasUsableBody) {
                decode(raw)?.let { return it }
            }
            if (!envelope.isStale && envelope.httpStatus in PERMANENT_FALLBACK_BLOCK_STATUSES) {
                throw rustHttpException(envelope)
            }
        }
        return fallbackFetch()
    }

    /**
     * Fetches a JSON payload through L1 memory -> Rust L2 SQLite (with TTL + ETag/304) ->
     * Rust reqwest, falling back to [fallbackFetch] only when the native path is
     * unavailable or failed non-permanently (e.g., JVM unit tests, network error, 5xx).
     *
     * `401`/`403`/`404` and exhausted `429` responses are thrown as [HttpException]
     * directly so callers see the server error once and never issue a duplicate fallback.
     */
    suspend inline fun <reified T> cachedJson(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean = false,
        crossinline fallbackFetch: suspend () -> T,
    ): T = cachedJsonWith(
        path = path,
        category = category,
        ttlSecs = ttlSecs,
        forceRefresh = forceRefresh,
        decode = { raw -> runCatching { serializerJson.decodeFromString<T>(raw) }.getOrNull() },
        fallbackFetch = { fallbackFetch() },
    )

    private suspend fun fetchEnvelope(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean,
    ): RustJniEnvelope? {
        val now = System.currentTimeMillis()
        val memKey = "${memScopeKey()}|$path"
        if (!forceRefresh) {
            memJsonCache.get(memKey)?.let { entry ->
                if (entry.expiresAtMs > now) {
                    return RustJniEnvelope(body = entry.payload, httpStatus = 200, isStale = false)
                }
            }
        }
        if (RustBackendBridge.isLoaded) {
            val raw = withContext(Dispatchers.IO) {
                if (!ensureInitialized()) return@withContext null
                RustBackendBridge.nativeFetchJson(path, category, ttlSecs, forceRefresh)
            }
            if (raw != null) {
                val envelope = runCatching { json.decodeFromString<RustJniEnvelope>(raw) }.getOrNull()
                if (envelope != null) {
                    if (envelope.hasUsableBody && !envelope.isStale) {
                        envelope.body?.let {
                            memJsonCache.put(memKey, MemEntry(it, now + ttlSecs * 1000L))
                        }
                    }
                    return envelope
                }
            }
        }
        return null
    }

    /**
     * Fetches and parses a local or AO3 novel chapter entirely in Rust (with L1 + L2 SQLite
     * caching), falling back cleanly to [fallbackFetchHtml] when the native `.so` is
     * unavailable or the failure is non-permanent.
     *
     * `source` is `"local"` / `"ao3"` for translated content, or `"local_orig"` /
     * `"ao3_orig"` for original-language content. Permanent `401`/`403`/`404` and exhausted
     * `429` responses throw [HttpException] instead of falling back.
     */
    suspend fun fetchAndParseChapter(
        source: String,
        workId: String,
        chapterIdx: Int,
        forceRefresh: Boolean = false,
        fallbackFetchHtml: suspend () -> Triple<String, String, List<BlockAnchorDto>>,
    ): ParsedNovelChapter {
        val memKey = "${memScopeKey()}|$source:$workId:$chapterIdx"
        if (!forceRefresh) {
            memChapterCache.get(memKey)?.let { return it }
        }

        if (RustBackendBridge.isLoaded) {
            val raw = withContext(Dispatchers.IO) {
                if (!ensureInitialized()) return@withContext null
                RustBackendBridge.nativeFetchAndParseChapter(source, workId, chapterIdx, forceRefresh)
            }
            val envelope = raw?.let {
                runCatching { json.decodeFromString<RustJniEnvelope>(it) }.getOrNull()
            }
            if (envelope != null) {
                val body = envelope.body
                if (body != null && envelope.hasUsableBody) {
                    val parsedDto = runCatching {
                        json.decodeFromString<RustParsedChapterDto>(body)
                    }.getOrNull()
                    if (parsedDto != null && parsedDto.rustError == null) {
                        val result = parsedDto.toDomainChapter()
                        if (!envelope.isStale) {
                            memChapterCache.put(memKey, result)
                        }
                        return result
                    }
                }
                if (!envelope.isStale && envelope.httpStatus in PERMANENT_FALLBACK_BLOCK_STATUSES) {
                    throw rustHttpException(envelope)
                }
            }
        }

        // Fallback path (JVM tests or if native fetch errored non-permanently): fetch via
        // Retrofit & parse on the Default dispatcher.
        val (title, html, anchors) = fallbackFetchHtml()
        val parsed = withContext(Dispatchers.Default) {
            if (RustBackendBridge.isLoaded && ensureInitialized()) {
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
                runCatching { json.decodeFromString<RustParsedChapterDto>(raw).toDomainChapter() }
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

    /** Serializes a parsed chapter into the structured JSON stored for offline downloads. */
    fun encodeParsedChapter(chapter: ParsedNovelChapter): String =
        json.encodeToString(RustParsedChapterDto.serializer(), chapter.toRustDto())

    /** Decodes a structured offline-download chapter JSON blob, or `null` if malformed. */
    fun decodeParsedChapter(raw: String): ParsedNovelChapter? = runCatching {
        json.decodeFromString<RustParsedChapterDto>(raw)
    }.getOrNull()?.takeIf { it.rustError == null }?.toDomainChapter()

    suspend fun invalidatePrefix(prefix: String) {
        val keys = memJsonCache.snapshot().keys.filter { it.contains(prefix) }
        keys.forEach { memJsonCache.remove(it) }
        if (RustBackendBridge.isLoaded) {
            withContext(Dispatchers.IO) {
                if (!ensureInitialized()) return@withContext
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
            if (!ensureInitialized()) return@withContext RustCacheStatsDto()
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
            if (!ensureInitialized()) return@withContext 0L
            RustBackendBridge.nativeClearCache(category)
        }
    }

    suspend fun pruneCache(): Long {
        if (!RustBackendBridge.isLoaded) return 0L
        return withContext(Dispatchers.IO) {
            if (!ensureInitialized()) return@withContext 0L
            RustBackendBridge.nativePruneCache()
        }
    }

    private fun memScopeKey(): String {
        val tokenHash = store.cachedToken?.hashCode()?.let { Integer.toHexString(it) } ?: "anon"
        return "${store.cachedUrl.orEmpty()}|$tokenHash"
    }

    private fun rustHttpException(envelope: RustJniEnvelope): HttpException {
        val body = (envelope.body ?: "").toResponseBody(JSON_MEDIA_TYPE)
        return HttpException(Response.error<Any>(envelope.httpStatus, body))
    }

    companion object {
        private const val TAG = "RustBackend"
        private val JSON_MEDIA_TYPE = "application/json".toMediaType()

        /**
         * Permanent HTTP statuses that must surface directly instead of triggering a
         * duplicate Retrofit fallback request: revoked/invalid credentials, missing
         * permissions, missing works, and an already-retried rate limit.
         */
        private val PERMANENT_FALLBACK_BLOCK_STATUSES = setOf(401, 403, 404, 429)
    }
}

// ── Domain <-> structured DTO mapping (shared by native parse + offline downloads) ─────────────

private val WHITESPACE_REGEX = Regex("\\s+")

internal fun RustParsedChapterDto.toDomainChapter(): ParsedNovelChapter {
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

internal fun ParsedNovelChapter.toRustDto(): RustParsedChapterDto = RustParsedChapterDto(
    title = title,
    blocks = blocks.map { block -> block.toRustBlockDto() },
    wordCount = wordCount,
)

private fun NovelBlock.toRustBlockDto(): RustParsedBlockDto = when (this) {
    is NovelBlock.Heading -> RustParsedBlockDto(
        kind = "heading",
        blockIdx = blockIdx,
        level = level,
        text = text.text,
        spans = text.toRustSpanDtos(),
    )
    is NovelBlock.Paragraph -> RustParsedBlockDto(
        kind = "paragraph",
        blockIdx = blockIdx,
        text = text.text,
        spans = text.toRustSpanDtos(),
    )
    is NovelBlock.BlockQuote -> RustParsedBlockDto(
        kind = "blockquote",
        blockIdx = blockIdx,
        text = text.text,
        spans = text.toRustSpanDtos(),
    )
    is NovelBlock.ListItem -> RustParsedBlockDto(
        kind = "list_item",
        blockIdx = blockIdx,
        bullet = bullet,
        text = text.text,
        spans = text.toRustSpanDtos(),
    )
    is NovelBlock.ImageBlock -> RustParsedBlockDto(
        kind = "image",
        blockIdx = blockIdx,
        imageUrl = imageUrl,
        alt = alt,
    )
    is NovelBlock.HorizontalRule -> RustParsedBlockDto(
        kind = "hr",
        blockIdx = blockIdx,
    )
}

private fun AnnotatedString.toRustSpanDtos(): List<RustTextSpanDto> = spanStyles.mapNotNull { range ->
    val style: SpanStyle = range.item
    val bold = (style.fontWeight?.weight ?: 0) >= FontWeight.Bold.weight
    val italic = style.fontStyle == FontStyle.Italic
    val decoration = style.textDecoration
    val bothDecorations = TextDecoration.combine(
        listOf(TextDecoration.Underline, TextDecoration.LineThrough),
    )
    val underline = decoration == TextDecoration.Underline || decoration == bothDecorations
    val strike = decoration == TextDecoration.LineThrough || decoration == bothDecorations
    val mono = style.fontFamily == FontFamily.Monospace
    val sup = style.baselineShift == BaselineShift.Superscript
    val sub = style.baselineShift == BaselineShift.Subscript
    if (!bold && !italic && !underline && !strike && !mono && !sup && !sub) return@mapNotNull null
    RustTextSpanDto(
        start = range.start,
        end = range.end,
        bold = bold,
        italic = italic,
        underline = underline,
        strike = strike,
        mono = mono,
        sup = sup,
        sub = sub,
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
