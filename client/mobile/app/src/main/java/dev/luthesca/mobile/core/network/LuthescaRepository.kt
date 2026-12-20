package dev.luthesca.mobile.core.network

import dev.luthesca.mobile.core.rust.ParsedNovelChapter
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.core.rust.RustCacheStatsDto
import dev.luthesca.mobile.core.network.dto.Ao3AutocompleteHitDto
import dev.luthesca.mobile.core.network.dto.Ao3CachedWorksResponse
import dev.luthesca.mobile.core.network.dto.Ao3ContinueItemDto
import dev.luthesca.mobile.core.network.dto.Ao3ContinueResponse
import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.Ao3SearchFilters
import dev.luthesca.mobile.core.network.dto.Ao3SearchResponse
import dev.luthesca.mobile.core.network.dto.Ao3WorkDetailResponse
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import dev.luthesca.mobile.core.network.dto.ChapterResponseDto
import dev.luthesca.mobile.core.network.dto.ClientMeResponse
import dev.luthesca.mobile.core.network.dto.CollectionDetailResponse
import dev.luthesca.mobile.core.network.dto.CollectionDto
import dev.luthesca.mobile.core.network.dto.ContinueReadingResponse
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.CreateCollectionRequest
import dev.luthesca.mobile.core.network.dto.CursorPageResponse
import dev.luthesca.mobile.core.network.dto.HistoryEntryDto
import dev.luthesca.mobile.core.network.dto.LibrariesResponse
import dev.luthesca.mobile.core.network.dto.LibraryDto
import dev.luthesca.mobile.core.network.dto.LuthescaErrorEnvelope
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.core.network.dto.PatchTranslationPrefsRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.SearchResponse
import dev.luthesca.mobile.core.network.dto.SeriesDetailResponse
import dev.luthesca.mobile.core.network.dto.SeriesSummaryDto
import dev.luthesca.mobile.core.network.dto.TranslateWorkRequest
import dev.luthesca.mobile.core.network.dto.TranslationJobsResponse
import dev.luthesca.mobile.core.network.dto.TranslationPrefsResponse
import dev.luthesca.mobile.core.network.dto.UpdateCollectionRequest
import dev.luthesca.mobile.core.network.dto.WorkNeighborsDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import retrofit2.HttpException
import java.net.URLEncoder
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class LuthescaRepository @Inject constructor(
    private val api: LuthescaApi,
    private val json: Json,
    private val rustBackend: RustBackend,
) {
    val isRustBackendActive: Boolean get() = rustBackend.isNativeActive

    suspend fun clientMe(forceRefresh: Boolean = false): ClientMeResponse =
        rustBackend.cachedJson(
            path = "/api/v1/client/me",
            category = "meta",
            ttlSecs = 120,
            forceRefresh = forceRefresh,
        ) { api.clientMe() }

    suspend fun libraries(forceRefresh: Boolean = false): List<LibraryDto> =
        rustBackend.cachedJson<LibrariesResponse>(
            path = "/api/v1/libraries",
            category = "catalog",
            ttlSecs = 300,
            forceRefresh = forceRefresh,
        ) { api.libraries() }.libraries

    suspend fun continueReading(
        libraryId: String? = null,
        forceRefresh: Boolean = false,
    ): List<WorkSummaryDto> {
        val path = buildPath("/api/v1/history/continue", mapOf("library_id" to libraryId))
        return rustBackend.cachedJson<ContinueReadingResponse>(
            path = path,
            category = "history",
            ttlSecs = 30,
            forceRefresh = forceRefresh,
        ) { api.continueReading(libraryId) }.works
    }

    suspend fun works(
        libraryId: String? = null,
        mediaType: String? = null,
        tag: String? = null,
        status: String? = null,
        sort: String? = null,
        cursor: String? = null,
        limit: Int = 50,
        forceRefresh: Boolean = false,
    ): CursorPageResponse<WorkSummaryDto> {
        val path = buildPath(
            "/api/v1/works",
            mapOf(
                "library_id" to libraryId,
                "media_type" to mediaType,
                "tag" to tag,
                "status" to status,
                "sort" to sort,
                "cursor" to cursor,
                "limit" to limit.toString(),
            ),
        )
        return rustBackend.cachedJson(
            path = path,
            category = "catalog",
            ttlSecs = 120,
            forceRefresh = forceRefresh,
        ) { api.works(libraryId, mediaType, tag, status, sort, cursor, limit) }
    }

    suspend fun workDetail(workId: String, forceRefresh: Boolean = false): WorkSummaryDto {
        val raw = rustBackend.cachedJson<JsonElement>(
            path = "/api/v1/works/$workId",
            category = "work",
            ttlSecs = 90,
            forceRefresh = forceRefresh,
        ) { api.workDetail(workId) }
        val obj = raw as? JsonObject
        val target = obj?.get("work") ?: raw
        return json.decodeFromJsonElement(target)
    }

    suspend fun series(
        libraryId: String? = null,
        mediaType: String? = null,
        sort: String? = null,
        cursor: String? = null,
        limit: Int = 50,
        forceRefresh: Boolean = false,
    ): CursorPageResponse<SeriesSummaryDto> {
        val seriesSort = when (sort) {
            "title", "updated" -> sort
            else -> "updated"
        }
        val path = buildPath(
            "/api/v1/series",
            mapOf(
                "library_id" to libraryId,
                "media_type" to mediaType,
                "sort" to seriesSort,
                "cursor" to cursor,
                "limit" to limit.toString(),
            ),
        )
        return rustBackend.cachedJson(
            path = path,
            category = "catalog",
            ttlSecs = 180,
            forceRefresh = forceRefresh,
        ) { api.series(libraryId, mediaType, seriesSort, cursor, limit) }
    }

    suspend fun seriesDetail(
        seriesId: String,
        cursor: String? = null,
        forceRefresh: Boolean = false,
    ): SeriesDetailResponse {
        val path = buildPath("/api/v1/series/$seriesId", mapOf("cursor" to cursor, "limit" to "50"))
        return rustBackend.cachedJson(
            path = path,
            category = "catalog",
            ttlSecs = 120,
            forceRefresh = forceRefresh,
        ) { api.seriesDetail(seriesId, cursor) }
    }

    suspend fun search(
        query: String,
        scope: String = "series,works",
    ): SearchResponse = api.search(query = query, scope = scope)

    suspend fun pageManifest(workId: String, forceRefresh: Boolean = false): PageManifestDto =
        rustBackend.cachedJson(
            path = "/api/v1/works/$workId/page-manifest",
            category = "media",
            ttlSecs = 3600,
            forceRefresh = forceRefresh,
        ) { api.pageManifest(workId) }

    suspend fun neighbors(workId: String): WorkNeighborsDto =
        rustBackend.cachedJson(
            path = "/api/v1/works/$workId/neighbors",
            category = "work",
            ttlSecs = 300,
            forceRefresh = false,
        ) { api.neighbors(workId) }

    suspend fun chapter(workId: String, chapterIdx: Int): ChapterResponseDto =
        api.chapter(workId, chapterIdx)

    /**
     * Loads and parses a local novel chapter through the Rust backend (SQLite + ETag + native html5ever).
     */
    suspend fun parsedChapter(
        workId: String,
        chapterIdx: Int,
        forceRefresh: Boolean = false,
        preferOriginal: Boolean = false,
    ): ParsedNovelChapter = rustBackend.fetchAndParseChapter(
        source = if (preferOriginal) "local_orig" else "local",
        workId = workId,
        chapterIdx = chapterIdx,
        forceRefresh = forceRefresh || preferOriginal,
    ) {
        val resp = api.chapter(workId, chapterIdx)
        val html = if (preferOriginal) {
            resp.chapter.html
        } else {
            resp.translation?.bodyHtml?.takeIf { it.isNotBlank() } ?: resp.chapter.html
        }
        Triple(resp.chapter.title.ifBlank { "Chapter $chapterIdx" }, html, resp.chapter.blocks)
    }

    /**
     * Loads and parses an AO3 chapter through the Rust backend (SQLite + native html5ever).
     */
    suspend fun parsedAo3Chapter(
        workId: String,
        chapterIdx: Int,
        forceRefresh: Boolean = false,
        preferOriginal: Boolean = false,
    ): ParsedNovelChapter = rustBackend.fetchAndParseChapter(
        source = if (preferOriginal) "ao3_orig" else "ao3",
        workId = workId,
        chapterIdx = chapterIdx,
        forceRefresh = forceRefresh || preferOriginal,
    ) {
        val resp = api.ao3Chapter(workId, chapterIdx)
        val ch = resp.chapter
        val body = if (preferOriginal) {
            ch.bodyHtml.orEmpty()
        } else {
            resp.translation?.bodyHtml?.takeIf { it.isNotBlank() } ?: ch.bodyHtml.orEmpty()
        }
        val combined = buildString {
            ch.summaryHtml?.takeIf { it.isNotBlank() }?.let { append("<blockquote>$it</blockquote><hr/>") }
            ch.notesBeforeHtml?.takeIf { it.isNotBlank() }?.let { append("<blockquote>$it</blockquote><hr/>") }
            append(body)
            ch.notesAfterHtml?.takeIf { it.isNotBlank() }?.let { append("<hr/><blockquote>$it</blockquote>") }
        }
        Triple(ch.title?.takeIf { it.isNotBlank() } ?: "Chapter $chapterIdx", combined, emptyList())
    }

    suspend fun upsertProgress(workId: String, request: ProgressUpdateRequest) =
        api.upsertProgress(workId, request).also {
            rustBackend.invalidatePrefix("/api/v1/history/continue")
            rustBackend.invalidatePrefix("/api/v1/works/$workId")
        }

    suspend fun clearProgress(workId: String) {
        api.clearProgress(workId)
        rustBackend.invalidatePrefix("/api/v1/history/continue")
        rustBackend.invalidatePrefix("/api/v1/works/$workId")
    }

    // Likes
    suspend fun likes(): List<WorkSummaryDto> = api.likes().effectiveWorks
    suspend fun likeStatus(workId: String): Boolean = api.likeStatus(workId).liked
    suspend fun setLiked(workId: String, liked: Boolean): Boolean =
        if (liked) api.likeWork(workId).liked else api.unlikeWork(workId).liked

    // Bookmarks
    suspend fun bookmarks(): List<BookmarkDto> = api.bookmarks().bookmarks
    suspend fun createBookmark(request: CreateBookmarkRequest): BookmarkDto =
        api.createBookmark(request).bookmark

    suspend fun deleteBookmark(id: String) {
        api.deleteBookmark(id)
    }

    suspend fun workBookmarks(workId: String): List<BookmarkDto> =
        api.workBookmarks(workId).bookmarks

    suspend fun createWorkBookmark(workId: String, request: CreateBookmarkRequest): BookmarkDto =
        api.createWorkBookmark(workId, request).bookmark

    suspend fun deleteWorkBookmark(workId: String, bookmarkId: String) {
        api.deleteWorkBookmark(workId, bookmarkId)
    }

    // Collections
    suspend fun collections(): List<CollectionDto> = api.collections().collections
    suspend fun createCollection(name: String, description: String? = null): CollectionDto =
        api.createCollection(CreateCollectionRequest(name, description)).collection

    suspend fun collectionDetail(id: String): CollectionDetailResponse = api.collectionDetail(id)
    suspend fun updateCollection(
        id: String,
        name: String? = null,
        description: String? = null,
        items: List<String>? = null,
    ): CollectionDto = api.updateCollection(id, UpdateCollectionRequest(name, description, items)).collection

    suspend fun deleteCollection(id: String) {
        api.deleteCollection(id)
    }

    // History
    suspend fun history(limit: Int = 50): List<HistoryEntryDto> = api.history(limit).history
    suspend fun deleteHistoryEntry(workId: String) {
        api.deleteHistoryEntry(workId)
        rustBackend.invalidatePrefix("/api/v1/history/continue")
    }

    suspend fun clearHistory() {
        api.clearHistory()
        rustBackend.invalidatePrefix("/api/v1/history/continue")
    }

    // AO3 integration
    suspend fun ao3Cached(
        query: String? = null,
        page: Int = 1,
        limit: Int = 40,
        forceRefresh: Boolean = false,
    ): Ao3CachedWorksResponse {
        val path = buildPath(
            "/api/v1/ao3/cached",
            mapOf("q" to query?.takeIf { it.isNotBlank() }, "page" to page.toString(), "limit" to limit.toString()),
        )
        return rustBackend.cachedJson(
            path = path,
            category = "ao3",
            ttlSecs = 120,
            forceRefresh = forceRefresh,
        ) { api.ao3Cached(query?.takeIf { it.isNotBlank() }, page, limit) }
    }

    suspend fun ao3Continue(forceRefresh: Boolean = false): List<Ao3ContinueItemDto> =
        rustBackend.cachedJson<Ao3ContinueResponse>(
            path = "/api/v1/ao3/continue?limit=12",
            category = "ao3",
            ttlSecs = 30,
            forceRefresh = forceRefresh,
        ) { api.ao3Continue() }.items

    suspend fun ao3Search(
        query: String,
        filters: Ao3SearchFilters = Ao3SearchFilters(),
        page: Int = 1,
    ): Ao3SearchResponse = api.ao3Search(
        tag = filters.tag?.trim()?.takeIf { it.isNotEmpty() },
        query = query.trim().takeIf { it.isNotEmpty() },
        fandom = filters.fandom.trim().takeIf { it.isNotEmpty() },
        characters = filters.characters.trim().takeIf { it.isNotEmpty() },
        relationships = filters.relationships.trim().takeIf { it.isNotEmpty() },
        rating = filters.rating?.takeIf { it.isNotBlank() },
        category = filters.category?.takeIf { it.isNotBlank() },
        includeTags = filters.includeTags.takeIf { it.isNotEmpty() },
        excludeTags = filters.excludeTags.takeIf { it.isNotEmpty() },
        language = filters.language.trim().takeIf { it.isNotEmpty() },
        wordsFrom = filters.wordsFrom.trim().takeIf { it.isNotEmpty() },
        wordsTo = filters.wordsTo.trim().takeIf { it.isNotEmpty() },
        complete = filters.complete?.takeIf { it.isNotBlank() },
        crossover = filters.crossover?.takeIf { it.isNotBlank() },
        singleChapter = if (filters.singleChapter) true else null,
        sort = filters.sort.takeIf { it != "best_match" },
        direction = filters.direction.takeIf { filters.sort != "best_match" },
        page = page,
    )

    suspend fun ao3Autocomplete(kind: String = "tag", term: String): List<Ao3AutocompleteHitDto> {
        val trimmed = term.trim()
        if (trimmed.length < 2) return emptyList()
        return runCatching { api.ao3Autocomplete(kind = kind, term = trimmed).items }.getOrDefault(emptyList())
    }

    suspend fun ao3WorkDetail(workId: String, forceRefresh: Boolean = false): Ao3WorkDetailResponse =
        rustBackend.cachedJson(
            path = "/api/v1/ao3/works/$workId?refresh=${if (forceRefresh) 1 else 0}",
            category = "ao3",
            ttlSecs = 180,
            forceRefresh = forceRefresh,
        ) { api.ao3WorkDetail(workId, if (forceRefresh) 1 else 0) }

    suspend fun ao3UpsertProgress(workId: String, request: Ao3ProgressUpdateRequest) {
        api.ao3UpsertProgress(workId, request)
        rustBackend.invalidatePrefix("/api/v1/ao3/continue")
        rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
    }

    suspend fun ao3Kudos(workId: String) {
        api.ao3Kudos(workId)
        rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
    }

    // Machine Translation
    suspend fun translationPrefs(): TranslationPrefsResponse = api.translationPrefs()

    suspend fun updateTranslationPrefs(request: PatchTranslationPrefsRequest): TranslationPrefsResponse =
        api.patchTranslationPrefs(request)

    suspend fun translationJobs(limit: Int = 50): TranslationJobsResponse =
        api.translationJobs(limit)

    suspend fun cancelActiveTranslation() {
        val resp = api.cancelActiveTranslation()
        if (!resp.isSuccessful) throw HttpException(resp)
    }

    suspend fun translateLocalWork(workId: String, chapterIdx: Int? = null, scope: String? = null) {
        val resp = api.translateLocalWork(workId, TranslateWorkRequest(chapterIdx = chapterIdx, scope = scope))
        if (!resp.isSuccessful) throw HttpException(resp)
        rustBackend.invalidatePrefix("/api/v1/works/$workId")
    }

    suspend fun translateLocalChapter(workId: String, chapterIdx: Int) {
        val resp = api.translateLocalChapter(workId, chapterIdx)
        if (!resp.isSuccessful) throw HttpException(resp)
        rustBackend.invalidatePrefix("/api/v1/works/$workId")
    }

    suspend fun translateAo3Work(workId: String, chapterIdx: Int? = null, scope: String? = null) {
        val resp = api.translateAo3Work(workId, TranslateWorkRequest(chapterIdx = chapterIdx, scope = scope))
        if (!resp.isSuccessful) throw HttpException(resp)
        rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
    }

    suspend fun translateAo3Chapter(workId: String, chapterIdx: Int) {
        val resp = api.translateAo3Chapter(workId, chapterIdx)
        if (!resp.isSuccessful) throw HttpException(resp)
        rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
    }

    suspend fun invalidateTranslationCaches(workId: String? = null) {
        if (!workId.isNullOrBlank()) {
            val clean = workId.removePrefix("local:")
            rustBackend.invalidatePrefix("/api/v1/works/$clean")
            rustBackend.invalidatePrefix("/api/v1/ao3/works/$clean")
        }
        rustBackend.clearCache("chapters")
    }

    // Systematic cache controls
    suspend fun cacheStats(): RustCacheStatsDto = rustBackend.cacheStats()
    suspend fun clearCache(category: String = "all"): Long = rustBackend.clearCache(category)
    suspend fun pruneCache(): Long = rustBackend.pruneCache()

    private fun buildPath(base: String, params: Map<String, String?>): String {
        val qs = params.entries
            .filter { !it.value.isNullOrBlank() }
            .joinToString("&") { (k, v) ->
                "$k=${URLEncoder.encode(v, "UTF-8")}"
            }
        return if (qs.isEmpty()) base else "$base?$qs"
    }

    fun formatError(throwable: Throwable): String {
        if (throwable is HttpException) {
            val body = runCatching { throwable.response()?.errorBody()?.string() }.getOrNull()
            if (!body.isNullOrBlank()) {
                val env = runCatching { json.decodeFromString<LuthescaErrorEnvelope>(body) }.getOrNull()
                if (env?.error != null) {
                    return "${env.error.message} (${env.error.code}, HTTP ${throwable.code()})"
                }
            }
            return "HTTP ${throwable.code()}: ${throwable.message()}"
        }
        return throwable.localizedMessage ?: throwable.javaClass.simpleName
    }
}
