package dev.luthesca.mobile.feature.ao3

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class Ao3SummaryTest {

    @Test
    fun stripsHtmlTagsAndCollapsesWhitespace() {
        val html = "<p>Hello <b>world</b> &amp; friends.</p><p>Second   line</p>"
        assertEquals("Hello world & friends. Second line", parseAo3SummaryText(html))
    }

    @Test
    fun dropsScriptsAndStyles() {
        val html = "<p>Safe</p><script>alert('x')</script><style>body{color:red}</style>"
        val text = parseAo3SummaryText(html).orEmpty()
        assertTrue(text.contains("Safe"))
        assertFalse(text.contains("alert"))
        assertFalse(text.contains("color:red"))
    }

    @Test
    fun returnsNullForMissingBlankOrTagOnlyInput() {
        assertNull(parseAo3SummaryText(null))
        assertNull(parseAo3SummaryText("   "))
        assertNull(parseAo3SummaryText("<p> </p>"))
    }
}
