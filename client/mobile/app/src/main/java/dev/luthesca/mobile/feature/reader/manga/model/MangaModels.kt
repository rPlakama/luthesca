package dev.luthesca.mobile.feature.reader.manga.model

import dev.luthesca.mobile.core.network.dto.NeighborWorkDto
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

sealed interface PageLoadState {
    data object Queue : PageLoadState
    data class Loading(val progress: Float = 0f) : PageLoadState
    data class Ready(val file: File, val isAnimated: Boolean) : PageLoadState
    data class Error(val message: String) : PageLoadState
}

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

sealed interface WorkTransition {
    val currentTitle: String

    data class Prev(
        override val currentTitle: String,
        val prevWork: NeighborWorkDto?,
    ) : WorkTransition

    data class Next(
        override val currentTitle: String,
        val nextWork: NeighborWorkDto?,
    ) : WorkTransition
}

sealed interface ViewerItem {
    data class SinglePage(val page: MangaPage) : ViewerItem
    data class SpreadPage(val first: MangaPage, val second: MangaPage) : ViewerItem
    data class Transition(val transition: WorkTransition) : ViewerItem
}

/**
 * Builds the ordered list of [ViewerItem]s, honoring double-page pairings from Luthesca's
 * `/page-manifest` on wide screens and appending prev/next [WorkTransition] cards from `/neighbors`.
 */
fun buildViewerItems(
    pages: List<MangaPage>,
    manifest: PageManifestDto,
    workTitle: String,
    prevWork: NeighborWorkDto?,
    nextWork: NeighborWorkDto?,
    useSpreads: Boolean,
    coverAlone: Boolean,
    isRtl: Boolean,
): List<ViewerItem> {
    val items = mutableListOf<ViewerItem>()
    if (prevWork != null) {
        items += ViewerItem.Transition(WorkTransition.Prev(workTitle, prevWork))
    }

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

    items += ViewerItem.Transition(WorkTransition.Next(workTitle, nextWork))
    return items
}
