package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NovelBlockHitTesterTest {

    @Test
    fun resolvesPointToContainingBlock() {
        val tester = NovelBlockHitTester()
        tester.update(10, Rect(0f, 0f, 100f, 50f))
        tester.update(20, Rect(0f, 50f, 100f, 100f))

        assertEquals(10, tester.findBlockAt(Offset(50f, 25f)))
        assertEquals(20, tester.findBlockAt(Offset(10f, 75f)))
        assertNull(tester.findBlockAt(Offset(200f, 10f)))
        assertNull(tester.findBlockAt(Offset(50f, 150f)))
    }

    @Test
    fun smallestContainingRectWinsForOverlappingSlices() {
        val tester = NovelBlockHitTester()
        tester.update(1, Rect(0f, 0f, 100f, 100f))
        tester.update(2, Rect(20f, 20f, 40f, 40f))
        assertEquals(2, tester.findBlockAt(Offset(30f, 30f)))
        assertEquals(1, tester.findBlockAt(Offset(80f, 80f)))
    }

    @Test
    fun removeOnlyDropsMatchingBounds() {
        val tester = NovelBlockHitTester()
        val first = Rect(0f, 0f, 100f, 50f)
        val replaced = Rect(0f, 60f, 100f, 90f)
        tester.update(7, first)
        tester.update(7, replaced)
        // Stale disposal of the old slice must not remove the replaced layout.
        tester.remove(7, first)
        assertEquals(1, tester.blockCount())
        assertEquals(7, tester.findBlockAt(Offset(10f, 70f)))
        tester.remove(7, replaced)
        assertEquals(0, tester.blockCount())
        assertNull(tester.findBlockAt(Offset(10f, 70f)))

        tester.update(8, replaced)
        tester.clear()
        assertEquals(0, tester.blockCount())
    }

    @Test
    fun zeroSizedRectsAreIgnored() {
        val tester = NovelBlockHitTester()
        tester.update(3, Rect(10f, 10f, 10f, 40f))
        assertNull(tester.findBlockAt(Offset(10f, 20f)))
    }
}
