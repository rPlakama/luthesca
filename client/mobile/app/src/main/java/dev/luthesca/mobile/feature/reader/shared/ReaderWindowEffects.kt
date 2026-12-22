package dev.luthesca.mobile.feature.reader.shared

import android.app.Activity
import android.view.WindowManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalContext
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

/**
 * Shared immersive reader window effects inherited by the Novel and Manga readers (and reusable
 * by any other full-screen reader):
 *
 * - Matches Mihon's immersive mode: hides the system bars while the HUD is collapsed, shows them
 *   again when the HUD opens, and uses transient swipe-to-reveal bars.
 * - Applies `FLAG_KEEP_SCREEN_ON` and custom brightness (`customBrightness`: `> 0` percentage,
 *   `< 0` dim to 1%, `0` follow system).
 * - Switches status/navigation bar icon contrast (`lightSystemBars`) so icons stay legible over
 *   light reading presets (`Warm Paper`, `Sepia`, `Soft Sage`, light Material You) as well as
 *   dark/black reading surfaces.
 * - Restores the prior system bar icon appearance and brightness when the reader leaves
 *   composition, so the rest of the app is not left in a reader-specific state.
 */
@Composable
fun ReaderWindowEffects(
    hudVisible: Boolean,
    customBrightness: Int,
    keepScreenOn: Boolean,
    lightSystemBars: Boolean = false,
) {
    val context = LocalContext.current
    DisposableEffect(hudVisible, customBrightness, keepScreenOn, lightSystemBars) {
        val activity = context as? Activity
        val window = activity?.window
        val controller = window?.let { WindowCompat.getInsetsController(it, it.decorView) }
        val previousLightStatusBars = controller?.isAppearanceLightStatusBars
        val previousLightNavigationBars = controller?.isAppearanceLightNavigationBars
        if (window != null && controller != null) {
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.isAppearanceLightStatusBars = lightSystemBars
            controller.isAppearanceLightNavigationBars = lightSystemBars
            if (hudVisible) {
                controller.show(WindowInsetsCompat.Type.systemBars())
            } else {
                controller.hide(WindowInsetsCompat.Type.systemBars())
            }
            if (keepScreenOn) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
            val lp = window.attributes
            lp.screenBrightness = brightnessOverride(customBrightness)
            window.attributes = lp
        }
        onDispose {
            controller?.show(WindowInsetsCompat.Type.systemBars())
            if (controller != null && previousLightStatusBars != null) {
                controller.isAppearanceLightStatusBars = previousLightStatusBars
            }
            if (controller != null && previousLightNavigationBars != null) {
                controller.isAppearanceLightNavigationBars = previousLightNavigationBars
            }
            if (window != null) {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                val lp = window.attributes
                lp.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                window.attributes = lp
            }
        }
    }
}

/**
 * Pure mapping from the reader's `customBrightness` preference to a `WindowManager` brightness
 * override so both readers share identical semantics and unit-testable logic.
 */
fun brightnessOverride(customBrightness: Int): Float = when {
    customBrightness > 0 -> (customBrightness / 100f).coerceIn(0.01f, 1f)
    customBrightness < 0 -> 0.01f
    else -> WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
}
