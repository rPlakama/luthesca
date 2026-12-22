package dev.luthesca.mobile.feature.reader.manga

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Article
import androidx.compose.material.icons.automirrored.rounded.NavigateBefore
import androidx.compose.material.icons.automirrored.rounded.NavigateNext
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.Crop
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaReadingMode
import dev.luthesca.mobile.feature.reader.manga.model.MangaScaleType
import dev.luthesca.mobile.feature.reader.manga.navigation.NavigationRegion
import dev.luthesca.mobile.feature.reader.manga.navigation.TapZonePreset
import dev.luthesca.mobile.feature.reader.manga.navigation.ViewerNavigation
import kotlin.math.abs

/**
 * Warm-night content tint (a color-temperature filter applied over page content, like grayscale /
 * invert — not themed chrome). Kept as a named constant so it is never confused with M3 tokens.
 */
private val WARM_NIGHT_TINT = Color(0xFFFFB74D)

/**
 * Top HUD bar: solid M3 `surfaceContainer` (no translucent overlay), 48dp icon buttons.
 * For PDF works read as fixed pages, an extra action switches to the reflowable text reader
 * at the synthetic `Pages X–Y` chapter containing the current page (PDF `pages` ↔ `text` toggle).
 */
@Composable
internal fun MangaTopHud(
    title: String,
    onBack: () -> Unit,
    onBookmark: () -> Unit,
    onSwitchToText: (() -> Unit)? = null,
) {
    TopAppBar(
        title = {
            Text(
                text = title.ifBlank { "Reader" },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        navigationIcon = {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
            }
        },
        actions = {
            if (onSwitchToText != null) {
                IconButton(onClick = onSwitchToText) {
                    Icon(Icons.AutoMirrored.Rounded.Article, contentDescription = "Switch to reflowable text view")
                }
            }
            IconButton(onClick = onBookmark) {
                Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark page")
            }
        },
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainer,
            scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
        ),
        modifier = Modifier
            .displayCutoutPadding()
            .statusBarsPadding(),
    )
}

/**
 * Bottom navigator + controls: solid M3 `surfaceContainer`, page scrubber (RTL-aware), and
 * 48dp `IconButton`s for neighbor volume jumps, orientation, crop, tap zones, settings.
 */
@Composable
internal fun MangaBottomHud(
    state: MangaReaderUiState,
    prefs: MangaReaderPrefs,
    readingMode: MangaReadingMode,
    onScrubPage: (Int) -> Unit,
    onPrevWork: () -> Unit,
    onNextWork: () -> Unit,
    onToggleVertical: () -> Unit,
    onToggleCrop: () -> Unit,
    onShowTapZones: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val isVerticalMode = readingMode.isWebtoon ||
        prefs.defaultMode == "VERTICAL" ||
        prefs.defaultMode == "CONTINUOUS_VERTICAL"
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        tonalElevation = 6.dp,
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .displayCutoutPadding(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (state.pages.size > 1) {
                val sliderDir = if (readingMode.isReversed) LayoutDirection.Rtl else LayoutDirection.Ltr
                CompositionLocalProvider(LocalLayoutDirection provides sliderDir) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = "${state.currentPageIndex + 1}",
                            style = MaterialTheme.typography.labelLarge,
                        )
                        Slider(
                            value = state.currentPageIndex.toFloat(),
                            onValueChange = { raw ->
                                val target = raw.toInt().coerceIn(0, state.pages.lastIndex)
                                if (target != state.currentPageIndex) onScrubPage(target)
                            },
                            valueRange = 0f..state.pages.lastIndex.toFloat(),
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = "${state.pages.size}",
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                }
            }

            Row(
                horizontalArrangement = Arrangement.SpaceEvenly,
                modifier = Modifier.fillMaxWidth(),
            ) {
                IconButton(
                    enabled = state.prevWork != null,
                    onClick = onPrevWork,
                ) {
                    Icon(
                        Icons.AutoMirrored.Rounded.NavigateBefore,
                        contentDescription = "Previous volume",
                    )
                }
                IconButton(onClick = onToggleVertical) {
                    Icon(
                        imageVector = if (isVerticalMode) Icons.Rounded.SwapVert else Icons.Rounded.SwapHoriz,
                        contentDescription = if (isVerticalMode) {
                            "Vertical reading (tap for Horizontal)"
                        } else {
                            "Horizontal reading (tap for Vertical)"
                        },
                        tint = MaterialTheme.colorScheme.primary,
                    )
                }
                IconButton(onClick = onToggleCrop) {
                    Icon(
                        Icons.Rounded.Crop,
                        contentDescription = "Toggle border crop",
                        tint = if (prefs.cropBorders) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                    )
                }
                IconButton(onClick = onShowTapZones) {
                    Icon(Icons.Rounded.TouchApp, contentDescription = "Show tap zones")
                }
                IconButton(onClick = onOpenSettings) {
                    Icon(Icons.Rounded.Settings, contentDescription = "Reader settings")
                }
                IconButton(
                    enabled = state.nextWork != null,
                    onClick = onNextWork,
                ) {
                    Icon(
                        Icons.AutoMirrored.Rounded.NavigateNext,
                        contentDescription = "Next volume",
                    )
                }
            }
        }
    }
}

/** Mihon-style brightness dim & warm-night tint overlay over page content (never over chrome). */
@Composable
internal fun ReaderContentOverlay(
    customBrightness: Int,
    warmTintEnabled: Boolean,
    warmTintAlpha: Float,
) {
    if (customBrightness < 0) {
        val dimAlpha = (abs(customBrightness) / 100f).coerceIn(0f, 0.75f)
        Canvas(modifier = Modifier.fillMaxSize()) {
            drawRect(color = Color.Black.copy(alpha = dimAlpha))
        }
    }
    if (warmTintEnabled && warmTintAlpha > 0f) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            drawRect(
                color = WARM_NIGHT_TINT.copy(alpha = warmTintAlpha.coerceIn(0.05f, 0.5f)),
                blendMode = BlendMode.Multiply,
            )
        }
    }
}

/** Tap-zone guide overlay rendered from semantic M3 roles (no hardcoded hex). */
@Composable
internal fun TapZoneOverlayGuide(
    preset: TapZonePreset,
    modifier: Modifier = Modifier,
) {
    val regions = remember(preset) { ViewerNavigation.regionsFor(preset) }
    val scheme = MaterialTheme.colorScheme
    val prevTint = scheme.primary.copy(alpha = 0.32f)
    val nextTint = scheme.tertiary.copy(alpha = 0.32f)
    val menuTint = scheme.surfaceContainerHighest.copy(alpha = 0.42f)
    Canvas(modifier = modifier) {
        regions.forEach { box ->
            val color = when (box.region) {
                NavigationRegion.PREV, NavigationRegion.LEFT -> prevTint
                NavigationRegion.NEXT, NavigationRegion.RIGHT -> nextTint
                NavigationRegion.MENU -> menuTint
            }
            drawRect(
                color = color,
                topLeft = Offset(box.rect.left * size.width, box.rect.top * size.height),
                size = Size(box.rect.width() * size.width, box.rect.height() * size.height),
            )
        }
    }
}

@Composable
internal fun MangaSettingsSheet(
    prefs: MangaReaderPrefs,
    onDismiss: () -> Unit,
    onUpdate: ((MangaReaderPrefs) -> MangaReaderPrefs) -> Unit,
    onSwitchToText: (() -> Unit)? = null,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .displayCutoutPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Manga Reader Settings", style = MaterialTheme.typography.titleLarge)

            if (onSwitchToText != null) {
                FilledTonalButton(
                    onClick = onSwitchToText,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.AutoMirrored.Rounded.Article, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text("Reflowable text")
                }
            }

            val isVerticalPref = prefs.defaultMode == "WEBTOON" ||
                prefs.defaultMode == "VERTICAL" ||
                prefs.defaultMode == "CONTINUOUS_VERTICAL"
            Text("Reading Orientation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = !isVerticalPref,
                    onClick = {
                        onUpdate {
                            it.copy(defaultMode = if (it.defaultMode == "RTL") "RTL" else "LTR")
                        }
                    },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Horizontal") }
                SegmentedButton(
                    selected = isVerticalPref,
                    onClick = { onUpdate { it.copy(defaultMode = "WEBTOON") } },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Vertical") }
            }

            Text("Reading Mode", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                MANGA_MODE_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.defaultMode == id,
                        onClick = { onUpdate { it.copy(defaultMode = id) } },
                        label = { Text(label) },
                    )
                }
            }

            Text("Scale Type", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                MangaScaleType.entries.forEach { st ->
                    FilterChip(
                        selected = prefs.scaleType == st.name,
                        onClick = { onUpdate { it.copy(scaleType = st.name) } },
                        label = { Text(st.label) },
                    )
                }
            }

            Text("Tap Zones", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                TapZonePreset.entries.forEach { preset ->
                    FilterChip(
                        selected = prefs.tapZonePreset == preset.name,
                        onClick = { onUpdate { it.copy(tapZonePreset = preset.name) } },
                        label = { Text(preset.label) },
                    )
                }
            }

            ListItem(
                headlineContent = { Text("Crop borders (SSIV)") },
                trailingContent = {
                    Switch(checked = prefs.cropBorders, onCheckedChange = { v -> onUpdate { it.copy(cropBorders = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Double-page spreads on wide screens") },
                trailingContent = {
                    Switch(
                        checked = prefs.doublePageSpreadsOnWide,
                        onCheckedChange = { v -> onUpdate { it.copy(doublePageSpreadsOnWide = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Keep cover page alone in spread") },
                trailingContent = {
                    Switch(
                        checked = prefs.coverAloneInSpread,
                        onCheckedChange = { v -> onUpdate { it.copy(coverAloneInSpread = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Volume key paging") },
                trailingContent = {
                    Switch(
                        checked = prefs.volumeKeysEnabled,
                        onCheckedChange = { v -> onUpdate { it.copy(volumeKeysEnabled = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Keep screen on") },
                trailingContent = {
                    Switch(
                        checked = prefs.keepScreenOn,
                        onCheckedChange = { v -> onUpdate { it.copy(keepScreenOn = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Show page indicator") },
                trailingContent = {
                    Switch(
                        checked = prefs.showPageIndicator,
                        onCheckedChange = { v -> onUpdate { it.copy(showPageIndicator = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Warm night tint") },
                trailingContent = {
                    Switch(
                        checked = prefs.warmTintEnabled,
                        onCheckedChange = { v -> onUpdate { it.copy(warmTintEnabled = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Grayscale pages") },
                trailingContent = {
                    Switch(checked = prefs.grayscale, onCheckedChange = { v -> onUpdate { it.copy(grayscale = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Invert page colors") },
                trailingContent = {
                    Switch(checked = prefs.invertColors, onCheckedChange = { v -> onUpdate { it.copy(invertColors = v) } })
                },
            )

            var brightnessDraft by remember(prefs.customBrightness) { mutableStateOf(prefs.customBrightness.toFloat()) }
            Text("Custom Brightness (${brightnessDraft.toInt()}%)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = brightnessDraft,
                onValueChange = { brightnessDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(customBrightness = brightnessDraft.toInt()) } },
                valueRange = -75f..100f,
            )

            var padDraft by remember(prefs.webtoonSidePaddingPercent) {
                mutableStateOf(prefs.webtoonSidePaddingPercent.toFloat())
            }
            Text("Webtoon Side Padding (${padDraft.toInt()}%)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = padDraft,
                onValueChange = { padDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(webtoonSidePaddingPercent = padDraft.toInt()) } },
                valueRange = 0f..25f,
            )
        }
    }
}

internal val MANGA_MODE_OPTIONS = listOf(
    "AUTO" to "Auto",
    "LTR" to "LTR",
    "RTL" to "RTL",
    "WEBTOON" to "Webtoon",
    "VERTICAL" to "Vertical",
    "CONTINUOUS_VERTICAL" to "Continuous (Gaps)",
)

internal fun buildPageColorFilter(grayscale: Boolean, invert: Boolean): ColorFilter? {
    if (!grayscale && !invert) return null
    val combined = ColorMatrix()
    if (grayscale) {
        combined.setToSaturation(0f)
    }
    if (invert) {
        val inv = ColorMatrix(
            floatArrayOf(
                -1f, 0f, 0f, 0f, 255f,
                0f, -1f, 0f, 0f, 255f,
                0f, 0f, -1f, 0f, 255f,
                0f, 0f, 0f, 1f, 0f,
            ),
        )
        combined.timesAssign(inv)
    }
    return ColorFilter.colorMatrix(combined)
}
