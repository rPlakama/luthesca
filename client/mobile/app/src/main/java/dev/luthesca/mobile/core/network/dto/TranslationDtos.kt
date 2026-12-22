package dev.luthesca.mobile.core.network.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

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
    @SerialName("updated_at") val updatedAt: Long? = null,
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
