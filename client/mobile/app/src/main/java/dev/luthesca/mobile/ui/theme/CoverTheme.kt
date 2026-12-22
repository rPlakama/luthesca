package dev.luthesca.mobile.ui.theme

import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import dev.luthesca.mobile.core.auth.AppUiPrefs

/**
 * Shared cover-derived dynamic theme wrapper used by Work, Series, and AO3 detail screens.
 *
 * Resolves the effective seed color from [AppUiPrefs] (per-cover palette when enabled, otherwise
 * the user's custom seed) and delegates to [LuthescaTheme], so every detail surface inherits the
 * same Material 3 Expressive motion, shapes, typography, and HCT palette behavior.
 */
@Composable
fun CoverThemedContent(
    uiPrefs: AppUiPrefs,
    coverSeed: Color?,
    content: @Composable () -> Unit,
) {
    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = uiPrefs.effectiveSeedColor(coverSeed),
        content = content,
    )
}
