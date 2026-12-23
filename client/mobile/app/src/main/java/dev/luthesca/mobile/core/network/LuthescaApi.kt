package dev.luthesca.mobile.core.network

import dev.luthesca.mobile.core.network.dto.Ao3AutocompleteResponse
import dev.luthesca.mobile.core.network.dto.Ao3ActionResponse
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkMutationResponse
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkRequest
import dev.luthesca.mobile.core.network.dto.Ao3CachedWorksResponse
import dev.luthesca.mobile.core.network.dto.Ao3ChapterResponseDto
import dev.luthesca.mobile.core.network.dto.Ao3CommentRequest
import dev.luthesca.mobile.core.network.dto.Ao3CommentUpdateRequest
import dev.luthesca.mobile.core.network.dto.Ao3CommentsResponse
import dev.luthesca.mobile.core.network.dto.Ao3ContinueResponse
import dev.luthesca.mobile.core.network.dto.Ao3CookieImportRequest
import dev.luthesca.mobile.core.network.dto.Ao3KnownTagsResponse
import dev.luthesca.mobile.core.network.dto.Ao3LoginRequest
import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.Ao3SearchResponse
import dev.luthesca.mobile.core.network.dto.Ao3SessionPingResponse
import dev.luthesca.mobile.core.network.dto.Ao3SessionResponse
import dev.luthesca.mobile.core.network.dto.Ao3SubscribeRequest
import dev.luthesca.mobile.core.network.dto.Ao3WorkDetailResponse
import dev.luthesca.mobile.core.network.dto.AnnotationEnvelopeResponse
import dev.luthesca.mobile.core.network.dto.AnnotationsResponse
import dev.luthesca.mobile.core.network.dto.BookmarkCreateResponse
import dev.luthesca.mobile.core.network.dto.BookmarksResponse
import dev.luthesca.mobile.core.network.dto.ChapterResponseDto
import dev.luthesca.mobile.core.network.dto.ClientMeResponse
import dev.luthesca.mobile.core.network.dto.CollectionDetailResponse
import dev.luthesca.mobile.core.network.dto.CollectionSingleResponse
import dev.luthesca.mobile.core.network.dto.CollectionsListResponse
import dev.luthesca.mobile.core.network.dto.ContinueReadingResponse
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.CreateAnnotationRequest
import dev.luthesca.mobile.core.network.dto.CreateCollectionRequest
import dev.luthesca.mobile.core.network.dto.CursorPageResponse
import dev.luthesca.mobile.core.network.dto.HistoryListResponse
import dev.luthesca.mobile.core.network.dto.LibrariesResponse
import dev.luthesca.mobile.core.network.dto.LikeStatusDto
import dev.luthesca.mobile.core.network.dto.LikesListResponse
import dev.luthesca.mobile.core.network.dto.PatchTranslationPrefsRequest
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.core.network.dto.PrefsResponseDto
import dev.luthesca.mobile.core.network.dto.ProgressDto
import dev.luthesca.mobile.core.network.dto.ProgressListResponse
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.SearchResponse
import dev.luthesca.mobile.core.network.dto.SeriesDetailResponse
import dev.luthesca.mobile.core.network.dto.SeriesSummaryDto
import dev.luthesca.mobile.core.network.dto.SingleProgressResponse
import dev.luthesca.mobile.core.network.dto.TranslateWorkRequest
import dev.luthesca.mobile.core.network.dto.TranslationJobsResponse
import dev.luthesca.mobile.core.network.dto.TranslationPrefsResponse
import dev.luthesca.mobile.core.network.dto.UpdateAnnotationRequest
import dev.luthesca.mobile.core.network.dto.UpdateCollectionRequest
import dev.luthesca.mobile.core.network.dto.WorkNeighborsDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import okhttp3.ResponseBody
import retrofit2.Response
import retrofit2.http.Body
import retrofit2.http.DELETE
import retrofit2.http.GET
import retrofit2.http.PATCH
import retrofit2.http.POST
import retrofit2.http.PUT
import retrofit2.http.Path
import retrofit2.http.Query

interface LuthescaApi {

    @GET("health")
    suspend fun health(): Response<ResponseBody>

    @GET("api/v1/client/me")
    suspend fun clientMe(): ClientMeResponse

    @GET("api/v1/libraries")
    suspend fun libraries(): LibrariesResponse

    // Catalog, search & series
    @GET("api/v1/works")
    suspend fun works(
        @Query("library_id") libraryId: String? = null,
        @Query("media_type") mediaType: String? = null,
        @Query("tag") tag: String? = null,
        @Query("status") status: String? = null,
        @Query("sort") sort: String? = null,
        @Query("cursor") cursor: String? = null,
        @Query("limit") limit: Int = 50,
    ): CursorPageResponse<WorkSummaryDto>

    @GET("api/v1/works/{id}")
    suspend fun workDetail(@Path("id") id: String): JsonElement

    @GET("api/v1/search")
    suspend fun search(
        @Query("q") query: String,
        @Query("engine") engine: String = "hybrid",
        @Query("scope") scope: String = "works,series",
        @Query("limit") limit: Int = 50,
    ): SearchResponse

    @GET("api/v1/series")
    suspend fun series(
        @Query("library_id") libraryId: String? = null,
        @Query("media_type") mediaType: String? = null,
        @Query("sort") sort: String? = null,
        @Query("cursor") cursor: String? = null,
        @Query("limit") limit: Int = 50,
    ): CursorPageResponse<SeriesSummaryDto>

    @GET("api/v1/series/{id}")
    suspend fun seriesDetail(
        @Path("id") id: String,
        @Query("cursor") cursor: String? = null,
        @Query("limit") limit: Int = 50,
    ): SeriesDetailResponse

    // Media
    @GET("api/v1/works/{id}/page-manifest")
    suspend fun pageManifest(@Path("id") workId: String): PageManifestDto

    @GET("api/v1/works/{id}/neighbors")
    suspend fun neighbors(@Path("id") workId: String): WorkNeighborsDto

    @GET("api/v1/works/{id}/chapters/{idx}")
    suspend fun chapter(
        @Path("id") workId: String,
        @Path("idx") chapterIdx: Int,
    ): ChapterResponseDto

    // Reading progress
    @GET("api/v1/progress")
    suspend fun recentProgress(@Query("limit") limit: Int = 100): ProgressListResponse

    @GET("api/v1/progress/{workId}")
    suspend fun workProgress(@Path("workId") workId: String): SingleProgressResponse

    @PUT("api/v1/progress/{workId}")
    suspend fun upsertProgress(
        @Path("workId") workId: String,
        @Body body: ProgressUpdateRequest,
    ): ProgressDto

    @DELETE("api/v1/progress/{workId}")
    suspend fun clearProgress(@Path("workId") workId: String): Response<Unit>

    // Likes
    @GET("api/v1/likes")
    suspend fun likes(@Query("limit") limit: Int = 200): LikesListResponse

    @GET("api/v1/works/{workId}/like")
    suspend fun likeStatus(@Path("workId") workId: String): LikeStatusDto

    @PUT("api/v1/works/{workId}/like")
    suspend fun likeWork(@Path("workId") workId: String): LikeStatusDto

    @DELETE("api/v1/works/{workId}/like")
    suspend fun unlikeWork(@Path("workId") workId: String): LikeStatusDto

    // Bookmarks (global position + in-reader)
    @GET("api/v1/bookmarks")
    suspend fun bookmarks(): BookmarksResponse

    @POST("api/v1/bookmarks")
    suspend fun createBookmark(@Body body: CreateBookmarkRequest): BookmarkCreateResponse

    @DELETE("api/v1/bookmarks/{id}")
    suspend fun deleteBookmark(@Path("id") id: String): Response<Unit>

    @GET("api/v1/works/{id}/bookmarks")
    suspend fun workBookmarks(@Path("id") workId: String): BookmarksResponse

    @POST("api/v1/works/{id}/bookmarks")
    suspend fun createWorkBookmark(
        @Path("id") workId: String,
        @Body body: CreateBookmarkRequest,
    ): BookmarkCreateResponse

    @DELETE("api/v1/works/{id}/bookmarks/{bmId}")
    suspend fun deleteWorkBookmark(
        @Path("id") workId: String,
        @Path("bmId") bookmarkId: String,
    ): Response<Unit>

    // Collections
    @GET("api/v1/collections")
    suspend fun collections(): CollectionsListResponse

    @POST("api/v1/collections")
    suspend fun createCollection(@Body body: CreateCollectionRequest): CollectionSingleResponse

    @GET("api/v1/collections/{id}")
    suspend fun collectionDetail(@Path("id") id: String): CollectionDetailResponse

    @PATCH("api/v1/collections/{id}")
    suspend fun updateCollection(
        @Path("id") id: String,
        @Body body: UpdateCollectionRequest,
    ): CollectionSingleResponse

    @DELETE("api/v1/collections/{id}")
    suspend fun deleteCollection(@Path("id") id: String): Response<Unit>

    // History
    @GET("api/v1/history")
    suspend fun history(@Query("limit") limit: Int = 50): HistoryListResponse

    @GET("api/v1/history/continue")
    suspend fun continueReading(
        @Query("library_id") libraryId: String? = null,
    ): ContinueReadingResponse

    @DELETE("api/v1/history/{workId}")
    suspend fun deleteHistoryEntry(@Path("workId") workId: String): Response<Unit>

    @DELETE("api/v1/history")
    suspend fun clearHistory(): Response<Unit>

    // AO3 integration
    @GET("api/v1/ao3/cached")
    suspend fun ao3Cached(
        @Query("q") query: String? = null,
        @Query("page") page: Int = 1,
        @Query("limit") limit: Int = 40,
    ): Ao3CachedWorksResponse

    @GET("api/v1/ao3/continue")
    suspend fun ao3Continue(@Query("limit") limit: Int = 12): Ao3ContinueResponse

    @GET("api/v1/ao3/search")
    suspend fun ao3Search(
        @Query("tag") tag: String? = null,
        @Query("q") query: String? = null,
        @Query("fandom") fandom: String? = null,
        @Query("characters") characters: String? = null,
        @Query("relationships") relationships: String? = null,
        @Query("rating") rating: String? = null,
        @Query("category") category: String? = null,
        @Query("include_tag") includeTags: List<String>? = null,
        @Query("exclude_tag") excludeTags: List<String>? = null,
        @Query("language") language: String? = null,
        @Query("words_from") wordsFrom: String? = null,
        @Query("words_to") wordsTo: String? = null,
        @Query("complete") complete: String? = null,
        @Query("crossover") crossover: String? = null,
        @Query("single_chapter") singleChapter: Boolean? = null,
        @Query("sort") sort: String? = null,
        @Query("direction") direction: String? = null,
        @Query("page") page: Int = 1,
    ): Ao3SearchResponse

    @GET("api/v1/ao3/autocomplete")
    suspend fun ao3Autocomplete(
        @Query("kind") kind: String = "tag",
        @Query("term") term: String,
        @Query("live") live: Int? = null,
    ): Ao3AutocompleteResponse

    @GET("api/v1/ao3/known-tags")
    suspend fun ao3KnownTags(
        @Query("q") query: String? = null,
        @Query("kind") kind: String? = null,
        @Query("limit") limit: Int = 40,
        @Query("offset") offset: Int = 0,
    ): Ao3KnownTagsResponse

    @GET("api/v1/ao3/works/{id}")
    suspend fun ao3WorkDetail(
        @Path("id") workId: String,
        @Query("refresh") refresh: Int = 0,
    ): Ao3WorkDetailResponse

    @GET("api/v1/ao3/works/{id}/chapters/{idx}")
    suspend fun ao3Chapter(
        @Path("id") workId: String,
        @Path("idx") chapterIdx: Int,
    ): Ao3ChapterResponseDto

    @PUT("api/v1/ao3/works/{id}/progress")
    suspend fun ao3UpsertProgress(
        @Path("id") workId: String,
        @Body body: Ao3ProgressUpdateRequest,
    ): Response<ResponseBody>

    @POST("api/v1/ao3/works/{id}/kudos")
    suspend fun ao3Kudos(@Path("id") workId: String): Response<ResponseBody>

    // Machine Translation (local reflowable works & AO3)
    @GET("api/v1/ao3/translation/prefs")
    suspend fun translationPrefs(): TranslationPrefsResponse

    @PATCH("api/v1/ao3/translation/prefs")
    suspend fun patchTranslationPrefs(
        @Body body: PatchTranslationPrefsRequest,
    ): TranslationPrefsResponse

    @GET("api/v1/ao3/translation/jobs")
    suspend fun translationJobs(
        @Query("limit") limit: Int = 50,
    ): TranslationJobsResponse

    @DELETE("api/v1/ao3/translation/jobs")
    suspend fun cancelActiveTranslation(): Response<ResponseBody>

    @POST("api/v1/works/{id}/translate")
    suspend fun translateLocalWork(
        @Path("id") workId: String,
        @Body body: TranslateWorkRequest = TranslateWorkRequest(),
    ): Response<ResponseBody>

    @POST("api/v1/works/{id}/chapters/{idx}/translate")
    suspend fun translateLocalChapter(
        @Path("id") workId: String,
        @Path("idx") chapterIdx: Int,
    ): Response<ResponseBody>

    @POST("api/v1/ao3/works/{id}/translate")
    suspend fun translateAo3Work(
        @Path("id") workId: String,
        @Body body: TranslateWorkRequest = TranslateWorkRequest(),
    ): Response<ResponseBody>

    @POST("api/v1/ao3/works/{id}/chapters/{idx}/translate")
    suspend fun translateAo3Chapter(
        @Path("id") workId: String,
        @Path("idx") chapterIdx: Int,
    ): Response<ResponseBody>

    // Account preferences sync
    @GET("api/v1/prefs")
    suspend fun prefs(): PrefsResponseDto

    @PATCH("api/v1/prefs")
    suspend fun patchPrefs(@Body body: JsonObject): PrefsResponseDto

    // Annotations / highlights CRUD
    @GET("api/v1/works/{id}/annotations")
    suspend fun workAnnotations(@Path("id") workId: String): AnnotationsResponse

    @POST("api/v1/works/{id}/annotations")
    suspend fun createAnnotation(
        @Path("id") workId: String,
        @Body body: CreateAnnotationRequest,
    ): AnnotationEnvelopeResponse

    @PATCH("api/v1/annotations/{id}")
    suspend fun updateAnnotation(
        @Path("id") annotationId: String,
        @Body body: UpdateAnnotationRequest,
    ): Response<Unit>

    @DELETE("api/v1/annotations/{id}")
    suspend fun deleteAnnotation(@Path("id") annotationId: String): Response<Unit>

    // AO3 session management
    @GET("api/v1/ao3/session")
    suspend fun ao3Session(): Ao3SessionResponse

    @DELETE("api/v1/ao3/session")
    suspend fun ao3DeleteSession(): Ao3SessionResponse

    @POST("api/v1/ao3/session/ping")
    suspend fun ao3PingSession(): Ao3SessionPingResponse

    @POST("api/v1/ao3/session/logout")
    suspend fun ao3LogoutSession(): Ao3SessionResponse

    @POST("api/v1/ao3/session/cookies")
    suspend fun ao3ImportCookies(@Body body: Ao3CookieImportRequest): Ao3SessionResponse

    @POST("api/v1/ao3/session/login")
    suspend fun ao3LoginPassword(@Body body: Ao3LoginRequest): Ao3SessionResponse

    // AO3 reader write actions: subscriptions, reading flags, bookmarks, comments
    @POST("api/v1/ao3/works/{id}/subscribe")
    suspend fun ao3Subscribe(
        @Path("id") workId: String,
        @Body body: Ao3SubscribeRequest = Ao3SubscribeRequest(),
    ): Ao3ActionResponse

    @DELETE("api/v1/ao3/works/{id}/subscribe")
    suspend fun ao3Unsubscribe(
        @Path("id") workId: String,
        @Query("subscription_id") subscriptionId: Long? = null,
    ): Ao3ActionResponse

    @POST("api/v1/ao3/works/{id}/mark-for-later")
    suspend fun ao3MarkForLater(@Path("id") workId: String): Ao3ActionResponse

    @DELETE("api/v1/ao3/works/{id}/mark-for-later")
    suspend fun ao3ClearMarkForLater(@Path("id") workId: String): Ao3ActionResponse

    @POST("api/v1/ao3/works/{id}/mark-as-read")
    suspend fun ao3MarkAsRead(@Path("id") workId: String): Ao3ActionResponse

    @POST("api/v1/ao3/works/{id}/bookmark")
    suspend fun ao3CreateBookmark(
        @Path("id") workId: String,
        @Body body: Ao3BookmarkRequest,
    ): Ao3BookmarkMutationResponse

    @PATCH("api/v1/ao3/bookmarks/{id}")
    suspend fun ao3UpdateBookmark(
        @Path("id") bookmarkId: Long,
        @Body body: Ao3BookmarkRequest,
    ): Ao3BookmarkMutationResponse

    @DELETE("api/v1/ao3/bookmarks/{id}")
    suspend fun ao3DeleteBookmark(@Path("id") bookmarkId: Long): Ao3ActionResponse

    @GET("api/v1/ao3/works/{id}/comments")
    suspend fun ao3Comments(
        @Path("id") workId: String,
        @Query("chapter_idx") chapterIdx: Int = 1,
        @Query("refresh") refresh: Int = 0,
    ): Ao3CommentsResponse

    @POST("api/v1/ao3/works/{id}/comments")
    suspend fun ao3PostComment(
        @Path("id") workId: String,
        @Body body: Ao3CommentRequest,
    ): Ao3ActionResponse

    @PATCH("api/v1/ao3/comments/{id}")
    suspend fun ao3UpdateComment(
        @Path("id") commentId: String,
        @Body body: Ao3CommentUpdateRequest,
    ): Ao3ActionResponse

    @DELETE("api/v1/ao3/comments/{id}")
    suspend fun ao3DeleteComment(
        @Path("id") commentId: String,
        @Query("author_login") authorLogin: String? = null,
    ): Ao3ActionResponse

    @GET("api/v1/ao3/lists/{kind}")
    suspend fun ao3LiveList(
        @Path("kind") kind: String,
        @Query("page") page: Int = 1,
        @Query("refresh") refresh: Int = 0,
    ): JsonObject
}
