package dev.luthesca.mobile.feature.reader.shared

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * Verifies the zoom-pan-aware edge-pull rules for LTR, RTL (reversed adapter list) and vertical
 * pagers plus the webtoon top/bottom mapping (FEAT-03).
 */
class ChapterEdgeMappingTest {

    private val slop = 12f

    private fun resolve(
        isHorizontal: Boolean,
        primary: Float,
        cross: Float = 0f,
        atStart: Boolean = false,
        atEnd: Boolean = false,
        canPanStart: Boolean = false,
        canPanEnd: Boolean = false,
    ) = ChapterEdgeMapping.resolvePagerPullEdge(
        isHorizontal = isHorizontal,
        totalPrimary = primary,
        totalCross = cross,
        touchSlop = slop,
        atStart = atStart,
        atEnd = atEnd,
        canPanStart = canPanStart,
        canPanEnd = canPanEnd,
    )

    @Test
    fun ltrPagerMapsStartEdgeToPreviousAndEndEdgeToNext() {
        // Finger drags right at the first page -> START edge -> PREVIOUS.
        val startEdge = resolve(isHorizontal = true, primary = 80f, atStart = true)
        assertEquals(PullEdge.START, startEdge)
        assertEquals(ChapterPullDirection.PREV, ChapterEdgeMapping.pagerPullDirection(startEdge!!, isReversed = false))

        // Finger drags left at the last page -> END edge -> NEXT.
        val endEdge = resolve(isHorizontal = true, primary = -80f, atEnd = true)
        assertEquals(PullEdge.END, endEdge)
        assertEquals(ChapterPullDirection.NEXT, ChapterEdgeMapping.pagerPullDirection(endEdge!!, isReversed = false))
    }

    @Test
    fun rtlReversedListMapsStartEdgeToNextAndEndEdgeToPrevious() {
        // In RTL the adapter list is reversed: adapter position 0 is the LAST page of the work.
        // Dragging right at adapter start continues forward through the work (NEXT).
        val startEdge = resolve(isHorizontal = true, primary = 80f, atStart = true)
        assertEquals(PullEdge.START, startEdge)
        assertEquals(ChapterPullDirection.NEXT, ChapterEdgeMapping.pagerPullDirection(startEdge!!, isReversed = true))

        // At adapter end (first page of the work) dragging left goes backward (PREV).
        val endEdge = resolve(isHorizontal = true, primary = -80f, atEnd = true)
        assertEquals(PullEdge.END, endEdge)
        assertEquals(ChapterPullDirection.PREV, ChapterEdgeMapping.pagerPullDirection(endEdge!!, isReversed = true))
    }

    @Test
    fun verticalPagerMapsTopToPreviousAndBottomToNext() {
        val topEdge = resolve(isHorizontal = false, primary = 80f, atStart = true)
        assertEquals(PullEdge.TOP, topEdge)
        assertEquals(ChapterPullDirection.PREV, ChapterEdgeMapping.pagerPullDirection(topEdge!!, isReversed = false))

        val bottomEdge = resolve(isHorizontal = false, primary = -80f, atEnd = true)
        assertEquals(PullEdge.BOTTOM, bottomEdge)
        assertEquals(ChapterPullDirection.NEXT, ChapterEdgeMapping.pagerPullDirection(bottomEdge!!, isReversed = false))
    }

    @Test
    fun zoomPanTakesPrecedenceOverEdgePullInEveryDirection() {
        // Zoomed-in page with pan room toward the drag direction never starts a chapter pull.
        assertNull(resolve(isHorizontal = true, primary = 80f, atStart = true, canPanStart = true))
        assertNull(resolve(isHorizontal = true, primary = -80f, atEnd = true, canPanEnd = true))
        assertNull(resolve(isHorizontal = false, primary = 80f, atStart = true, canPanStart = true))
        assertNull(resolve(isHorizontal = false, primary = -80f, atEnd = true, canPanEnd = true))
        // Fit-width page taller than the viewport: vertical pan room at minimum scale -> no pull.
        assertNull(resolve(isHorizontal = false, primary = 80f, atStart = true, canPanStart = true))
        // Panning only matters for the active edge; pan room on the far side does not block it.
        assertEquals(PullEdge.START, resolve(isHorizontal = true, primary = 80f, atStart = true, canPanStart = false, canPanEnd = true))
    }

    @Test
    fun nonBoundaryShortAndDiagonalDragsDoNotPull() {
        // Not at a boundary -> pager handles the drag normally.
        assertNull(resolve(isHorizontal = true, primary = 80f, atStart = false, atEnd = false))
        assertNull(resolve(isHorizontal = true, primary = -80f, atStart = false, atEnd = false))
        // Wrong direction for the boundary reached.
        assertNull(resolve(isHorizontal = true, primary = -80f, atStart = true))
        assertNull(resolve(isHorizontal = true, primary = 80f, atEnd = true))
        // Below touch slop.
        assertNull(resolve(isHorizontal = true, primary = 8f, atStart = true))
        assertNull(resolve(isHorizontal = true, primary = -12f, atStart = false, atEnd = true))
        // Diagonal drags (scrolling the other axis) are ignored.
        assertNull(resolve(isHorizontal = true, primary = 40f, cross = 60f, atStart = true))
        assertNull(resolve(isHorizontal = false, primary = 40f, cross = 60f, atStart = true))
    }

    @Test
    fun webtoonOnlyPullsFromTopAndBottom() {
        assertEquals(ChapterPullDirection.PREV, ChapterEdgeMapping.webtoonPullDirection(PullEdge.TOP))
        assertEquals(ChapterPullDirection.NEXT, ChapterEdgeMapping.webtoonPullDirection(PullEdge.BOTTOM))
        assertNull(ChapterEdgeMapping.webtoonPullDirection(PullEdge.START))
        assertNull(ChapterEdgeMapping.webtoonPullDirection(PullEdge.END))
    }
}
