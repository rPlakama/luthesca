package dev.luthesca.mobile.feature.reader.shared

import android.view.WindowManager
import org.junit.Assert.assertEquals
import org.junit.Test

class ReaderWindowEffectsTest {

    @Test
    fun brightnessOverrideMapsReaderPrefToWindowOverride() {
        // 0 -> follow system (BRIGHTNESS_OVERRIDE_NONE == -1f).
        assertEquals(
            WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE,
            brightnessOverride(0),
            0.0001f,
        )
        // Positive percentage.
        assertEquals(0.5f, brightnessOverride(50), 0.0001f)
        assertEquals(1f, brightnessOverride(100), 0.0001f)
        // Clamped above 100%.
        assertEquals(1f, brightnessOverride(250), 0.0001f)
        // Negative values dim to the minimum 1% override (the Compose Canvas handles deeper dim).
        assertEquals(0.01f, brightnessOverride(-1), 0.0001f)
        assertEquals(0.01f, brightnessOverride(-75), 0.0001f)
    }
}
