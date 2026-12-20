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
data class WorkDetailResponse(
    val work: WorkSummaryDto? = null,
    // Some endpoints return WorkSummaryDto directly at root; support both via custom helper if needed
)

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
) {
    fun resolveCoverUrl(baseUrl: String): String? {
        val raw = coverUrl?.takeIf { it.isNotBlank() } ?: return null
        return if (raw.startsWith("http")) raw else "${baseUrl.trimEnd('/')}$raw"
    }
}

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

// ── AO3 DTOs ──────────────────────────────────────────────────────────────────

@Serializable
data class Ao3WorkSummaryDto(
    @SerialName("work_id") val workId: String = "",
    @SerialName("ao3_id") val ao3Id: String = "",
    val title: String = "Untitled",
    val authors: List<String> = emptyList(),
    val summary: String? = null,
    val fandoms: List<String> = emptyList(),
    val relationships: List<String> = emptyList(),
    val characters: List<String> = emptyList(),
    @SerialName("additional_tags") val additionalTags: List<String> = emptyList(),
    val rating: String? = null,
    val language: String? = null,
    @SerialName("published_at") val publishedAt: String? = null,
    val complete: Boolean? = null,
    @SerialName("word_count") val wordCount: Int? = null,
    @SerialName("chapter_count") val chapterCount: Int = 1,
    val kudos: Int? = null,
    val hits: Int? = null,
    val bookmarks: Int? = null,
    val restricted: Boolean = false,
) {
    val effectiveId: String get() = workId.ifBlank { ao3Id }
    val authorLabel: String get() = authors.joinToString(", ").ifBlank { "Anonymous" }
}

@Serializable
data class Ao3CachedWorksResponse(
    val works: List<Ao3WorkSummaryDto> = emptyList(),
    val total: Int = 0,
    val page: Int = 1,
    @SerialName("has_next") val hasNext: Boolean = false,
)

@Serializable
data class Ao3SearchResponse(
    @SerialName("canonical_tag") val canonicalTag: String? = null,
    val summary: String = "",
    val total: Int = 0,
    val works: List<Ao3WorkSummaryDto> = emptyList(),
    val page: Int = 1,
    @SerialName("has_next") val hasNext: Boolean = false,
)

@Serializable
data class Ao3AutocompleteHitDto(
    val id: String = "",
    val name: String = "",
)

@Serializable
data class Ao3AutocompleteResponse(
    val items: List<Ao3AutocompleteHitDto> = emptyList(),
)

data class Ao3SearchFilters(
    val tag: String? = null,
    val sort: String = "best_match", // best_match, revised_at, kudos, hits, bookmarks, comments, words
    val direction: String = "desc",
    val rating: String? = null, // 9, 10, 11, 12, 13
    val category: String? = null, // 21, 22, 23, 116, 2246, 24
    val complete: String? = null, // "T" (complete), "F" (in progress), null (any)
    val crossover: String? = null, // "F" (exclude), "T" (only), null (any)
    val singleChapter: Boolean = false,
    val fandom: String = "",
    val characters: String = "",
    val relationships: String = "",
    val includeTags: List<String> = emptyList(),
    val excludeTags: List<String> = emptyList(),
    val wordsFrom: String = "",
    val wordsTo: String = "",
    val language: String = "",
) {
    val activeCount: Int
        get() {
            var count = 0
            if (!tag.isNullOrBlank()) count++
            if (sort != "best_match") count++
            if (!rating.isNullOrBlank()) count++
            if (!category.isNullOrBlank()) count++
            if (!complete.isNullOrBlank()) count++
            if (!crossover.isNullOrBlank()) count++
            if (singleChapter) count++
            if (fandom.isNotBlank()) count++
            if (characters.isNotBlank()) count++
            if (relationships.isNotBlank()) count++
            count += includeTags.size + excludeTags.size
            if (wordsFrom.isNotBlank() || wordsTo.isNotBlank()) count++
            if (language.isNotBlank()) count++
            return count
        }
}

@Serializable
data class Ao3ProgressDto(
    @SerialName("work_id") val workId: String = "",
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val pct: Double = 0.0,
    @SerialName("updated_at") val updatedAt: Long? = null,
)

@Serializable
data class Ao3ProgressUpdateRequest(
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("block_idx") val blockIdx: Int = 0,
    @SerialName("char_offset") val charOffset: Int = 0,
    val pct: Double = 0.0,
)

@Serializable
data class Ao3ContinueItemDto(
    val progress: Ao3ProgressDto,
    val title: String = "Untitled",
    val authors: List<String> = emptyList(),
    @SerialName("chapter_count") val chapterCount: Int = 1,
)

@Serializable
data class Ao3ContinueResponse(
    val items: List<Ao3ContinueItemDto> = emptyList(),
)

@Serializable
data class Ao3ChapterSummaryDto(
    val index: Int = 1,
    val title: String? = null,
    @SerialName("ao3_id") val ao3Id: String? = null,
) {
    val displayTitle: String get() = title?.takeIf { it.isNotBlank() } ?: "Chapter $index"
}

@Serializable
data class Ao3WorkDetailDto(
    @SerialName("ao3_id") val ao3Id: String = "",
    val title: String = "Untitled",
    val authors: List<String> = emptyList(),
    val summary: String? = null,
    val fandoms: List<String> = emptyList(),
    val relationships: List<String> = emptyList(),
    val characters: List<String> = emptyList(),
    @SerialName("additional_tags") val additionalTags: List<String> = emptyList(),
    val warnings: List<String> = emptyList(),
    val categories: List<String> = emptyList(),
    val rating: String? = null,
    val language: String? = null,
    @SerialName("published_at") val publishedAt: String? = null,
    val complete: Boolean? = null,
    @SerialName("word_count") val wordCount: Int? = null,
    val kudos: Int? = null,
    @SerialName("comment_count") val commentCount: Int? = null,
    val hits: Int? = null,
    val bookmarks: Int? = null,
    @SerialName("chapter_count") val chapterCount: Int = 1,
    val chapters: List<Ao3ChapterSummaryDto> = emptyList(),
    val restricted: Boolean = false,
) {
    val authorLabel: String get() = authors.joinToString(", ").ifBlank { "Anonymous" }
}

@Serializable
data class Ao3UserStateDto(
    val kudosed: Boolean = false,
    val subscribed: Boolean = false,
    @SerialName("marked_for_later") val markedForLater: Boolean = false,
)

@Serializable
data class Ao3WorkDetailResponse(
    val work: Ao3WorkDetailDto,
    val progress: Ao3ProgressDto? = null,
    @SerialName("user_state") val userState: Ao3UserStateDto? = null,
    val translation: WorkTranslationDto? = null,
)

@Serializable
data class Ao3ChapterContentDto(
    val index: Int = 1,
    val title: String? = null,
    @SerialName("ao3_id") val ao3Id: String? = null,
    @SerialName("summary_html") val summaryHtml: String? = null,
    @SerialName("notes_before_html") val notesBeforeHtml: String? = null,
    @SerialName("body_html") val bodyHtml: String? = null,
    @SerialName("notes_after_html") val notesAfterHtml: String? = null,
)

@Serializable
data class Ao3ChapterResponseDto(
    val chapter: Ao3ChapterContentDto,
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

// ── Translations ─────────────────────────────────────────────────────────────────────────────────

@Serializable
data class TranslationPrefsDto(
    @SerialName("target_lang") val targetLang: String = "en",
    val engine: String = "libretranslate",
    val endpoint: String = "",
    val model: String = "",
    @SerialName("has_api_key") val hasApiKey: Boolean = false,
    @SerialName("use_admin_default") val useAdminDefault: Boolean = true,
    @SerialName("translate_notes") val translateNotes: Boolean = false,
    @SerialName("admin_default_engine") val adminDefaultEngine: String? = null,
)

@Serializable
data class TranslationPrefsResponse(
    val prefs: TranslationPrefsDto = TranslationPrefsDto(),
    @SerialName("admin_default_engine") val adminDefaultEngine: String? = null,
)

@Serializable
data class PatchTranslationPrefsRequest(
    @SerialName("target_lang") val targetLang: String? = null,
    val engine: String? = null,
    val endpoint: String? = null,
    val model: String? = null,
    @SerialName("api_key") val apiKey: String? = null,
    @SerialName("clear_api_key") val clearApiKey: Boolean = false,
    @SerialName("use_admin_default") val useAdminDefault: Boolean? = null,
    @SerialName("translate_notes") val translateNotes: Boolean? = null,
)

@Serializable
data class WorkTranslationDto(
    @SerialName("target_lang") val targetLang: String = "",
    val title: String? = null,
    @SerialName("summary_html") val summaryHtml: String? = null,
    @SerialName("translated_chapters") val translatedChapters: List<Int> = emptyList(),
) {
    val hasTranslation: Boolean
        get() = translatedChapters.isNotEmpty() || !title.isNullOrBlank() || !summaryHtml.isNullOrBlank()

    val plainSummary: String?
        get() = summaryHtml
            ?.replace(Regex("<[^>]+>"), " ")
            ?.replace(Regex("\\s+"), " ")
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
}

@Serializable
data class TranslationActiveJobDto(
    @SerialName("work_id") val workId: String = "",
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("target_lang") val targetLang: String = "",
    val status: String = "",
    val state: String = "",
    @SerialName("completed_chunks") val completedChunks: Int = 0,
    @SerialName("done_blocks") val doneBlocks: Int = 0,
    @SerialName("done_chunks") val doneChunksLegacy: Int = 0,
    @SerialName("total_chunks") val totalChunks: Int = 0,
    @SerialName("total_blocks") val totalBlocks: Int = 0,
    val pct: Int? = null,
    val error: String? = null,
) {
    val doneChunks: Int
        get() = maxOf(completedChunks, doneBlocks, doneChunksLegacy)

    val effectiveTotalChunks: Int
        get() = maxOf(totalChunks, totalBlocks)

    val effectiveStatus: String
        get() = status.ifBlank { state }.lowercase()

    val isRunning: Boolean
        get() = effectiveStatus == "running"

    val isCompleted: Boolean
        get() = effectiveStatus == "completed" || effectiveStatus == "done"

    val isCancelled: Boolean
        get() = effectiveStatus == "cancelled"

    val isFailed: Boolean
        get() = effectiveStatus == "failed"

    val progressFraction: Float
        get() = when {
            effectiveTotalChunks > 0 -> (doneChunks.toFloat() / effectiveTotalChunks.toFloat()).coerceIn(0f, 1f)
            pct != null -> (pct.toFloat() / 100f).coerceIn(0f, 1f)
            isCompleted -> 1f
            else -> 0f
        }

    val progressPercent: Int
        get() = pct ?: (progressFraction * 100f).toInt().coerceIn(0, 100)
}

@Serializable
data class TranslationAuditItemDto(
    val id: Long = 0,
    @SerialName("work_id") val workId: String = "",
    @SerialName("chapter_idx") val chapterIdx: Int? = null,
    @SerialName("target_lang") val targetLang: String = "",
    @SerialName("engine_kind") val engineKind: String = "",
    val status: String = "",
    @SerialName("error_message") val errorMessage: String? = null,
    @SerialName("created_at") val createdAt: Long = 0,
)

@Serializable
data class TranslationJobsResponse(
    val active: TranslationActiveJobDto? = null,
    val audit: List<TranslationAuditItemDto> = emptyList(),
)

@Serializable
data class TranslateWorkRequest(
    @SerialName("chapter_idx") val chapterIdx: Int? = null,
    val scope: String? = null,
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
