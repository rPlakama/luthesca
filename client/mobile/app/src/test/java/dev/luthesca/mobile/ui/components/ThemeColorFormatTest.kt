package dev.luthesca.mobile.ui.components

import org.junit.Assert.assertEquals
import org.junit.Test

class ThemeColorFormatTest {

    @Test
    fun formatsArgbAsUppercaseSixDigitHex() {
        assertEquals("#FF6B9D", formatHexRgb(0xFFFF6B9DL))
        assertEquals("#6750A4", formatHexRgb(0xFF6750A4L))
        assertEquals("#000000", formatHexRgb(0xFF000000L))
        assertEquals("#FFFFFF", formatHexRgb(0xFFFFFFFFL))
    }
}
