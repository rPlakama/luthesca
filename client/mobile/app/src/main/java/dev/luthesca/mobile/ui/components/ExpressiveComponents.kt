package dev.luthesca.mobile.ui.components

import android.graphics.Color as AndroidColor
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.Book
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Colorize
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage

@Composable
fun ExpressiveLoadingState(
    modifier: Modifier = Modifier,
    label: String? = null,
) {
    Box(
        modifier = modifier.fillMaxSize(),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            LoadingIndicator(modifier = Modifier.size(56.dp))
            if (!label.isNullOrBlank()) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
fun EmptyState(
    icon: ImageVector,
    title: String,
    subtitle: String? = null,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    Box(
        modifier = modifier
            .fillMaxSize()
            .padding(32.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                shape = MaterialTheme.shapes.extraLarge,
                color = MaterialTheme.colorScheme.secondaryContainer,
                modifier = Modifier.size(72.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSecondaryContainer,
                        modifier = Modifier.size(34.dp),
                    )
                }
            }
            Text(
                text = title,
                style = MaterialTheme.typography.titleLarge,
                textAlign = TextAlign.Center,
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            if (actionLabel != null && onAction != null) {
                Spacer(Modifier.height(4.dp))
                Button(onClick = onAction) {
                    Text(actionLabel)
                }
            }
        }
    }
}

@Composable
fun ErrorRetryState(
    message: String,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    EmptyState(
        icon = Icons.Rounded.ErrorOutline,
        title = "Something went wrong",
        subtitle = message,
        modifier = modifier,
        actionLabel = "Retry",
        onAction = onRetry,
    )
}

@Composable
fun CoverCard(
    title: String,
    subtitle: String?,
    coverUrl: String?,
    badgeText: String?,
    progressFraction: Float?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Card(
        modifier = modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.medium)
            .clickable(onClick = onClick),
        shape = MaterialTheme.shapes.medium,
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
        ),
    ) {
        Column {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .aspectRatio(2f / 3f)
                    .background(MaterialTheme.colorScheme.surfaceContainerHighest),
            ) {
                if (!coverUrl.isNullOrBlank()) {
                    AsyncImage(
                        model = coverUrl,
                        contentDescription = title,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                } else {
                    Box(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = if (badgeText?.equals("manga", true) == true) {
                                Icons.Rounded.AutoStories
                            } else {
                                Icons.Rounded.Book
                            },
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f),
                            modifier = Modifier.size(36.dp),
                        )
                    }
                }

                // Subtle bottom scrim cached across frames (zero per-frame Brush allocations)
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp)
                        .align(Alignment.BottomCenter)
                        .drawWithCache {
                            val scrim = Brush.verticalGradient(
                                listOf(Color.Transparent, Color.Black.copy(alpha = 0.52f)),
                            )
                            onDrawBehind { drawRect(scrim) }
                        },
                )

                if (!badgeText.isNullOrBlank()) {
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.92f),
                        shape = RoundedCornerShape(8.dp),
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(8.dp),
                    ) {
                        Text(
                            text = badgeText.uppercase(),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }

                if (progressFraction != null && progressFraction > 0f) {
                    LinearProgressIndicator(
                        progress = { progressFraction.coerceIn(0f, 1f) },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(4.dp)
                            .align(Alignment.BottomCenter),
                        color = MaterialTheme.colorScheme.primary,
                        trackColor = Color.Black.copy(alpha = 0.35f),
                    )
                }
            }

            Column(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!subtitle.isNullOrBlank()) {
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
fun InlineErrorRow(
    message: String,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        shape = MaterialTheme.shapes.medium,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.ErrorOutline,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onErrorContainer,
            )
            Text(
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.weight(1f),
            )
            Surface(
                color = MaterialTheme.colorScheme.error,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier.clickable(onClick = onRetry),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Refresh,
                    contentDescription = "Retry",
                    tint = MaterialTheme.colorScheme.onError,
                    modifier = Modifier.padding(6.dp).size(18.dp),
                )
            }
        }
    }
}

/**
 * Material 3 expandable description block: retracted to [collapsedMaxLines] by default
 * and smoothly expandable on tap, showing a "Show more / Show less" affordance only when
 * the text overflows or is currently expanded.
 */
@Composable
fun ExpandableDescription(
    text: String,
    modifier: Modifier = Modifier,
    collapsedMaxLines: Int = 3,
) {
    var expanded by rememberSaveable(text) { mutableStateOf(false) }
    var overflows by rememberSaveable(text) { mutableStateOf(false) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .animateContentSize()
            .clickable(enabled = overflows || expanded) { expanded = !expanded },
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = if (expanded) Int.MAX_VALUE else collapsedMaxLines,
            overflow = TextOverflow.Ellipsis,
            onTextLayout = { result ->
                if (!expanded && result.hasVisualOverflow) {
                    overflows = true
                }
            },
        )
        if (overflows || expanded) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier.fillMaxWidth(),
            ) {
                TextButton(onClick = { expanded = !expanded }) {
                    Text(if (expanded) "Show less" else "Show more")
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}

/**
 * Mihon-style compact tag chip flow: avoids Material's default 48dp minimum interactive
 * padding around 32dp chips so tag rows sit cleanly at 6dp spacing without huge vertical gaps.
 */
@Composable
fun TagChipRow(
    tags: List<String>,
    onTagClick: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        tags.forEach { tag ->
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)),
                modifier = Modifier.clickable { onTagClick(tag) },
            ) {
                Text(
                    text = tag,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                )
            }
        }
    }
}

data class ThemeColorPreset(val label: String, val argb: Long?)

val THEME_COLOR_PRESETS = listOf(
    ThemeColorPreset("Default", null),
    ThemeColorPreset("Lavender", 0xFF6750A4),
    ThemeColorPreset("Crimson", 0xFFB3261E),
    ThemeColorPreset("Rose", 0xFFC2185B),
    ThemeColorPreset("Amber", 0xFFB26A00),
    ThemeColorPreset("Emerald", 0xFF2E7D32),
    ThemeColorPreset("Teal", 0xFF006A6A),
    ThemeColorPreset("Ocean", 0xFF0061A4),
    ThemeColorPreset("Indigo", 0xFF3F51B5),
    ThemeColorPreset("Slate", 0xFF546E7A),
)

@Composable
fun ThemeColorSwatchPicker(
    selectedArgb: Long?,
    onSelect: (Long?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val presetArgbs = remember { THEME_COLOR_PRESETS.mapNotNull { it.argb }.toSet() }
    val isCustomSelected = selectedArgb != null && selectedArgb !in presetArgbs
    var showCustomDialog by remember { mutableStateOf(false) }

    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        THEME_COLOR_PRESETS.forEach { preset ->
            val isSelected = selectedArgb == preset.argb
            val swatchColor = preset.argb?.let { Color(it.toInt()) } ?: MaterialTheme.colorScheme.primary
            val checkTint = if (swatchColor.luminance() > 0.5f) Color.Black else Color.White
            Surface(
                shape = CircleShape,
                color = swatchColor,
                border = if (isSelected) {
                    BorderStroke(2.5.dp, MaterialTheme.colorScheme.onSurface)
                } else {
                    BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                },
                modifier = Modifier
                    .size(40.dp)
                    .clickable { onSelect(preset.argb) },
            ) {
                Box(contentAlignment = Alignment.Center) {
                    if (isSelected) {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = preset.label,
                            tint = checkTint,
                            modifier = Modifier.size(20.dp),
                        )
                    } else if (preset.argb == null) {
                        Text(
                            text = "A",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                    }
                }
            }
        }

        // Custom color swatch — opens HSV + Hex picker dialog
        val customSwatchColor = if (isCustomSelected) {
            Color(selectedArgb!!.toInt())
        } else {
            MaterialTheme.colorScheme.surfaceContainerHighest
        }
        val customIconTint = if (isCustomSelected) {
            if (customSwatchColor.luminance() > 0.5f) Color.Black else Color.White
        } else {
            MaterialTheme.colorScheme.onSurfaceVariant
        }
        Surface(
            shape = CircleShape,
            color = customSwatchColor,
            border = if (isCustomSelected) {
                BorderStroke(2.5.dp, MaterialTheme.colorScheme.onSurface)
            } else {
                BorderStroke(1.dp, MaterialTheme.colorScheme.outline)
            },
            modifier = Modifier
                .size(40.dp)
                .clickable { showCustomDialog = true },
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.Colorize,
                    contentDescription = "Custom theme color",
                    tint = customIconTint,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }

    if (showCustomDialog) {
        CustomThemeColorDialog(
            initialArgb = selectedArgb ?: 0xFF6750A4L,
            onDismiss = { showCustomDialog = false },
            onConfirm = { pickedArgb ->
                showCustomDialog = false
                onSelect(pickedArgb)
            },
        )
    }
}

private fun parseHexColorArgb(raw: String): Long? {
    val clean = raw.trim().removePrefix("#")
    if (clean.length != 6) return null
    val rgb = clean.toLongOrNull(16) ?: return null
    return 0xFF000000L or rgb
}

private fun formatHexRgb(argb: Long): String =
    String.format("#%06X", (argb and 0xFFFFFFL).toInt())

@Composable
private fun CustomThemeColorDialog(
    initialArgb: Long,
    onDismiss: () -> Unit,
    onConfirm: (Long) -> Unit,
) {
    val initialHsv = remember(initialArgb) {
        FloatArray(3).also { AndroidColor.colorToHSV(initialArgb.toInt(), it) }
    }
    var hue by remember(initialArgb) { mutableFloatStateOf(initialHsv[0]) }
    var saturation by remember(initialArgb) { mutableFloatStateOf(initialHsv[1]) }
    var value by remember(initialArgb) { mutableFloatStateOf(initialHsv[2]) }
    var hexInput by remember(initialArgb) { mutableStateOf(formatHexRgb(initialArgb)) }
    var hexError by remember(initialArgb) { mutableStateOf(false) }

    val currentColorInt = AndroidColor.HSVToColor(floatArrayOf(hue, saturation, value))
    val currentArgb = currentColorInt.toLong() and 0xFFFFFFFFL
    val currentColor = Color(currentColorInt)
    val previewTextColor = if (currentColor.luminance() > 0.5f) Color.Black else Color.White

    fun syncHexFromHsv() {
        val updated = AndroidColor.HSVToColor(floatArrayOf(hue, saturation, value)).toLong() and 0xFFFFFFFFL
        hexInput = formatHexRgb(updated)
        hexError = false
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Custom Theme Color") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Surface(
                    color = currentColor,
                    shape = RoundedCornerShape(14.dp),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(56.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text(
                            text = formatHexRgb(currentArgb),
                            style = MaterialTheme.typography.titleMedium,
                            color = previewTextColor,
                        )
                    }
                }

                OutlinedTextField(
                    value = hexInput,
                    onValueChange = { next ->
                        hexInput = next
                        val parsed = parseHexColorArgb(next)
                        if (parsed != null) {
                            val hsv = FloatArray(3)
                            AndroidColor.colorToHSV(parsed.toInt(), hsv)
                            hue = hsv[0]
                            saturation = hsv[1]
                            value = hsv[2]
                            hexError = false
                        } else {
                            hexError = next.isNotBlank()
                        }
                    },
                    label = { Text("Hex color (#RRGGBB)") },
                    singleLine = true,
                    isError = hexError,
                    supportingText = if (hexError) {
                        { Text("Enter 6 hex digits, e.g. #FF6B9D") }
                    } else {
                        null
                    },
                    modifier = Modifier.fillMaxWidth(),
                )

                Text(
                    text = "Hue: ${hue.toInt()}°",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Slider(
                    value = hue,
                    onValueChange = {
                        hue = it
                        syncHexFromHsv()
                    },
                    valueRange = 0f..360f,
                )

                Text(
                    text = "Saturation: ${(saturation * 100).toInt()}%",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Slider(
                    value = saturation,
                    onValueChange = {
                        saturation = it
                        syncHexFromHsv()
                    },
                    valueRange = 0f..1f,
                )

                Text(
                    text = "Brightness: ${(value * 100).toInt()}%",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Slider(
                    value = value,
                    onValueChange = {
                        value = it
                        syncHexFromHsv()
                    },
                    valueRange = 0.05f..1f,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(currentArgb) }) {
                Text("Apply")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel")
            }
        },
    )
}

/**
 * Material 3 Split Read/Continue button:
 * - When the work is not translated, renders a standard primary action button.
 * - When the work has a translation, renders a split button whose primary tap opens
 *   the translated work and whose trailing dropdown lets the reader choose the
 *   original untranslated work instead.
 */
@Composable
fun TranslatedReadSplitButton(
    label: String,
    isTranslated: Boolean,
    targetLang: String?,
    onReadPrimary: () -> Unit,
    onReadOriginal: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!isTranslated) {
        Button(
            onClick = onReadPrimary,
            modifier = modifier.height(50.dp),
        ) {
            Icon(Icons.Rounded.PlayArrow, contentDescription = null)
            Spacer(Modifier.width(6.dp))
            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        return
    }

    var menuExpanded by remember { mutableStateOf(false) }
    val langTag = targetLang?.takeIf { it.isNotBlank() }?.uppercase() ?: "TR"

    Box(modifier = modifier) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Button(
                onClick = onReadPrimary,
                shape = RoundedCornerShape(
                    topStart = 25.dp,
                    bottomStart = 25.dp,
                    topEnd = 6.dp,
                    bottomEnd = 6.dp,
                ),
                modifier = Modifier
                    .weight(1f)
                    .height(50.dp),
            ) {
                Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                Spacer(Modifier.width(6.dp))
                Text("$label ($langTag)", maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Button(
                onClick = { menuExpanded = true },
                shape = RoundedCornerShape(
                    topStart = 6.dp,
                    bottomStart = 6.dp,
                    topEnd = 25.dp,
                    bottomEnd = 25.dp,
                ),
                contentPadding = PaddingValues(horizontal = 10.dp),
                modifier = Modifier
                    .width(46.dp)
                    .height(50.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ArrowDropDown,
                    contentDescription = "Choose original or translated",
                )
            }
        }

        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            DropdownMenuItem(
                text = { Text("$label (Translated • $langTag)") },
                leadingIcon = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                onClick = {
                    menuExpanded = false
                    onReadPrimary()
                },
            )
            DropdownMenuItem(
                text = { Text("$label (Original)") },
                leadingIcon = { Icon(Icons.Rounded.AutoStories, contentDescription = null) },
                onClick = {
                    menuExpanded = false
                    onReadOriginal()
                },
            )
        }
    }
}
