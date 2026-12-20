package dev.luthesca.mobile

import dev.luthesca.mobile.feature.reader.manga.loader.LuthescaPageLoader
import dev.luthesca.mobile.feature.reader.manga.navigation.NavigationRegion
import dev.luthesca.mobile.feature.reader.manga.navigation.TapZonePreset
import dev.luthesca.mobile.feature.reader.manga.navigation.TappingInvertMode
import dev.luthesca.mobile.feature.reader.manga.navigation.ViewerNavigation
import org.junit.Assert.assertEquals
import org.junit.Test

class MangaReaderLogicTest {

    @Test
    fun pageLoaderPrioritizesCurrentThenNextThenPrevThenWindow() {
        val order = LuthescaPageLoader.computePriorityOrder(currentIndex = 10, totalPages = 30)
        assertEquals(listOf(10, 11, 9, 12, 13, 14, 15, 8), order)
    }

    @Test
    fun pageLoaderClampsAtBounds() {
        assertEquals(listOf(0, 1, 2, 3, 4, 5), LuthescaPageLoader.computePriorityOrder(0, 10))
        assertEquals(listOf(4, 3, 2), LuthescaPageLoader.computePriorityOrder(4, 5))
        assertEquals(emptyList<Int>(), LuthescaPageLoader.computePriorityOrder(0, 0))
    }

    @Test
    fun tapZoneRightAndLeftFlipsInRtl() {
        val ltrLeft = ViewerNavigation.resolveAction(0.1f, 0.5f, TapZonePreset.RIGHT_AND_LEFT, isRtl = false)
        val rtlLeft = ViewerNavigation.resolveAction(0.1f, 0.5f, TapZonePreset.RIGHT_AND_LEFT, isRtl = true)
        val center = ViewerNavigation.resolveAction(0.5f, 0.5f, TapZonePreset.RIGHT_AND_LEFT, isRtl = false)

        assertEquals(NavigationRegion.PREV, ltrLeft)
        assertEquals(NavigationRegion.NEXT, rtlLeft)
        assertEquals(NavigationRegion.MENU, center)
    }

    @Test
    fun tapZoneHorizontalInvertSwapsActions() {
        val normal = ViewerNavigation.resolveAction(0.1f, 0.5f, TapZonePreset.RIGHT_AND_LEFT, TappingInvertMode.NONE)
        val inverted = ViewerNavigation.resolveAction(0.1f, 0.5f, TapZonePreset.RIGHT_AND_LEFT, TappingInvertMode.HORIZONTAL)
        assertEquals(NavigationRegion.PREV, normal)
        assertEquals(NavigationRegion.NEXT, inverted)
    }

    @Test
    fun disabledPresetAlwaysOpensMenu() {
        assertEquals(
            NavigationRegion.MENU,
            ViewerNavigation.resolveAction(0.95f, 0.95f, TapZonePreset.DISABLED),
        )
    }
}
