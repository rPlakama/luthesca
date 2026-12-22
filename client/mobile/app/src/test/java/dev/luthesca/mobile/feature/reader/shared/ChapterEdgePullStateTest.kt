package dev.luthesca.mobile.feature.reader.shared

import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChapterEdgePullStateTest {

    private val availableNext = ChapterPullTarget(label = "Ch. 2", isAvailable = true)
    private val mutedEnd = ChapterPullTarget(label = "Finished", isAvailable = false)

    @Test
    fun armsAtThresholdAndUsesHysteresisBeforeDisarming() {
        val engine = ChapterEdgePullEngine(thresholdPx = 100f, maxOffsetPx = 80f)

        // Small micro-drag stays in deadzone with alpha 0.
        assertTrue(engine.onDragDelta(PullEdge.END, ChapterPullDirection.NEXT, availableNext, 10f))
        assertEquals(PullPhase.PULLING, engine.snapshot.phase)
        assertEquals(0f, engine.snapshot.phaseInAlpha, 0.001f)
        assertFalse(engine.snapshot.isArmed)

        // Crossing 100px arms and increments armedTickCount once.
        assertTrue(engine.onDragDelta(PullEdge.END, ChapterPullDirection.NEXT, availableNext, 95f))
        assertEquals(PullPhase.ARMED, engine.snapshot.phase)
        assertTrue(engine.snapshot.isArmed)
        assertEquals(1, engine.snapshot.armedTickCount)

        // Pulling back slightly to 0.90 stays armed (hysteresis is 0.85).
        assertTrue(engine.onDragDelta(PullEdge.END, ChapterPullDirection.NEXT, availableNext, -15f))
        assertEquals(PullPhase.ARMED, engine.snapshot.phase)
        assertEquals(1, engine.snapshot.armedTickCount)

        // Pulling back below 0.85 disarms cleanly.
        assertTrue(engine.onDragDelta(PullEdge.END, ChapterPullDirection.NEXT, availableNext, -12f))
        assertEquals(PullPhase.PULLING, engine.snapshot.phase)
        assertFalse(engine.snapshot.isArmed)

        // Releasing while disarmed cancels instead of committing.
        assertNull(engine.onRelease())
        assertEquals(PullPhase.CANCELLING, engine.snapshot.phase)
    }

    @Test
    fun commitsWhenReleasedWhileArmed() {
        val engine = ChapterEdgePullEngine(thresholdPx = 100f, maxOffsetPx = 80f)
        engine.onDragDelta(PullEdge.START, ChapterPullDirection.PREV, ChapterPullTarget("Ch. 1", true), 110f)
        assertTrue(engine.snapshot.isArmed)
        assertEquals(ChapterPullDirection.PREV, engine.onRelease())
        assertEquals(PullPhase.COMMITTING, engine.snapshot.phase)
    }

    @Test
    fun mutedBoundaryNeverArmsOrCommits() {
        val engine = ChapterEdgePullEngine(thresholdPx = 100f, maxOffsetPx = 80f)
        engine.onDragDelta(PullEdge.END, ChapterPullDirection.NEXT, mutedEnd, 400f)
        assertFalse(engine.snapshot.isArmed)
        assertTrue(engine.snapshot.isMutedBoundary)
        assertEquals(ChapterEdgePullSnapshot.MUTED_MAX_PROGRESS, engine.snapshot.progress, 0.001f)
        assertEquals(0, engine.snapshot.armedTickCount)
        assertNull(engine.onRelease())
        assertEquals(PullPhase.CANCELLING, engine.snapshot.phase)
    }

    @Test
    fun resolveReadableNeighborChapterSkipsBlankFrontAndBackMatter() {
        val chapters = listOf(
            ChapterSummaryDto(idx = 1, title = "Cover", wordCount = 0),
            ChapterSummaryDto(idx = 2, title = "Chapter 1", wordCount = 1200),
            ChapterSummaryDto(idx = 3, title = "Illustration", wordCount = 0),
            ChapterSummaryDto(idx = 4, title = "Chapter 2", wordCount = 1500),
            ChapterSummaryDto(idx = 5, title = "Colophon", wordCount = 0),
        )
        assertEquals(4, resolveReadableNeighborChapter(chapters, 2, +1)?.idx)
        assertNull(resolveReadableNeighborChapter(chapters, 2, -1))
        assertEquals(2, resolveReadableNeighborChapter(chapters, 4, -1)?.idx)
        assertNull(resolveReadableNeighborChapter(chapters, 4, +1))
        assertEquals(2, resolveEdgeReadableChapter(chapters, fromEnd = false))
        assertEquals(4, resolveEdgeReadableChapter(chapters, fromEnd = true))
    }

    @Test
    fun compactPullLabelTruncatesLongTitlesCleanly() {
        assertEquals("Ch. 7", compactPullLabel(chapterIdx = 7, title = "Very Long Chapter Name", fallback = "Next"))
        assertEquals(
            "Volume 12: A Very L…",
            compactPullLabel(chapterIdx = null, title = "Volume 12: A Very Long Light Novel Title", fallback = "Next", maxChars = 20),
        )
    }
}
