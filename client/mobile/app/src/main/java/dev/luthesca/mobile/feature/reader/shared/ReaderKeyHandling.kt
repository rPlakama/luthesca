package dev.luthesca.mobile.feature.reader.shared

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.type

/** Navigation action resolved from a hardware keyboard / volume key press in either reader. */
enum class ReaderKeyAction {
    NONE,
    FORWARD,
    BACKWARD,
}

/**
 * Pure mapping of reader key events shared by the Novel and Manga readers:
 *
 * - Volume keys page only while the HUD is collapsed and `volumeKeysEnabled` is on (matching the
 *   historical behavior); `invertVolumeKeys` swaps VolumeDown/VolumeUp (Manga pref).
 * - Hardware keyboard shortcuts always work (non-gesture accessibility, FEAT spec §3):
 *   `[`/`]`, arrow keys, and PageUp/PageDown. `[`/Left/Up/PageUp go backward; `]`/Right/Down/PageDown
 *   go forward (vertical readers map Down to forward, Up to backward).
 * - Key-up events and auto-repeat are left to the platform; only KeyDown is acted upon.
 */
fun resolveReaderKeyAction(
    key: Key,
    volumeKeysEnabled: Boolean,
    hudVisible: Boolean,
    invertVolumeKeys: Boolean = false,
): ReaderKeyAction = when (key) {
    Key.VolumeDown -> when {
        !volumeKeysEnabled || hudVisible -> ReaderKeyAction.NONE
        invertVolumeKeys -> ReaderKeyAction.BACKWARD
        else -> ReaderKeyAction.FORWARD
    }

    Key.VolumeUp -> when {
        !volumeKeysEnabled || hudVisible -> ReaderKeyAction.NONE
        invertVolumeKeys -> ReaderKeyAction.FORWARD
        else -> ReaderKeyAction.BACKWARD
    }

    Key.DirectionRight, Key.DirectionDown, Key.PageDown, Key.RightBracket -> ReaderKeyAction.FORWARD
    Key.DirectionLeft, Key.DirectionUp, Key.PageUp, Key.LeftBracket -> ReaderKeyAction.BACKWARD
    else -> ReaderKeyAction.NONE
}

/**
 * Handles a Compose key event for a reader; invokes [onForward]/[onBackward] only for KeyDown
 * events mapped by [resolveReaderKeyAction] and reports whether the event was consumed.
 */
fun handleReaderKeyEvent(
    event: KeyEvent,
    volumeKeysEnabled: Boolean,
    hudVisible: Boolean,
    invertVolumeKeys: Boolean = false,
    onForward: () -> Unit,
    onBackward: () -> Unit,
): Boolean {
    if (event.type != KeyEventType.KeyDown) return false
    return when (
        resolveReaderKeyAction(
            key = event.key,
            volumeKeysEnabled = volumeKeysEnabled,
            hudVisible = hudVisible,
            invertVolumeKeys = invertVolumeKeys,
        )
    ) {
        ReaderKeyAction.FORWARD -> {
            onForward()
            true
        }

        ReaderKeyAction.BACKWARD -> {
            onBackward()
            true
        }

        ReaderKeyAction.NONE -> false
    }
}
