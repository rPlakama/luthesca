package dev.luthesca.mobile.ui.components

import android.graphics.Color as AndroidColor
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Colorize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.selection.selectable
import java.util.Locale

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

/**
 * Material 3 Expressive theme-seed swatch picker.
 *
 * Every swatch exposes a >= 48dp touch target (40dp visual dot centered in a 48dp selectable box),
 * `Role.RadioButton` semantics with a TalkBack [contentDescription] and `selected` state, so the
 * picker is operable with TalkBack/Switch Access without relying on color alone.
 */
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
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        THEME_COLOR_PRESETS.forEach { preset ->
            val isSelected = selectedArgb == preset.argb
            val swatchColor = preset.argb?.let { Color(it.toInt()) } ?: MaterialTheme.colorScheme.primary
            val checkTint = if (swatchColor.luminance() > 0.5f) Color.Black else Color.White
            Box(
                modifier = Modifier
                    .size(48.dp)
                    .clip(CircleShape)
                    .selectable(
                        selected = isSelected,
                        role = Role.RadioButton,
                        onClick = { onSelect(preset.argb) },
                    )
                    .semantics { contentDescription = "${preset.label} theme color" },
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    shape = CircleShape,
                    color = swatchColor,
                    border = if (isSelected) {
                        BorderStroke(2.5.dp, MaterialTheme.colorScheme.onSurface)
                    } else {
                        BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                    },
                    modifier = Modifier.size(40.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        if (isSelected) {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = null,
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
        Box(
            modifier = Modifier
                .size(48.dp)
                .clip(CircleShape)
                .selectable(
                    selected = isCustomSelected,
                    role = Role.RadioButton,
                    onClick = { showCustomDialog = true },
                )
                .semantics { contentDescription = "Custom theme color" },
            contentAlignment = Alignment.Center,
        ) {
            Surface(
                shape = CircleShape,
                color = customSwatchColor,
                border = if (isCustomSelected) {
                    BorderStroke(2.5.dp, MaterialTheme.colorScheme.onSurface)
                } else {
                    BorderStroke(1.dp, MaterialTheme.colorScheme.outline)
                },
                modifier = Modifier.size(40.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Rounded.Colorize,
                        contentDescription = null,
                        tint = customIconTint,
                        modifier = Modifier.size(20.dp),
                    )
                }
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

internal fun formatHexRgb(argb: Long): String =
    String.format(Locale.ROOT, "#%06X", (argb and 0xFFFFFFL).toInt())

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
            Column(
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .imePadding(),
            ) {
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
