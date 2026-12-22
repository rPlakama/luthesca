package dev.luthesca.mobile.feature.reader.shared

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.max
import kotlin.math.min

/**
 * Physical screen edge from which the Material You 3 stretchy chapter arrow phases in.
 */
@Immutable
enum class PullEdge {
    START,
    END,
    TOP,
    BOTTOM,
    ;

    val isHorizontal: Boolean
        get() = this == START || this == END
}

@Immutable
enum class ChapterPullDirection {
    PREV,
    NEXT,
}

@Immutable
enum class PullPhase {
    IDLE,
    PULLING,
    ARMED,
    COMMITTING,
    CANCELLING,
}

/**
 * Describes what lies beyond an edge boundary.
 * When [isAvailable] is false, the overlay renders a higher-resistance muted pill
 * (e.g. "Start" or "Finished") that never arms or triggers navigation.
 */
@Immutable
data class ChapterPullTarget(
    val label: String,
    val isAvailable: Boolean,
)

/**
 * Pure-Kotlin snapshot of the stretchy edge-pull kinematics, shared across Novel, AO3,
 * and Manga readers and directly unit-testable without Android dependencies.
 */
@Immutable
data class ChapterEdgePullSnapshot(
    val edge: PullEdge? = null,
    val direction: ChapterPullDirection? = null,
    val target: ChapterPullTarget? = null,
    val rawPullPx: Float = 0f,
    val progress: Float = 0f,
    val easedOffsetPx: Float = 0f,
    val phase: PullPhase = PullPhase.IDLE,
    val armedTickCount: Int = 0,
) {
    val isActive: Boolean
        get() = phase != PullPhase.IDLE && edge != null

    val isArmed: Boolean
        get() = phase == PullPhase.ARMED && target?.isAvailable == true

    val isMutedBoundary: Boolean
        get() = target?.isAvailable == false

    /** Smooth phase-in opacity after the micro-drag deadzone (`0.12..0.48`). */
    val phaseInAlpha: Float
        get() = ((progress - DEADZONE_PROGRESS) / (PHASE_IN_END_PROGRESS - DEADZONE_PROGRESS))
            .coerceIn(0f, 1f)

    /** Label reveal curve past ~48% pull so the pill begins icon-first like Android predictive back. */
    val labelProgress: Float
        get() = ((progress - LABEL_REVEAL_START) / (LABEL_REVEAL_END - LABEL_REVEAL_START))
            .coerceIn(0f, 1f)

    /**
     * Elastic stretch along the pull axis: elongates up to ~1.34x while charging,
     * then relaxes slightly toward ~1.06x when locked into [PullPhase.ARMED] for a tactile detent.
     */
    val stretchFactor: Float
        get() {
            if (isMutedBoundary) {
                return 1f + min(progress, MUTED_MAX_PROGRESS) * 0.14f
            }
            return if (isArmed) {
                1.06f + ((progress - 1f).coerceAtLeast(0f) * 0.16f)
            } else {
                1f + (progress.coerceIn(0f, 1f) * 0.34f)
            }
        }

    companion object {
        const val DEADZONE_PROGRESS = 0.12f
        const val PHASE_IN_END_PROGRESS = 0.48f
        const val LABEL_REVEAL_START = 0.48f
        const val LABEL_REVEAL_END = 0.78f
        const val ARM_THRESHOLD = 1.0f
        const val DISARM_HYSTERESIS = 0.85f
        const val MAX_PROGRESS = 1.35f
        const val MUTED_MAX_PROGRESS = 0.62f
        const val MUTED_RESISTANCE = 2.35f
    }
}

/**
 * Pure-Kotlin state machine + rubber-band transfer function matching Web's `reader_edge_pull.js` 1:1.
 */
class ChapterEdgePullEngine(
    private val thresholdPx: Float,
    private val maxOffsetPx: Float,
) {
    var snapshot: ChapterEdgePullSnapshot = ChapterEdgePullSnapshot()
        private set

    fun onDragDelta(
        edge: PullEdge,
        direction: ChapterPullDirection,
        target: ChapterPullTarget,
        deltaPx: Float,
    ): Boolean {
        val current = snapshot
        if (current.phase == PullPhase.COMMITTING) return false

        // Only allow one active edge at a time; ignore opposing edge starts until reset.
        if (current.isActive && current.phase != PullPhase.CANCELLING && current.edge != edge) {
            return false
        }

        val baseRaw = if (current.edge == edge && current.phase != PullPhase.CANCELLING) {
            current.rawPullPx
        } else {
            0f
        }

        val effectiveDelta = if (target.isAvailable) {
            deltaPx
        } else {
            deltaPx / ChapterEdgePullSnapshot.MUTED_RESISTANCE
        }

        val nextRaw = max(0f, baseRaw + effectiveDelta)
        if (nextRaw <= 0.001f) {
            if (current.isActive && current.edge == edge) {
                snapshot = ChapterEdgePullSnapshot(armedTickCount = current.armedTickCount)
                return true
            }
            return false
        }

        val safeThreshold = max(1f, thresholdPx)
        val progressCap = if (target.isAvailable) {
            ChapterEdgePullSnapshot.MAX_PROGRESS
        } else {
            ChapterEdgePullSnapshot.MUTED_MAX_PROGRESS
        }
        val progress = min(progressCap, nextRaw / safeThreshold)

        // Rubber-band curve: maxOffset * (1 - exp(-raw / stiffness))
        val stiffness = safeThreshold * 1.15f
        val offsetCap = if (target.isAvailable) maxOffsetPx else maxOffsetPx * 0.45f
        val easedOffset = offsetCap * (1f - exp((-nextRaw / stiffness).toDouble()).toFloat())

        val wasArmed = current.phase == PullPhase.ARMED && current.edge == edge
        val nextArmed = when {
            !target.isAvailable -> false
            wasArmed -> progress >= ChapterEdgePullSnapshot.DISARM_HYSTERESIS
            else -> progress >= ChapterEdgePullSnapshot.ARM_THRESHOLD
        }
        val nextPhase = if (nextArmed) PullPhase.ARMED else PullPhase.PULLING
        val nextTicks = if (nextArmed && !wasArmed) {
            current.armedTickCount + 1
        } else {
            current.armedTickCount
        }

        snapshot = ChapterEdgePullSnapshot(
            edge = edge,
            direction = direction,
            target = target,
            rawPullPx = nextRaw,
            progress = progress,
            easedOffsetPx = easedOffset,
            phase = nextPhase,
            armedTickCount = nextTicks,
        )
        return true
    }

    /**
     * Finalizes a gesture on pointer up / fling. Returns the committed [ChapterPullDirection]
     * if the pull was armed on an available target, otherwise transitions to [PullPhase.CANCELLING].
     */
    fun onRelease(): ChapterPullDirection? {
        val current = snapshot
        if (!current.isActive) return null
        if (current.isArmed && current.direction != null) {
            snapshot = current.copy(phase = PullPhase.COMMITTING)
            return current.direction
        }
        snapshot = current.copy(phase = PullPhase.CANCELLING)
        return null
    }

    fun onCancel() {
        val current = snapshot
        if (!current.isActive) return
        snapshot = current.copy(phase = PullPhase.CANCELLING)
    }

    fun finishAnimation() {
        snapshot = ChapterEdgePullSnapshot(armedTickCount = snapshot.armedTickCount)
    }

    fun reset() {
        snapshot = ChapterEdgePullSnapshot(armedTickCount = snapshot.armedTickCount)
    }
}

/**
 * Compose-observable holder wrapping [ChapterEdgePullEngine] with `@Stable` primitive state
 * so pulling only invalidates the lightweight overlay draw/graphicsLayer scope.
 */
@Stable
class ChapterEdgePullState(
    thresholdPx: Float,
    maxOffsetPx: Float,
) {
    private val engine = ChapterEdgePullEngine(
        thresholdPx = thresholdPx,
        maxOffsetPx = maxOffsetPx,
    )

    var snapshot by mutableStateOf(engine.snapshot)
        private set

    val isPulling: Boolean
        get() = snapshot.phase == PullPhase.PULLING || snapshot.phase == PullPhase.ARMED

    val activeEdge: PullEdge?
        get() = snapshot.edge

    fun onDragDelta(
        edge: PullEdge,
        direction: ChapterPullDirection,
        target: ChapterPullTarget,
        deltaPx: Float,
    ): Boolean {
        val consumed = engine.onDragDelta(edge, direction, target, deltaPx)
        snapshot = engine.snapshot
        return consumed
    }

    fun onRelease(): ChapterPullDirection? {
        val committed = engine.onRelease()
        snapshot = engine.snapshot
        return committed
    }

    fun onCancel() {
        engine.onCancel()
        snapshot = engine.snapshot
    }

    fun finishAnimation() {
        engine.finishAnimation()
        snapshot = engine.snapshot
    }

    fun reset() {
        engine.reset()
        snapshot = engine.snapshot
    }
}

@Composable
fun rememberChapterEdgePullState(): ChapterEdgePullState {
    val density = LocalDensity.current
    val thresholdPx = with(density) { 92.dp.toPx() }
    val maxOffsetPx = with(density) { 74.dp.toPx() }
    return remember(thresholdPx, maxOffsetPx) {
        ChapterEdgePullState(thresholdPx = thresholdPx, maxOffsetPx = maxOffsetPx)
    }
}

/**
 * Formats a concise label for the expanding M3 stretchy pill (keeps width compact on narrow phones).
 */
fun compactPullLabel(
    chapterIdx: Int? = null,
    title: String? = null,
    fallback: String,
    maxChars: Int = 20,
): String {
    val cleanTitle = title?.trim().orEmpty()
    if (chapterIdx != null && chapterIdx >= 1) {
        return "Ch. $chapterIdx"
    }
    if (cleanTitle.isNotEmpty()) {
        return if (cleanTitle.length <= maxChars) {
            cleanTitle
        } else {
            cleanTitle.take(maxChars - 1).trimEnd() + "…"
        }
    }
    return fallback
}

/**
 * Blank-chapter skipping matching Web's `reader_novel_config.js` (`adjacentReadableChapter`):
 * only skips `wordCount == 0` front/back matter when at least one chapter reports positive words.
 */
fun resolveReadableNeighborChapter(
    chapters: List<ChapterSummaryDto>,
    currentIdx: Int,
    delta: Int,
): ChapterSummaryDto? {
    if (chapters.isEmpty() || delta == 0) return null
    val hasWordEvidence = chapters.any { it.wordCount > 0 }
    val currentPos = chapters.indexOfFirst { it.idx == currentIdx }
        .takeIf { it >= 0 }
        ?: (currentIdx - 1).coerceIn(0, chapters.lastIndex)
    val step = if (delta < 0) -1 else 1
    var cursor = currentPos + step
    while (cursor in chapters.indices) {
        val candidate = chapters[cursor]
        if (!hasWordEvidence || candidate.wordCount > 0) {
            return candidate
        }
        cursor += step
    }
    return null
}

/**
 * Resolves the first or last readable chapter in a work (used when seamlessly chaining
 * into a neighbor volume forward or backward).
 */
fun resolveEdgeReadableChapter(
    chapters: List<ChapterSummaryDto>,
    fromEnd: Boolean,
): Int {
    if (chapters.isEmpty()) return 1
    val hasWordEvidence = chapters.any { it.wordCount > 0 }
    val seq = if (fromEnd) chapters.asReversed() else chapters
    val match = if (hasWordEvidence) seq.firstOrNull { it.wordCount > 0 } else seq.firstOrNull()
    return (match ?: seq.first()).idx.coerceAtLeast(1)
}

/** Helper to check whether a touch drag vector is predominantly aligned with the pull axis. */
fun isAxisAligned(primaryDelta: Float, crossDelta: Float): Boolean =
    abs(primaryDelta) >= abs(crossDelta) * 1.15f
