package dev.luthesca.mobile.core.network.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

// SSE payloads for `GET /api/v1/events` (mirrors server/crates/luthesca-server/src/server/events.rs).

/** `hello` event payload: sent once on connect. */
@Serializable
data class HelloEventDto(
    val type: String = "hello",
    val version: String = "",
    @SerialName("write_epoch") val writeEpoch: Long = 0,
)

/**
 * `scan` event payload (admin-only; `scanner::ScanProgress` internally tagged by `type`).
 *
 * `type` is one of `scan_started`, `stage_progress`, `files_discovered`, `stat_skipped`,
 * `root_empty_aborted`, `warning`, `scan_completed`, `scan_cancelled`, `scan_failed`.
 */
@Serializable
data class ScanProgressEventDto(
    @SerialName("type") val type: String = "",
    val roots: Int? = null,
    val stage: String? = null,
    val processed: Long? = null,
    val total: Long? = null,
    val count: Long? = null,
    val root: String? = null,
    @SerialName("existing_works") val existingWorks: Long? = null,
    val code: String? = null,
    val message: String? = null,
    val discovered: Long? = null,
    val changed: Long? = null,
    val unchanged: Long? = null,
    @SerialName("non_media") val nonMedia: Long? = null,
    @SerialName("aborted_roots") val abortedRoots: Long? = null,
    @SerialName("duration_ms") val durationMs: Long? = null,
) {
    val isTerminal: Boolean get() = type in TERMINAL_TYPES
    val isFailure: Boolean get() = type == TYPE_FAILED
    val isSuccess: Boolean get() = type == TYPE_COMPLETED
    val isCancelled: Boolean get() = type == TYPE_CANCELLED

    /** Determinate progress fraction for `stage_progress` (null while discovery is unbounded). */
    val fraction: Float?
        get() {
            val total = total ?: return null
            if (total <= 0L) return null
            return ((processed ?: 0L).toFloat() / total.toFloat()).coerceIn(0f, 1f)
        }

    companion object {
        const val TYPE_STARTED = "scan_started"
        const val TYPE_STAGE = "stage_progress"
        const val TYPE_FILES_DISCOVERED = "files_discovered"
        const val TYPE_STAT_SKIPPED = "stat_skipped"
        const val TYPE_ROOT_EMPTY_ABORTED = "root_empty_aborted"
        const val TYPE_WARNING = "warning"
        const val TYPE_COMPLETED = "scan_completed"
        const val TYPE_CANCELLED = "scan_cancelled"
        const val TYPE_FAILED = "scan_failed"
        val TERMINAL_TYPES = setOf(TYPE_COMPLETED, TYPE_CANCELLED, TYPE_FAILED)
    }
}

/** `checkpoint` event payload (WAL checkpoint completed). */
@Serializable
data class CheckpointEventDto(
    val type: String = "checkpoint",
    val database: String = "",
    val mode: String = "",
    val busy: Int = 0,
    @SerialName("log_frames") val logFrames: Long = 0,
    @SerialName("checkpointed_frames") val checkpointedFrames: Long = 0,
    @SerialName("wal_bytes") val walBytes: Long = 0,
    @SerialName("unix_ms") val unixMs: Long = 0,
)

/** `shutdown` event payload (server is stopping). */
@Serializable
data class ShutdownEventDto(
    val type: String = "shutdown",
    val reason: String = "",
)

/** `external_config_changed` event payload (AO3 feature flags). */
@Serializable
data class ExternalConfigChangedEventDto(
    val type: String = "external_config_changed",
    val features: ClientFeaturesDto? = null,
)
