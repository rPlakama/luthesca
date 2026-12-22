package dev.luthesca.mobile.core.network.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

// ── Account preferences sync (`/api/v1/prefs`) ─────────────────────────────────────────────────

@Serializable
data class PrefsResponseDto(
    val prefs: JsonObject = JsonObject(emptyMap()),
)

// ── Annotations / highlights CRUD (`/api/v1/works/{id}/annotations`, `/api/v1/annotations/{id}`) ──

@Serializable
data class AnnotationDto(
    val id: String = "",
    @SerialName("work_id") val workId: String = "",
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("start_block") val startBlock: Int = 0,
    @SerialName("start_offset") val startOffset: Int = 0,
    @SerialName("end_block") val endBlock: Int = 0,
    @SerialName("end_offset") val endOffset: Int = 0,
    @SerialName("selected_text") val selectedText: String = "",
    @SerialName("note_md") val noteMd: String = "",
    @SerialName("color_slot") val colorSlot: Int = 0,
    @SerialName("created_at") val createdAt: Long = 0,
    @SerialName("updated_at") val updatedAt: Long = 0,
)

@Serializable
data class AnnotationsResponse(
    val annotations: List<AnnotationDto> = emptyList(),
)

@Serializable
data class CreateAnnotationRequest(
    @SerialName("chapter_idx") val chapterIdx: Int = 1,
    @SerialName("start_block") val startBlock: Int = 0,
    @SerialName("start_offset") val startOffset: Int = 0,
    @SerialName("end_block") val endBlock: Int = 0,
    @SerialName("end_offset") val endOffset: Int = 0,
    @SerialName("selected_text") val selectedText: String,
    @SerialName("note_md") val noteMd: String = "",
    @SerialName("color_slot") val colorSlot: Int = 0,
)

@Serializable
data class UpdateAnnotationRequest(
    @SerialName("note_md") val noteMd: String? = null,
    @SerialName("color_slot") val colorSlot: Int? = null,
)

@Serializable
data class AnnotationEnvelopeResponse(
    val annotation: AnnotationDto,
)

// ── Chapter / work read-state helpers (mirror client/web/js/views/read_actions.js) ─────────────

/** Whether a work's progress marks it completely read. */
fun isWorkRead(work: WorkSummaryDto): Boolean = work.progress?.completed == true

/**
 * Whether a chapter is already read given the work's progress object.
 *
 * Matches the Web client: a completed work marks every chapter read; otherwise chapters
 * before the active chapter are read, and the active chapter counts once it is >= 99% done.
 */
fun isChapterRead(progress: ProgressDto?, chapter: ChapterSummaryDto): Boolean {
    if (progress?.completed == true) return true
    val active = progress?.chapterIdx ?: return false
    if (active <= 0) return false
    return chapter.idx < active || (chapter.idx == active && progress.pct >= 0.99)
}

/** Payload for marking a single work completely read (`PUT /api/v1/progress/{work_id}`). */
fun completeProgressRequest(work: WorkSummaryDto): ProgressUpdateRequest {
    val chapterCount = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
    return if (work.isFixedPage) {
        ProgressUpdateRequest(
            chapterIdx = chapterCount,
            pageIdx = (work.pageCount - 1).coerceAtLeast(0),
            pct = 1.0,
            completed = true,
        )
    } else {
        ProgressUpdateRequest(
            chapterIdx = chapterCount,
            pct = 1.0,
            completed = true,
        )
    }
}
