package dev.luthesca.mobile.core.network.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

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
    val source: String? = null,
)

@Serializable
data class Ao3KnownTagDto(
    val kind: String = "tag",
    val name: String = "",
    val canonical: Boolean = false,
    @SerialName("canonical_name") val canonicalName: String? = null,
    @SerialName("work_count") val workCount: Long? = null,
    @SerialName("use_count") val useCount: Long = 1,
    val source: String = "",
    @SerialName("last_seen_at") val lastSeenAt: Long = 0,
)

@Serializable
data class Ao3KnownTagsResponse(
    val tags: List<Ao3KnownTagDto> = emptyList(),
    val total: Int = 0,
    val counts: Map<String, Int> = emptyMap(),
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
    @SerialName("bookmark_id") val bookmarkId: Long? = null,
    val bookmark: Ao3BookmarkDto? = null,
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

// ── AO3 reader write actions (social / bookmarks / comments / session) ─────────────────────────

/** Local AO3 bookmark summary as exposed by `user_state.bookmark` and bookmark write responses. */
@Serializable
data class Ao3BookmarkDto(
    val id: Long? = null,
    val notes: String = "",
    /** Comma-separated tags as stored by the server (matching AO3's text input). */
    val tags: String = "",
    @SerialName("private") val isPrivate: Boolean = false,
    val rec: Boolean = false,
) {
    val tagList: List<String>
        get() = tags.split(',').map { it.trim() }.filter { it.isNotEmpty() }
}

/** Body for `POST /api/v1/ao3/works/{id}/bookmark` and `PATCH /api/v1/ao3/bookmarks/{id}`. */
@Serializable
data class Ao3BookmarkRequest(
    @SerialName("pseud_id") val pseudId: Long? = null,
    val notes: String = "",
    val tags: List<String> = emptyList(),
    @SerialName("private") val isPrivate: Boolean = false,
    val rec: Boolean = false,
    val collections: String = "",
)

@Serializable
data class Ao3BookmarkMutationResponse(
    val ok: Boolean = true,
    @SerialName("bookmark_id") val bookmarkId: Long? = null,
    val bookmark: Ao3BookmarkDto? = null,
)

@Serializable
data class Ao3CommentDto(
    val seq: Long = 0,
    @SerialName("comment_id") val commentId: String = "",
    @SerialName("parent_id") val parentId: String? = null,
    val depth: Int = 0,
    val author: String? = null,
    @SerialName("author_login") val authorLogin: String? = null,
    @SerialName("posted_at") val postedAt: String? = null,
    @SerialName("edited_at") val editedAt: String? = null,
    @SerialName("body_html") val bodyHtml: String = "",
)

@Serializable
data class Ao3CommentsResponse(
    val comments: List<Ao3CommentDto> = emptyList(),
    val total: Long? = null,
    @SerialName("has_more") val hasMore: Boolean = false,
)

/** Body for `POST /api/v1/ao3/works/{id}/comments` (top-level or reply when [parentId] is set). */
@Serializable
data class Ao3CommentRequest(
    val body: String,
    @SerialName("pseud_id") val pseudId: Long? = null,
    @SerialName("parent_id") val parentId: String? = null,
)

/** Body for `PATCH /api/v1/ao3/comments/{id}`. */
@Serializable
data class Ao3CommentUpdateRequest(
    val body: String,
    @SerialName("author_login") val authorLogin: String? = null,
    @SerialName("has_replies") val hasReplies: Boolean = false,
)

/** Generic `outcome` payload for AO3 write actions (subscribe/kudos/comment). */
@Serializable
data class Ao3WriteOutcomeDto(
    @SerialName("item_id") val itemId: Long? = null,
    @SerialName("comment_id") val commentId: Long? = null,
    val already: Boolean = false,
    val message: String? = null,
)

/** Envelope for `POST /subscribe`, `DELETE /subscribe`, `POST /kudos`, and comment writes. */
@Serializable
data class Ao3ActionResponse(
    val ok: Boolean = true,
    val outcome: Ao3WriteOutcomeDto? = null,
    val message: String? = null,
    @SerialName("marked_for_later") val markedForLater: Boolean? = null,
)

/** Optional body for `POST /api/v1/ao3/works/{id}/subscribe`. */
@Serializable
data class Ao3SubscribeRequest(
    val kind: String? = null,
    val title: String? = null,
)

@Serializable
data class Ao3PseudDto(
    val id: Long = 0,
    val name: String = "",
)

/** `session` payload for `/api/v1/ao3/session*` (never contains cookies or tokens). */
@Serializable
data class Ao3SessionStatusDto(
    @SerialName("account_id") val accountId: Long = 0,
    @SerialName("ao3_username") val ao3Username: String? = null,
    val state: String = STATE_LOGGED_OUT,
    val pseuds: List<Ao3PseudDto> = emptyList(),
    @SerialName("updated_at") val updatedAt: Long? = null,
    @SerialName("verified_at") val verifiedAt: Long? = null,
    @SerialName("has_stored_credentials") val hasStoredCredentials: Boolean = false,
) {
    val isActive: Boolean get() = state == STATE_ACTIVE
    val isUsable: Boolean get() = isActive

    companion object {
        const val STATE_ACTIVE = "active"
        const val STATE_IMPORTED = "imported"
        const val STATE_LOGGED_OUT = "logged-out"
        const val STATE_SESSION_INCOMPLETE = "session-incomplete"
        const val STATE_BLOCKED = "blocked"
    }
}

@Serializable
data class Ao3SessionResponse(
    val session: Ao3SessionStatusDto = Ao3SessionStatusDto(),
)

@Serializable
data class Ao3SessionPingDto(
    val ok: Boolean = false,
    @SerialName("ao3_username") val ao3Username: String? = null,
    val state: String = Ao3SessionStatusDto.STATE_LOGGED_OUT,
    @SerialName("status_code") val statusCode: Int? = null,
    @SerialName("latency_ms") val latencyMs: Long = 0,
    val message: String = "",
    @SerialName("verified_at") val verifiedAt: Long? = null,
)

@Serializable
data class Ao3SessionPingResponse(
    val ping: Ao3SessionPingDto? = null,
    val session: Ao3SessionStatusDto? = null,
)

/** Body for `POST /api/v1/ao3/session/cookies`. */
@Serializable
data class Ao3CookieImportRequest(
    val cookies: String,
    @SerialName("username_hint") val usernameHint: String? = null,
)

/** Body for `POST /api/v1/ao3/session/login`. */
@Serializable
data class Ao3LoginRequest(
    val username: String,
    val password: String,
)
