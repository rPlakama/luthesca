package dev.luthesca.mobile.core.network.dto

import androidx.compose.ui.graphics.Color
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull

@Serializable
data class LuthescaErrorEnvelope(
    val error: LuthescaErrorBody? = null,
)

@Serializable
data class LuthescaErrorBody(
    val code: String = "unknown_error",
    val message: String = "Request failed",
)

@Serializable
data class ClientFeaturesDto(
    @SerialName("ao3_enabled") val ao3Enabled: Boolean = false,
    @SerialName("ao3_writes_enabled") val ao3WritesEnabled: Boolean = false,
    @SerialName("ao3_translation_enabled") val ao3TranslationEnabled: Boolean = false,
)

@Serializable
data class ClientMeResponse(
    val account: AccountDto,
    val auth: ClientAuthDto? = null,
    val libraries: List<LibraryDto> = emptyList(),
    @SerialName("rate_limit") val rateLimit: RateLimitDto? = null,
    val features: ClientFeaturesDto? = null,
    val version: String? = null,
) {
    val effectiveScopes: Set<String>
        get() = buildSet {
            auth?.scopes?.let { addAll(it) }
            auth?.key?.scopes?.let { addAll(it) }
        }

    val hasAo3Access: Boolean
        get() = features?.ao3Enabled == true ||
            effectiveScopes.any { it.equals("ao3:read", ignoreCase = true) || it.equals("ao3:write", ignoreCase = true) }
}

@Serializable
data class AccountDto(
    val id: String,
    val username: String,
    @SerialName("display_name") val displayName: String? = null,
    val role: String = "user",
    val prefs: JsonObject? = null,
) {
    val label: String get() = displayName?.takeIf { it.isNotBlank() } ?: username
}

@Serializable
data class ClientAuthDto(
    val type: String = "api_key",
    val key: ApiKeyMetaDto? = null,
    val scopes: List<String> = emptyList(),
)

@Serializable
data class ApiKeyMetaDto(
    val id: String,
    val name: String,
    val prefix: String,
    val scopes: List<String> = emptyList(),
)

@Serializable
data class RateLimitDto(
    @SerialName("requests_per_minute") val requestsPerMinute: Int = 120,
)

@Serializable
data class LibrariesResponse(
    val libraries: List<LibraryDto> = emptyList(),
)

@Serializable
data class LibraryDto(
    val id: String,
    val name: String,
    @SerialName("media_type") val mediaType: String = "book",
    val enabled: Boolean = true,
    @SerialName("work_count") val workCount: Int? = null,
    @SerialName("last_scan_at") val lastScanAt: Long? = null,
)

@Serializable
data class CursorPageResponse<T>(
    val items: List<T> = emptyList(),
    @SerialName("next_cursor") val nextCursor: String? = null,
)

@Serializable
data class ProgressDto(
    @SerialName("work_id") val workId: String? = null,
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("page_idx") val pageIdx: Int = 0,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val pct: Double = 0.0,
    @SerialName("total_pct") val totalPct: Double? = null,
    @SerialName("finished_at") val finishedAt: Long? = null,
    val completed: Boolean = false,
    @SerialName("updated_at") val updatedAt: Long? = null,
) {
    val displayFraction: Float
        get() = ((totalPct ?: pct).coerceIn(0.0, 1.0)).toFloat()
}

@Serializable
data class ProgressUpdateRequest(
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("page_idx") val pageIdx: Int = 0,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val pct: Double = 0.0,
    val completed: Boolean = false,
    @SerialName("updated_at") val updatedAt: Long? = null,
)

@Serializable
data class ProgressListResponse(
    val items: List<ProgressDto> = emptyList(),
    val progress: List<ProgressDto> = emptyList(),
) {
    val effectiveItems: List<ProgressDto> get() = if (items.isNotEmpty()) items else progress
}

@Serializable
data class SingleProgressResponse(
    val progress: ProgressDto? = null,
)

@Serializable
data class PaletteDto(
    val seed: JsonElement? = null,
    val colorfulness: Double? = null,
)

@Serializable
data class ChapterSummaryDto(
    val idx: Int = 1,
    val title: String? = null,
    val href: String? = null,
    @SerialName("page_count") val pageCount: Int = 0,
    @SerialName("word_count") val wordCount: Int = 0,
) {
    val displayTitle: String get() = title?.takeIf { it.isNotBlank() } ?: "Chapter $idx"
}

@Serializable
data class WorkSummaryDto(
    val id: String = "",
    @SerialName("work_id") val workId: String? = null,
    @SerialName("source_kind") val sourceKind: String? = null,
    @SerialName("ao3_work_id") val ao3WorkId: String? = null,
    @SerialName("library_id") val libraryId: String? = null,
    @SerialName("series_id") val seriesId: String? = null,
    @SerialName("series_title") val seriesTitle: String? = null,
    @SerialName("series_order") val seriesOrder: Double? = null,
    @SerialName("media_type") val mediaType: String = "book",
    val format: String = "",
    @SerialName("render_pipeline") val renderPipeline: String = "text",
    val title: String = "Untitled",
    val author: String? = null,
    val summary: String? = null,
    val language: String? = null,
    @SerialName("cover_url") val coverUrl: String? = null,
    @SerialName("cover_seed") val coverSeed: JsonElement? = null,
    val palette: PaletteDto? = null,
    @SerialName("page_count") val pageCount: Int = 0,
    @SerialName("chapter_count") val chapterCount: Int = 0,
    val tags: List<String> = emptyList(),
    @SerialName("added_at") val addedAt: Long? = null,
    @SerialName("updated_at") val updatedAt: Long? = null,
    val progress: ProgressDto? = null,
    val chapters: List<ChapterSummaryDto> = emptyList(),
    val translation: WorkTranslationDto? = null,
) {
    val effectiveId: String
        get() = id.ifBlank { workId.orEmpty() }

    val isAo3Item: Boolean
        get() = sourceKind.equals("ao3instance", ignoreCase = true) ||
            !ao3WorkId.isNullOrBlank() ||
            effectiveId.startsWith("ao3:")

    val resolvedAo3WorkId: String?
        get() = ao3WorkId?.takeIf { it.isNotBlank() }
            ?: effectiveId.takeIf { it.startsWith("ao3:") }?.removePrefix("ao3:")

    val collectionItemKey: String
        get() = if (isAo3Item) {
            "ao3:${resolvedAo3WorkId ?: effectiveId.removePrefix("ao3:")}"
        } else {
            effectiveId
        }

    val isFixedPage: Boolean
        get() = renderPipeline.equals("pages", ignoreCase = true) ||
            renderPipeline.equals("fixed", ignoreCase = true) ||
            (mediaType.equals("manga", ignoreCase = true) && !renderPipeline.equals("text", ignoreCase = true))

    val isTranslatable: Boolean
        get() = !isFixedPage || format.equals("pdf", ignoreCase = true)

    /** PDF works can be read as fixed page images or as reflowed text (see [PdfViewSupport]). */
    val isPdf: Boolean
        get() = format.equals("pdf", ignoreCase = true)

    fun resolveCoverUrl(baseUrl: String, full: Boolean = false): String {
        val size = if (full) "full" else "thumb"
        return resolveAbsoluteCoverUrl(
            baseUrl = baseUrl,
            rawCoverUrl = if (full) null else coverUrl,
            fallbackPath = "/api/v1/works/$effectiveId/cover?size=$size",
        )
    }

    fun seedColor(): Color? = parseSeedColor(coverSeed) ?: parseSeedColor(palette?.seed)
}
@Serializable
data class SeriesSummaryDto(
    val id: String,
    @SerialName("library_id") val libraryId: String? = null,
    val title: String = "Untitled series",
    val author: String? = null,
    val summary: String? = null,
    val status: String? = null,
    @SerialName("release_year") val releaseYear: Int? = null,
    val tags: List<String> = emptyList(),
    val palette: PaletteDto? = null,
    @SerialName("work_count") val workCount: Int = 0,
    @SerialName("cover_work_id") val coverWorkId: String? = null,
    @SerialName("cover_url") val coverUrl: String? = null,
    @SerialName("media_types") val mediaTypes: List<String> = emptyList(),
    @SerialName("updated_at") val updatedAt: Long? = null,
) {
    fun resolveCoverUrl(baseUrl: String, full: Boolean = false): String {
        val size = if (full) "full" else "thumb"
        val fallback = if (!coverWorkId.isNullOrBlank()) {
            "/api/v1/works/$coverWorkId/cover?size=$size"
        } else {
            "/api/v1/series/$id/cover?size=$size"
        }
        return resolveAbsoluteCoverUrl(
            baseUrl = baseUrl,
            rawCoverUrl = if (full) coverUrl?.replace("size=thumb", "size=full") else coverUrl,
            fallbackPath = fallback,
        )
    }

    fun seedColor(): Color? = parseSeedColor(palette?.seed)
}

@Serializable
data class SeriesDetailResponse(
    val series: SeriesSummaryDto,
    val items: List<WorkSummaryDto> = emptyList(),
    val works: List<WorkSummaryDto> = emptyList(),
    @SerialName("next_cursor") val nextCursor: String? = null,
    @SerialName("continue_work") val continueWork: WorkSummaryDto? = null,
) {
    val effectiveItems: List<WorkSummaryDto> get() = if (works.isNotEmpty()) works else items
}

@Serializable
data class SearchHitDto(
    val kind: String = "work",
    @SerialName("work_id") val workId: String = "",
    @SerialName("series_id") val seriesId: String? = null,
    @SerialName("ao3_work_id") val ao3WorkId: String? = null,
    @SerialName("library_id") val libraryId: String? = null,
    @SerialName("media_type") val mediaType: String = "book",
    val title: String = "Untitled",
    val author: String? = null,
    @SerialName("series_title") val seriesTitle: String? = null,
    @SerialName("cover_url") val coverUrl: String? = null,
    @SerialName("work_count") val workCount: Int? = null,
    val fandoms: List<String> = emptyList(),
    val rating: String? = null,
    @SerialName("word_count") val wordCount: Int? = null,
    val score: Int = 0,
)

@Serializable
data class SearchResponse(
    val hits: List<SearchHitDto> = emptyList(),
    val works: List<WorkSummaryDto> = emptyList(),
    val series: List<SeriesSummaryDto> = emptyList(),
    val results: List<WorkSummaryDto> = emptyList(),
    val total: Int? = null,
    val engine: String? = null,
) {
    val effectiveWorks: List<WorkSummaryDto>
        get() = when {
            works.isNotEmpty() -> works
            results.isNotEmpty() -> results
            else -> hits.filter { it.kind == "work" }.map { h ->
                WorkSummaryDto(
                    id = h.workId,
                    libraryId = h.libraryId,
                    mediaType = h.mediaType,
                    title = h.title,
                    author = h.author,
                    seriesTitle = h.seriesTitle,
                    coverUrl = h.coverUrl,
                )
            }
        }

    val effectiveSeries: List<SeriesSummaryDto>
        get() = if (series.isNotEmpty()) {
            series
        } else {
            hits.filter { it.kind == "series" }.map { h ->
                SeriesSummaryDto(
                    id = h.seriesId ?: h.workId,
                    libraryId = h.libraryId,
                    title = h.title,
                    author = h.author,
                    workCount = h.workCount ?: 0,
                    coverUrl = h.coverUrl,
                    mediaTypes = listOfNotNull(h.mediaType.takeIf { it.isNotBlank() }),
                )
            }
        }

    val effectiveAo3: List<SearchHitDto>
        get() = hits.filter { it.kind == "ao3" }
}

@Serializable
data class PageDimDto(
    val idx: Int,
    val width: Int,
    val height: Int,
    @SerialName("is_wide") val isWide: Boolean = false,
    val mime: String = "image/jpeg",
)

@Serializable
data class PageManifestDto(
    @SerialName("work_id") val workId: String,
    @SerialName("page_count") val pageCount: Int,
    @SerialName("reading_direction") val readingDirection: String = "ltr",
    val pages: List<PageDimDto> = emptyList(),
    @SerialName("double_pairs_cover_alone") val doublePairsCoverAlone: List<List<Int>> = emptyList(),
    @SerialName("double_pairs_no_cover") val doublePairsNoCover: List<List<Int>> = emptyList(),
)

@Serializable
data class NeighborWorkDto(
    val id: String,
    val title: String,
    @SerialName("series_order") val seriesOrder: Double? = null,
)

@Serializable
data class WorkNeighborsDto(
    val prev: NeighborWorkDto? = null,
    val next: NeighborWorkDto? = null,
    @SerialName("prev_work_id") val prevWorkId: String? = null,
    @SerialName("prev_title") val prevTitle: String? = null,
    @SerialName("next_work_id") val nextWorkId: String? = null,
    @SerialName("next_title") val nextTitle: String? = null,
) {
    val effectivePrev: NeighborWorkDto?
        get() = prev ?: prevWorkId?.takeIf { it.isNotBlank() }?.let {
            NeighborWorkDto(id = it, title = prevTitle ?: "Previous")
        }

    val effectiveNext: NeighborWorkDto?
        get() = next ?: nextWorkId?.takeIf { it.isNotBlank() }?.let {
            NeighborWorkDto(id = it, title = nextTitle ?: "Next")
        }
}

@Serializable
data class BlockAnchorDto(
    @SerialName("block_idx") val blockIdx: Int,
    @SerialName("char_offset") val charOffset: Int,
)

@Serializable
data class ChapterTranslationDto(
    @SerialName("body_html") val bodyHtml: String = "",
    @SerialName("target_lang") val targetLang: String = "",
    val status: String = "",
)

@Serializable
data class ChapterContentDto(
    @SerialName("work_id") val workId: String = "",
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    val title: String = "",
    val html: String = "",
    val css: String = "",
    @SerialName("word_count") val wordCount: Int = 0,
    val blocks: List<BlockAnchorDto> = emptyList(),
)

@Serializable
data class ChapterResponseDto(
    val chapter: ChapterContentDto,
    val translation: ChapterTranslationDto? = null,
)

@Serializable
data class LikeStatusDto(
    val liked: Boolean = false,
    @SerialName("liked_at") val likedAt: Long? = null,
)

@Serializable
data class LikesListResponse(
    val works: List<WorkSummaryDto> = emptyList(),
    val likes: List<WorkSummaryDto> = emptyList(),
) {
    val effectiveWorks: List<WorkSummaryDto> get() = if (works.isNotEmpty()) works else likes
}

@Serializable
data class BookmarkDto(
    val id: String,
    @SerialName("work_id") val workId: String,
    @SerialName("work_title") val workTitle: String? = null,
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("page_idx") val pageIdx: Int = 0,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val label: String? = null,
    @SerialName("created_at") val createdAt: Long? = null,
)

@Serializable
data class BookmarksResponse(
    val bookmarks: List<BookmarkDto> = emptyList(),
)

@Serializable
data class CreateBookmarkRequest(
    @SerialName("work_id") val workId: String? = null,
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("page_idx") val pageIdx: Int = 0,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val label: String? = null,
)

@Serializable
data class BookmarkCreateResponse(
    val bookmark: BookmarkDto,
)

@Serializable
data class CollectionDto(
    val id: String,
    val name: String,
    val description: String? = null,
    @SerialName("item_count") val itemCount: Int = 0,
    @SerialName("updated_at") val updatedAt: Long? = null,
)

@Serializable
data class CollectionsListResponse(
    val collections: List<CollectionDto> = emptyList(),
)

@Serializable
data class CollectionDetailResponse(
    val collection: CollectionDto,
    val items: List<WorkSummaryDto> = emptyList(),
)

@Serializable
data class CreateCollectionRequest(
    val name: String,
    val description: String? = null,
)

@Serializable
data class UpdateCollectionRequest(
    val name: String? = null,
    val description: String? = null,
    val items: List<String>? = null,
)

@Serializable
data class CollectionSingleResponse(
    val collection: CollectionDto,
)

@Serializable
data class HistoryEntryDto(
    @SerialName("work_id") val workId: String? = null,
    val work: WorkSummaryDto? = null,
    val title: String? = null,
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("page_idx") val pageIdx: Int = 0,
    @SerialName("updated_at") val updatedAt: Long? = null,
    @SerialName("total_pct") val totalPct: Double? = null,
    val pct: Double? = null,
) {
    val effectiveWorkId: String get() = work?.id ?: workId.orEmpty()
    val effectiveTitle: String get() = work?.title ?: title ?: "Untitled"
}

@Serializable
data class HistoryListResponse(
    val history: List<HistoryEntryDto> = emptyList(),
)

@Serializable
data class ContinueReadingResponse(
    val works: List<WorkSummaryDto> = emptyList(),
)
/**
 * Shared cover URL resolver across Work, Series, and Search DTOs.
 */
fun resolveAbsoluteCoverUrl(baseUrl: String, rawCoverUrl: String?, fallbackPath: String): String {
    val cleanBase = baseUrl.trimEnd('/')
    val candidate = rawCoverUrl?.takeIf { it.isNotBlank() }
    if (candidate != null) {
        return if (candidate.startsWith("http://") || candidate.startsWith("https://")) {
            candidate
        } else {
            "$cleanBase$candidate"
        }
    }
    return "$cleanBase$fallbackPath"
}

/**
 * Parses Luthesca's palette seed — either an ARGB u32/i32 number or a `#RRGGBB` hex string.
 */
fun parseSeedColor(element: JsonElement?): Color? {
    val prim = element as? JsonPrimitive ?: return null
    if (prim.isString) {
        val raw = prim.content.trim()
        if (raw.matches(Regex("^#[0-9a-fA-F]{6}$"))) {
            return runCatching { Color(android.graphics.Color.parseColor(raw)) }.getOrNull()
        }
        return null
    }
    val numeric = prim.longOrNull ?: prim.intOrNull?.toLong() ?: return null
    if (numeric == 0L) return null
    val rgb = (numeric and 0xFFFFFFL).toInt()
    return Color(0xFF000000.toInt() or rgb)
}

/**
 * PDF fixed-page ↔ reflowable-text view support, mirroring the Web reader's PDF handling
 * (`client/web/js/views/reader.js`: `isPdf`, pipeline pages/text, and synthetic `Pages X–Y`
 * chapters of 15 pages when a PDF has no chapters).
 *
 * PDF works are persisted as a pages pipeline with `chapter_count = 0` and no `chapters` rows
 * (`server/crates/luthesca-server/src/formats/mupdf/mod.rs`), yet the server serves reflowed text
 * through `GET /api/v1/works/{id}/chapters/{idx}` and translation through
 * `/works/{id}/chapters/{idx}/translate` for up to `ceil(page_count / 15)` synthetic chapters
 * (`media.rs` `is_pdf_reflow`, `translate.rs`). Keeping that math in one pure place lets the
 * detail screen, both readers, the TOC, progress sync and neighbor chaining agree on the same
 * page ↔ chapter mapping.
 */
object PdfViewSupport {
    /** Pages grouped into one synthetic PDF reflow chapter (matches server `PDF_PAGES_PER_CHAPTER`). */
    const val PAGES_PER_CHAPTER: Int = 15

    /** Non-zero word weight for synthetic chapters so blank-chapter skipping keeps every page group. */
    const val SYNTHETIC_WORD_COUNT: Int = 1000

    fun isPdf(work: WorkSummaryDto): Boolean = work.format.equals("pdf", ignoreCase = true)

    /** `ceil(pageCount / 15)`, clamped to at least 1 (matches server `div_ceil(15)` and Web). */
    fun syntheticChapterCount(pageCount: Int): Int {
        val pages = pageCount.coerceAtLeast(1)
        return (pages + PAGES_PER_CHAPTER - 1) / PAGES_PER_CHAPTER
    }

    /** Synthetic `Pages X–Y` summaries (1-based, inclusive) for a PDF without stored chapters. */
    fun syntheticChapters(pageCount: Int): List<ChapterSummaryDto> {
        val pages = pageCount.coerceAtLeast(1)
        val count = syntheticChapterCount(pages)
        return (1..count).map { idx ->
            val start = (idx - 1) * PAGES_PER_CHAPTER + 1
            val end = minOf(idx * PAGES_PER_CHAPTER, pages)
            ChapterSummaryDto(
                idx = idx,
                title = "Pages $start–$end",
                wordCount = SYNTHETIC_WORD_COUNT,
            )
        }
    }

    /** Chapters to show for a work: real chapters when present, else synthesized PDF page groups. */
    fun chaptersFor(work: WorkSummaryDto): List<ChapterSummaryDto> = when {
        work.chapters.isNotEmpty() -> work.chapters
        isPdf(work) -> syntheticChapters(work.pageCount)
        else -> emptyList()
    }

    /**
     * Effective chapter count: synthesized page groups for a PDF without stored chapters, otherwise
     * the existing `max(chapter_count, chapters.size, 1)` rule used by the readers.
     */
    fun chapterCountFor(work: WorkSummaryDto): Int =
        if (isPdf(work) && work.chapters.isEmpty()) {
            syntheticChapterCount(work.pageCount)
        } else {
            work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
        }

    /** 1-based text chapter containing 0-based [pageIdx]. */
    fun chapterForPage(pageIdx: Int, pageCount: Int): Int {
        val pages = pageCount.coerceAtLeast(1)
        return pageIdx.coerceIn(0, pages - 1) / PAGES_PER_CHAPTER + 1
    }

    /** First 0-based page of 1-based [chapterIdx] (clamped to the last page). */
    fun firstPageForChapter(chapterIdx: Int, pageCount: Int): Int {
        val pages = pageCount.coerceAtLeast(1)
        val chapter = chapterIdx.coerceAtLeast(1)
        return ((chapter - 1) * PAGES_PER_CHAPTER).coerceAtMost(pages - 1)
    }

    /**
     * Initial 0-based page for the fixed-page (Manga) reader.
     *
     * Text-view progress stores `page_idx = 0` and `chapter_idx = synthetic chapter`; page-view
     * progress stores the real `page_idx` (with `chapter_idx = 1`), so a PDF text session resumes
     * pages at the first page of its current `Pages X–Y` group.
     */
    fun initialPageFor(work: WorkSummaryDto): Int {
        val pageCount = work.pageCount.coerceAtLeast(1)
        val progress = work.progress ?: return 0
        val fromText = progress.pageIdx <= 0 && progress.chapterIdx > 1
        return if (fromText) {
            firstPageForChapter(progress.chapterIdx, pageCount)
        } else {
            progress.pageIdx.coerceIn(0, pageCount - 1)
        }
    }

    /**
     * Initial 1-based text chapter for the reflowable (Novel) reader.
     *
     * Page-view progress stores `chapter_idx = 1` with a real `page_idx`, so that page is mapped to
     * its synthetic chapter; text-view progress stores the synthetic chapter directly.
     */
    fun initialChapterFor(work: WorkSummaryDto): Int {
        val total = chapterCountFor(work)
        val progress = work.progress ?: return 1
        val chapter = when {
            progress.chapterIdx > 1 -> progress.chapterIdx
            isPdf(work) && progress.pageIdx > 0 -> chapterForPage(progress.pageIdx, work.pageCount)
            else -> progress.chapterIdx.coerceAtLeast(1)
        }
        return chapter.coerceIn(1, total)
    }
}
