package dev.luthesca.mobile.feature.reader.shared

import kotlin.math.abs

/**
 * Pure mapping between physical touch edges, reading direction and chapter-pull intent, shared by
 * the Manga pager (LTR / RTL reversed list / vertical paged) and the Webtoon / continuous-vertical
 * viewer. Keeping it pure makes the zoom-pan-aware RTL and vertical edge rules unit-testable.
 */
object ChapterEdgeMapping {

    /**
     * Pager edge → chapter direction.
     *
     * The pager stores items in reading order; for RTL the adapter list is reversed, so adapter
     * position 0 is the *last* page of the work and dragging toward the START edge (finger right)
     * means "forward" in reading order, while dragging toward the END edge at adapter end means
     * "backward". Vertical paging keeps natural order: TOP = previous, BOTTOM = next.
     */
    fun pagerPullDirection(edge: PullEdge, isReversed: Boolean): ChapterPullDirection = when (edge) {
        PullEdge.START -> if (isReversed) ChapterPullDirection.NEXT else ChapterPullDirection.PREV
        PullEdge.END -> if (isReversed) ChapterPullDirection.PREV else ChapterPullDirection.NEXT
        PullEdge.TOP -> ChapterPullDirection.PREV
        PullEdge.BOTTOM -> ChapterPullDirection.NEXT
    }

    /** Webtoon / continuous-vertical only pulls from TOP (previous) or BOTTOM (next). */
    fun webtoonPullDirection(edge: PullEdge): ChapterPullDirection? = when (edge) {
        PullEdge.TOP -> ChapterPullDirection.PREV
        PullEdge.BOTTOM -> ChapterPullDirection.NEXT
        PullEdge.START, PullEdge.END -> null
    }

    /**
     * Decides whether a pager drag at the current item should become a stretchy edge pull.
     *
     * Returns the physical edge when:
     * - the drag is axis-aligned and past [touchSlop];
     * - the pager is at the corresponding boundary item;
     * - the active page cannot pan in that direction (zoom-pan-aware: a zoomed page or a fit-width
     *   page taller than the viewport keeps panning first).
     * Otherwise returns `null` so the pager handles the gesture normally.
     */
    fun resolvePagerPullEdge(
        isHorizontal: Boolean,
        totalPrimary: Float,
        totalCross: Float,
        touchSlop: Float,
        atStart: Boolean,
        atEnd: Boolean,
        canPanStart: Boolean,
        canPanEnd: Boolean,
    ): PullEdge? {
        if (abs(totalPrimary) <= touchSlop) return null
        if (!isAxisAligned(totalPrimary, totalCross)) return null
        val startEdge = if (isHorizontal) PullEdge.START else PullEdge.TOP
        val endEdge = if (isHorizontal) PullEdge.END else PullEdge.BOTTOM
        return when {
            totalPrimary > 0f && atStart && !canPanStart -> startEdge
            totalPrimary < 0f && atEnd && !canPanEnd -> endEdge
            else -> null
        }
    }
}
