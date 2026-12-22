package dev.luthesca.mobile.feature.reader.shared

import androidx.compose.ui.input.key.Key
import org.junit.Assert.assertEquals
import org.junit.Test

class ReaderKeyHandlingTest {

    @Test
    fun volumeKeysPageOnlyWhileHudCollapsedAndEnabled() {
        assertEquals(
            ReaderKeyAction.FORWARD,
            resolveReaderKeyAction(Key.VolumeDown, volumeKeysEnabled = true, hudVisible = false),
        )
        assertEquals(
            ReaderKeyAction.BACKWARD,
            resolveReaderKeyAction(Key.VolumeUp, volumeKeysEnabled = true, hudVisible = false),
        )
        // HUD open -> volume keys ignored (Mihon parity, avoids paging while scrubbing HUD).
        assertEquals(
            ReaderKeyAction.NONE,
            resolveReaderKeyAction(Key.VolumeDown, volumeKeysEnabled = true, hudVisible = true),
        )
        assertEquals(
            ReaderKeyAction.NONE,
            resolveReaderKeyAction(Key.VolumeUp, volumeKeysEnabled = true, hudVisible = true),
        )
        // Pref disabled -> ignored.
        assertEquals(
            ReaderKeyAction.NONE,
            resolveReaderKeyAction(Key.VolumeDown, volumeKeysEnabled = false, hudVisible = false),
        )
        assertEquals(
            ReaderKeyAction.NONE,
            resolveReaderKeyAction(Key.VolumeUp, volumeKeysEnabled = false, hudVisible = false),
        )
    }

    @Test
    fun invertedVolumeKeysSwapDirection() {
        assertEquals(
            ReaderKeyAction.BACKWARD,
            resolveReaderKeyAction(Key.VolumeDown, volumeKeysEnabled = true, hudVisible = false, invertVolumeKeys = true),
        )
        assertEquals(
            ReaderKeyAction.FORWARD,
            resolveReaderKeyAction(Key.VolumeUp, volumeKeysEnabled = true, hudVisible = false, invertVolumeKeys = true),
        )
    }

    @Test
    fun keyboardShortcutsMapArrowsBracketsAndPageKeys() {
        val forwardKeys = listOf(Key.DirectionRight, Key.DirectionDown, Key.PageDown, Key.RightBracket)
        val backwardKeys = listOf(Key.DirectionLeft, Key.DirectionUp, Key.PageUp, Key.LeftBracket)
        forwardKeys.forEach { key ->
            assertEquals(
                "expected FORWARD for $key",
                ReaderKeyAction.FORWARD,
                resolveReaderKeyAction(key, volumeKeysEnabled = false, hudVisible = true),
            )
        }
        backwardKeys.forEach { key ->
            assertEquals(
                "expected BACKWARD for $key",
                ReaderKeyAction.BACKWARD,
                resolveReaderKeyAction(key, volumeKeysEnabled = false, hudVisible = true),
            )
        }
        // Unrelated keys are not consumed by the reader.
        assertEquals(ReaderKeyAction.NONE, resolveReaderKeyAction(Key.A, volumeKeysEnabled = true, hudVisible = false))
    }
}
