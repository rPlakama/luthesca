package dev.luthesca.mobile.feature.reader.manga.navigation

/**
 * Pure Kotlin normalized (`0f..1f`) rectangle so tap-zone math has zero Android framework dependency.
 */
data class NormalizedRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float,
) {
    fun width(): Float = right - left
    fun height(): Float = bottom - top
    fun contains(x: Float, y: Float): Boolean = x >= left && x < right && y >= top && y < bottom
}

/**
 * Mihon-inspired normalized (`0f..1f`) tap-zone navigation engine.
 * Unmatched coordinates default to [NavigationRegion.MENU].
 */
enum class NavigationRegion {
    MENU,
    PREV,
    NEXT,
    LEFT,
    RIGHT,
}

enum class TapZonePreset(val label: String) {
    L_SHAPED("L-Shaped"),
    RIGHT_AND_LEFT("Right & Left"),
    KINDLISH("Kindle-ish"),
    EDGE("Edge"),
    DISABLED("Disabled"),
    ;

    companion object {
        fun fromName(name: String): TapZonePreset =
            entries.firstOrNull { it.name == name } ?: L_SHAPED
    }
}

enum class TappingInvertMode(val label: String) {
    NONE("None"),
    HORIZONTAL("Horizontal"),
    VERTICAL("Vertical"),
    BOTH("Both"),
    ;

    companion object {
        fun fromName(name: String): TappingInvertMode =
            entries.firstOrNull { it.name == name } ?: NONE
    }
}

data class TapRegionBox(
    val rect: NormalizedRect,
    val region: NavigationRegion,
)

object ViewerNavigation {

    fun regionsFor(preset: TapZonePreset): List<TapRegionBox> = when (preset) {
        TapZonePreset.L_SHAPED -> listOf(
            TapRegionBox(NormalizedRect(0f, 0f, 1f, 0.33f), NavigationRegion.PREV),
            TapRegionBox(NormalizedRect(0f, 0.33f, 0.33f, 0.66f), NavigationRegion.PREV),
            TapRegionBox(NormalizedRect(0.66f, 0.33f, 1f, 1f), NavigationRegion.NEXT),
            TapRegionBox(NormalizedRect(0f, 0.66f, 0.66f, 1f), NavigationRegion.NEXT),
        )

        TapZonePreset.RIGHT_AND_LEFT -> listOf(
            TapRegionBox(NormalizedRect(0f, 0f, 0.33f, 1f), NavigationRegion.LEFT),
            TapRegionBox(NormalizedRect(0.66f, 0f, 1f, 1f), NavigationRegion.RIGHT),
        )

        TapZonePreset.KINDLISH -> listOf(
            TapRegionBox(NormalizedRect(0f, 0.33f, 0.33f, 1f), NavigationRegion.PREV),
            TapRegionBox(NormalizedRect(0.33f, 0.33f, 1f, 1f), NavigationRegion.NEXT),
        )

        TapZonePreset.EDGE -> listOf(
            TapRegionBox(NormalizedRect(0f, 0f, 0.33f, 1f), NavigationRegion.NEXT),
            TapRegionBox(NormalizedRect(0.33f, 0.66f, 0.66f, 1f), NavigationRegion.PREV),
            TapRegionBox(NormalizedRect(0.66f, 0f, 1f, 1f), NavigationRegion.NEXT),
        )

        TapZonePreset.DISABLED -> emptyList()
    }

    /**
     * Resolves a normalized `(nx, ny)` tap coordinate (`0f..1f`) into a concrete action
     * (`MENU`, `PREV`, `NEXT`) taking [preset], [invertMode], and [isRtl] into account.
     */
    fun resolveAction(
        nx: Float,
        ny: Float,
        preset: TapZonePreset,
        invertMode: TappingInvertMode = TappingInvertMode.NONE,
        isRtl: Boolean = false,
    ): NavigationRegion {
        if (preset == TapZonePreset.DISABLED) return NavigationRegion.MENU

        val x = if (invertMode == TappingInvertMode.HORIZONTAL || invertMode == TappingInvertMode.BOTH) {
            1f - nx
        } else {
            nx
        }.coerceIn(0f, 1f)

        val y = if (invertMode == TappingInvertMode.VERTICAL || invertMode == TappingInvertMode.BOTH) {
            1f - ny
        } else {
            ny
        }.coerceIn(0f, 1f)

        val matched = regionsFor(preset).firstOrNull { it.rect.contains(x, y) }?.region
            ?: NavigationRegion.MENU

        return when (matched) {
            NavigationRegion.LEFT -> if (isRtl) NavigationRegion.NEXT else NavigationRegion.PREV
            NavigationRegion.RIGHT -> if (isRtl) NavigationRegion.PREV else NavigationRegion.NEXT
            else -> matched
        }
    }
}
