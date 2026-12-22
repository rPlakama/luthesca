package dev.luthesca.mobile.ui.components

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.window.core.layout.WindowSizeClass

/**
 * Maximum readable content width for tablet/desktop window size classes, derived from the
 * Material 3 adaptive [WindowSizeClass]. Phones return [Dp.Unspecified] (full width).
 *
 * Medium (>= 600dp) caps prose at 680dp; expanded (>= 840dp) caps at 840dp so long summaries and
 * detail columns never stretch into unreadable full-bleed lines.
 */
@Composable
fun readableContentMaxWidth(): Dp {
    val sizeClass = currentWindowAdaptiveInfo().windowSizeClass
    return when {
        sizeClass.isWidthAtLeastBreakpoint(WindowSizeClass.WIDTH_DP_EXPANDED_LOWER_BOUND) -> 840.dp
        sizeClass.isWidthAtLeastBreakpoint(WindowSizeClass.WIDTH_DP_MEDIUM_LOWER_BOUND) -> 680.dp
        else -> Dp.Unspecified
    }
}

/**
 * Centers detail/prose content and constrains it to [readableContentMaxWidth] on tablets while
 * keeping edge-to-edge full width on phones. The content lambda receives the width-constrained
 * modifier to apply to its root scrollable.
 */
@Composable
fun ReadableWidthBox(
    modifier: Modifier = Modifier,
    content: @Composable (Modifier) -> Unit,
) {
    val maxWidth = readableContentMaxWidth()
    Box(modifier = modifier, contentAlignment = Alignment.TopCenter) {
        content(
            if (maxWidth == Dp.Unspecified) {
                Modifier.fillMaxSize()
            } else {
                Modifier
                    .fillMaxHeight()
                    .widthIn(max = maxWidth)
                    .fillMaxWidth()
            },
        )
    }
}
