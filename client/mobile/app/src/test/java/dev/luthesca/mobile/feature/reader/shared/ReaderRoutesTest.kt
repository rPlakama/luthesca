package dev.luthesca.mobile.feature.reader.shared

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReaderRoutesTest {

    @Test
    fun parseInitialPageAcceptsNumericLastAndLegacyNegative() {
        assertEquals(0, ReaderRoutes.parseInitialPage(null))
        assertEquals(0, ReaderRoutes.parseInitialPage(""))
        assertEquals(0, ReaderRoutes.parseInitialPage("   "))
        assertEquals(0, ReaderRoutes.parseInitialPage("0"))
        assertEquals(7, ReaderRoutes.parseInitialPage("7"))
        assertEquals(7, ReaderRoutes.parseInitialPage("  7  "))
        // FEAT-03: literal `?page=last` (plus legacy `-1`) lands on the final page.
        assertEquals(-1, ReaderRoutes.parseInitialPage("last"))
        assertEquals(-1, ReaderRoutes.parseInitialPage("LAST"))
        assertEquals(-1, ReaderRoutes.parseInitialPage(" last "))
        assertEquals(-1, ReaderRoutes.parseInitialPage("-1"))
        assertEquals(-1, ReaderRoutes.parseInitialPage("-42"))
        // Malformed values fail safe to the first page.
        assertEquals(0, ReaderRoutes.parseInitialPage("abc"))
        assertEquals(0, ReaderRoutes.parseInitialPage("1.5"))
    }

    @Test
    fun parseFromEndOnlyAcceptsEndToken() {
        assertTrue(ReaderRoutes.parseFromEnd("end"))
        assertTrue(ReaderRoutes.parseFromEnd("END"))
        assertTrue(ReaderRoutes.parseFromEnd("  end  "))
        assertFalse(ReaderRoutes.parseFromEnd(null))
        assertFalse(ReaderRoutes.parseFromEnd(""))
        assertFalse(ReaderRoutes.parseFromEnd("start"))
        assertFalse(ReaderRoutes.parseFromEnd("ending"))
        assertFalse(ReaderRoutes.parseFromEnd("end=1"))
    }

    @Test
    fun handoffParametersRoundTripThroughParsers() {
        assertEquals("last", ReaderRoutes.pageParam(fromEnd = true))
        assertEquals("0", ReaderRoutes.pageParam(fromEnd = false))
        assertEquals(-1, ReaderRoutes.parseInitialPage(ReaderRoutes.pageParam(fromEnd = true)))
        assertEquals(0, ReaderRoutes.parseInitialPage(ReaderRoutes.pageParam(fromEnd = false)))

        assertEquals("end", ReaderRoutes.posParam(fromEnd = true))
        assertEquals("start", ReaderRoutes.posParam(fromEnd = false))
        assertTrue(ReaderRoutes.parseFromEnd(ReaderRoutes.posParam(fromEnd = true)))
        assertFalse(ReaderRoutes.parseFromEnd(ReaderRoutes.posParam(fromEnd = false)))
    }

    @Test
    fun routePatternsMatchTheNavHostDeclarations() {
        assertEquals("reader/manga/{workId}?page={page}", ReaderRoutes.MANGA_ROUTE)
        assertEquals(
            "reader/novel/{workId}?chapter={chapter}&original={original}&pos={pos}",
            ReaderRoutes.NOVEL_ROUTE,
        )
        assertEquals("reader/ao3/{workId}?chapter={chapter}&original={original}", ReaderRoutes.AO3_ROUTE)
    }
}
