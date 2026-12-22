package dev.luthesca.mobile.feature.reader.manga.model

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.Stable
import dev.luthesca.mobile.core.network.dto.PageDimDto
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.File

enum class MangaReadingMode(val label: String) {
    LTR("Left to Right"),
    RTL("Right to Left"),
    VERTICAL("Vertical Paged"),
    WEBTOON("Webtoon"),
    CONTINUOUS_VERTICAL("Continuous Vertical"),
    ;

    val isWebtoon: Boolean get() = this == WEBTOON || this == CONTINUOUS_VERTICAL
    val isReversed: Boolean get() = this == RTL

    companion object {
        fun fromPrefOrManifest(pref: String, manifestDirection: String?): MangaReadingMode {
            if (pref != "AUTO") {
                entries.firstOrNull { it.name == pref }?.let { return it }
            }
            return when (manifestDirection?.lowercase()) {
                "rtl" -> RTL
                "vertical", "webtoon" -> WEBTOON
                else -> LTR
            }
        }
    }
}

enum class MangaScaleType(val label: String) {
    FIT_SCREEN("Fit screen"),
    FIT_WIDTH("Fit width"),
    FIT_HEIGHT("Fit height"),
    ORIGINAL("Original"),
    SMART_FIT("Smart fit"),
}

enum class ZoomStartPosition(val label: String) {
    AUTOMATIC("Automatic"),
    LEFT("Left"),
    RIGHT("Right"),
    CENTER("Center"),
}

@Immutable
sealed interface PageLoadState {
    data object Queue : PageLoadState
    data class Loading(val progress: Float = 0f) : PageLoadState
    data class Ready(val file: File, val isAnimated: Boolean) : PageLoadState
    data class Error(val message: String) : PageLoadState
}

/**
 * Stable handle for one page of a work. Its public fields never change after load; the only
 * mutable piece is [state], an identity-stable [MutableStateFlow] observed by the page slot views
 * (so Compose can treat page lists as stable without observing the flow in composition).
 */
@Stable
class MangaPage(
    val index: Int,
    val width: Int,
    val height: Int,
    val isWide: Boolean,
    val mime: String,
) {
    val number: Int get() = index + 1
    val state = MutableStateFlow<PageLoadState>(PageLoadState.Queue)

    companion object {
        fun fromDim(dim: PageDimDto): MangaPage = MangaPage(
            index = dim.idx,
            width = dim.width,
            height = dim.height,
            isWide = dim.isWide,
            mime = dim.mime,
        )
    }
}

@Immutable
sealed interface ViewerItem {
    data class SinglePage(val page: MangaPage) : ViewerItem
    data class SpreadPage(val first: MangaPage, val second: MangaPage) : ViewerItem
}

/**
 * Structural content comparison for viewer item lists, independent of list identity.
 *
 * [SinglePage]/[SpreadPage] are data classes and [MangaPage] equality is identity, so this compares
 * the page grouping/order (spreads, RTL reversal, page replacement) without allocating a second
 * list; used by both viewers instead of an identity-only `!==` check (which missed same-size dataset
 * updates) or a naive size-only check (which missed reorder/spread changes).
 */
fun viewerItemsSameContent(previous: List<ViewerItem>, next: List<ViewerItem>): Boolean {
    if (previous === next) return true
    if (previous.size != next.size) return false
    for (i in previous.indices) {
        val a = previous[i]
        val b = next[i]
        if (a === b) continue
        when {
            a is ViewerItem.SinglePage && b is ViewerItem.SinglePage -> if (a.page !== b.page) return false
            a is ViewerItem.SpreadPage && b is ViewerItem.SpreadPage -> {
                if (a.first !== b.first || a.second !== b.second) return false
            }
            else -> return false
        }
    }
    return true
}

/**
 * Builds the ordered list of [ViewerItem]s, honoring double-page pairings from Luthesca's
 * `/page-manifest` on wide screens. Neighbor volume/chapter transitions are driven directly
 * from the first and last pages by the shared M3 stretchy edge-pull overlay.
 */
fun buildViewerItems(
    pages: List<MangaPage>,
    manifest: PageManifestDto,
    useSpreads: Boolean,
    coverAlone: Boolean,
    isRtl: Boolean,
): List<ViewerItem> {
    val items = mutableListOf<ViewerItem>()

    if (useSpreads) {
        val pairs = if (coverAlone) manifest.doublePairsCoverAlone else manifest.doublePairsNoCover
        val pageMap = pages.associateBy { it.index }
        if (pairs.isNotEmpty()) {
            for (pair in pairs) {
                val p0 = pair.getOrNull(0)?.let(pageMap::get)
                val p1 = pair.getOrNull(1)?.let(pageMap::get)
                when {
                    p0 != null && p1 != null -> {
                        if (isRtl) {
                            items += ViewerItem.SpreadPage(first = p1, second = p0)
                        } else {
                            items += ViewerItem.SpreadPage(first = p0, second = p1)
                        }
                    }

                    p0 != null -> items += ViewerItem.SinglePage(p0)
                }
            }
        } else {
            pages.forEach { items += ViewerItem.SinglePage(it) }
        }
    } else {
        pages.forEach { items += ViewerItem.SinglePage(it) }
    }

    return items
}
