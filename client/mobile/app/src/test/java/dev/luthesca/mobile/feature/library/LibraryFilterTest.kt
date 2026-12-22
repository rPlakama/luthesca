package dev.luthesca.mobile.feature.library

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LibraryFilterTest {

    @Test
    fun switchingWorksToSeriesResetsWorksOnlySortAndClearsStatus() {
        val filter = LibraryFilter(tab = LibraryTab.WORKS, sort = "added", status = "reading")
        val next = normalizeFilterForTab(filter, LibraryTab.SERIES)
        assertEquals(LibraryTab.SERIES, next.tab)
        assertEquals("updated", next.sort)
        assertNull(next.status)
    }

    @Test
    fun switchingWorksToSeriesKeepsSharedSort() {
        val filter = LibraryFilter(tab = LibraryTab.WORKS, sort = "title", status = "completed")
        val next = normalizeFilterForTab(filter, LibraryTab.SERIES)
        assertEquals("title", next.sort)
        assertNull(next.status)
    }

    @Test
    fun switchingSeriesToWorksKeepsSort() {
        val filter = LibraryFilter(tab = LibraryTab.SERIES, sort = "title")
        val next = normalizeFilterForTab(filter, LibraryTab.WORKS)
        assertEquals(LibraryTab.WORKS, next.tab)
        assertEquals("title", next.sort)
        assertNull(next.status)
    }

    @Test
    fun unknownSortFallsBackToUpdated() {
        val next = normalizeFilterForTab(
            LibraryFilter(tab = LibraryTab.WORKS, sort = "not-a-sort"),
            LibraryTab.WORKS,
        )
        assertEquals("updated", next.sort)
    }

    @Test
    fun worksToSeriesToWorksDoesNotResurrectClearedStatus() {
        val cleared = normalizeFilterForTab(
            LibraryFilter(tab = LibraryTab.WORKS, sort = "series", status = "unread"),
            LibraryTab.SERIES,
        )
        val back = normalizeFilterForTab(cleared, LibraryTab.WORKS)
        assertEquals("updated", back.sort)
        assertNull(back.status)
    }
}
