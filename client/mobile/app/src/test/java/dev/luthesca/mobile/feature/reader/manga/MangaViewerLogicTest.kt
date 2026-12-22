package dev.luthesca.mobile.feature.reader.manga

import dev.luthesca.mobile.core.network.dto.PageDimDto
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.buildViewerItems
import dev.luthesca.mobile.feature.reader.manga.model.viewerItemsSameContent
import dev.luthesca.mobile.feature.reader.manga.viewer.webtoon.WebtoonStripPlanner
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MangaViewerLogicTest {

    private fun pages(count: Int): List<MangaPage> =
        (0 until count).map { MangaPage.fromDim(PageDimDto(idx = it, width = 1000, height = 1400)) }

    private fun manifest(
        pageCount: Int,
        coverAlone: List<List<Int>> = emptyList(),
        noCover: List<List<Int>> = emptyList(),
    ) = PageManifestDto(
        workId = "w1",
        pageCount = pageCount,
        readingDirection = "ltr",
        pages = emptyList(),
        doublePairsCoverAlone = coverAlone,
        doublePairsNoCover = noCover,
    )

    @Test
    fun viewerItemsSameContentDetectsSameSizeDatasetChanges() {
        val p = pages(4)
        val a = ViewerItem.SinglePage(p[0])
        val b = ViewerItem.SinglePage(p[1])
        val c = ViewerItem.SinglePage(p[2])
        val d = ViewerItem.SinglePage(p[3])

        val first = listOf(a, b, c, d)
        // Fresh list, same page handles -> same content (no needless re-bind/scroll reset).
        assertTrue(viewerItemsSameContent(first, listOf(a, b, c, d)))
        assertTrue(viewerItemsSameContent(first, first))

        // Same size, reordered -> different.
        assertFalse(viewerItemsSameContent(first, listOf(b, a, c, d)))
        // Same size, spread grouping changed -> different.
        val spread = listOf(ViewerItem.SpreadPage(p[0], p[1]), c, d)
        val spreadPairingChanged = listOf(ViewerItem.SpreadPage(p[0], p[2]), b, d)
        assertFalse(viewerItemsSameContent(spread, spreadPairingChanged))
        // Same size, one page replaced with a new instance -> different.
        val replacement = MangaPage.fromDim(PageDimDto(idx = 1, width = 1000, height = 1400))
        assertFalse(viewerItemsSameContent(first, listOf(a, ViewerItem.SinglePage(replacement), c, d)))
        // Different size -> different.
        assertFalse(viewerItemsSameContent(first, listOf(a, b, c)))
        // Single vs Spread at same position -> different.
        assertFalse(viewerItemsSameContent(listOf(a, b), listOf(ViewerItem.SpreadPage(p[0], p[1]), b)))
        // RTL spread order is significant (first/second swapped).
        assertFalse(
            viewerItemsSameContent(
                listOf(ViewerItem.SpreadPage(p[0], p[1])),
                listOf(ViewerItem.SpreadPage(p[1], p[0])),
            ),
        )
    }

    @Test
    fun buildViewerItemsHasNoStaticTransitionCardsAndHonorsRtlSpreadOrder() {
        val p = pages(5)
        val m = manifest(
            pageCount = 5,
            coverAlone = listOf(listOf(0), listOf(1, 2), listOf(3, 4)),
            noCover = listOf(listOf(0, 1), listOf(2, 3)),
        )

        val ltr = buildViewerItems(p, m, useSpreads = true, coverAlone = true, isRtl = false)
        assertEquals(3, ltr.size)
        assertTrue(ltr[0] is ViewerItem.SinglePage)
        val spread = ltr[1] as ViewerItem.SpreadPage
        assertEquals(1, spread.first.index)
        assertEquals(2, spread.second.index)
        // Only SinglePage/SpreadPage exist -- static WorkTransition cards are gone.
        assertTrue(ltr.all { it is ViewerItem.SinglePage || it is ViewerItem.SpreadPage })

        val rtl = buildViewerItems(p, m, useSpreads = true, coverAlone = true, isRtl = true)
        val rtlSpread = rtl[1] as ViewerItem.SpreadPage
        assertEquals(2, rtlSpread.first.index)
        assertEquals(1, rtlSpread.second.index)

        val noCover = buildViewerItems(p, m, useSpreads = true, coverAlone = false, isRtl = false)
        assertEquals(2, noCover.size)
        val firstPair = noCover[0] as ViewerItem.SpreadPage
        assertEquals(0, firstPair.first.index)
        assertEquals(1, firstPair.second.index)

        // Wide-screen spreads off -> every page is a single.
        val singles = buildViewerItems(p, m, useSpreads = false, coverAlone = true, isRtl = true)
        assertEquals(5, singles.size)
        assertTrue(singles.all { it is ViewerItem.SinglePage })

        // Manifest without pair data falls back to singles even when spreads are requested.
        val emptyPairs = buildViewerItems(p, manifest(pageCount = 5), useSpreads = true, coverAlone = true, isRtl = false)
        assertEquals(5, emptyPairs.size)
        assertTrue(emptyPairs.all { it is ViewerItem.SinglePage })
    }

    @Test
    fun webtoonStripPlannerBudgetsRgb565AtTwoBytesPerPixel() {
        // 1600px wide source -> row = 1600 * 2 = 3200 bytes; 4 MiB / 3200 = 1310 rows.
        val plan = WebtoonStripPlanner.plan(srcWidth = 1600, srcHeight = 20000, maxWidth = 1080)
        assertNotNull(plan)
        assertEquals(1, plan!!.sampleSize)
        assertEquals(1600, plan.effectiveWidth)
        assertEquals(1310, plan.stripSourceHeight)
        // The previous ARGB_8888 assumption (4 bytes/px) produced ~655 rows for the same page.
        assertNotEquals(655, plan.stripSourceHeight)
    }

    @Test
    fun webtoonStripPlannerAppliesSamplingAndScalesStripHeightBackToSourceRows() {
        // 4000px wide source with maxWidth 1080 -> sample 2 -> effective 2000px.
        // row = 2000 * 2 = 4000 bytes; 4 MiB / 4000 = 1048 rows; * sample 2 = 2096 source rows.
        val plan = WebtoonStripPlanner.plan(srcWidth = 4000, srcHeight = 12000, maxWidth = 1080)
        assertNotNull(plan)
        assertEquals(2, plan!!.sampleSize)
        assertEquals(2000, plan.effectiveWidth)
        assertEquals(2096, plan.stripSourceHeight)
    }

    @Test
    fun webtoonStripPlannerClampsSmallImagesAndRejectsInvalidInputs() {
        // Tiny image (< MIN_STRIP_SOURCE_HEIGHT): must clamp to the source height and never throw.
        val tiny = WebtoonStripPlanner.plan(srcWidth = 100, srcHeight = 100, maxWidth = 1080)
        assertNotNull(tiny)
        assertEquals(100, tiny!!.stripSourceHeight)
        assertEquals(100, tiny.effectiveWidth)

        // Strip height can never exceed the source height.
        val short = WebtoonStripPlanner.plan(srcWidth = 800, srcHeight = 700, maxWidth = 1080)
        assertEquals(700, short!!.stripSourceHeight)

        // Tiny byte budget floors at the minimum strip height (bounded by source height).
        val floored = WebtoonStripPlanner.plan(
            srcWidth = 1000,
            srcHeight = 10000,
            maxWidth = 1080,
            targetStripBytes = 1000L,
            bytesPerPixel = 2L,
        )
        assertEquals(WebtoonStripPlanner.MIN_STRIP_SOURCE_HEIGHT, floored!!.stripSourceHeight)

        assertNull(WebtoonStripPlanner.plan(srcWidth = 0, srcHeight = 100, maxWidth = 1080))
        assertNull(WebtoonStripPlanner.plan(srcWidth = 100, srcHeight = 0, maxWidth = 1080))
        assertNull(WebtoonStripPlanner.plan(srcWidth = 100, srcHeight = 100, maxWidth = 0))
        assertNull(WebtoonStripPlanner.plan(srcWidth = 100, srcHeight = 100, maxWidth = 1080, targetStripBytes = 0))
    }
}
