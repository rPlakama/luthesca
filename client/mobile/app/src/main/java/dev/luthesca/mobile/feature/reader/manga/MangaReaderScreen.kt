package dev.luthesca.mobile.feature.reader.manga

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaReadingMode
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.buildViewerItems
import dev.luthesca.mobile.feature.reader.manga.navigation.NavigationRegion
import dev.luthesca.mobile.feature.reader.manga.navigation.TapZonePreset
import dev.luthesca.mobile.feature.reader.manga.navigation.TappingInvertMode
import dev.luthesca.mobile.feature.reader.manga.navigation.ViewerNavigation
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import dev.luthesca.mobile.feature.reader.manga.viewer.pager.PagerViewer
import dev.luthesca.mobile.feature.reader.manga.viewer.webtoon.WebtoonViewer
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget
import dev.luthesca.mobile.feature.reader.shared.ReaderWindowEffects
import dev.luthesca.mobile.feature.reader.shared.StretchyChapterEdgeOverlay
import dev.luthesca.mobile.feature.reader.shared.compactPullLabel
import dev.luthesca.mobile.feature.reader.shared.handleReaderKeyEvent
import dev.luthesca.mobile.feature.reader.shared.rememberChapterEdgePullState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.theme.LuthescaTheme

/**
 * Fixed-page / Manga reader shell (LTR, RTL, vertical paged, webtoon, continuous-vertical).
 *
 * Responsibilities kept in this file (see sibling files for the rest):
 * - `MangaReaderViewModel.kt` — immutable UI state, page loading lifecycle, progress reporting, bookmarks.
 * - `MangaReaderChrome.kt` — HUD bars, settings sheet, content tint/dim overlay, tap-zone guide,
 *   color-filter builder and mode options.
 * - Here: theme, shared `ReaderWindowEffects` (immersive system bars + brightness + keep-screen-on),
 *   viewer selection, keyboard/volume-key routing, edge-pull neighbor hand-off (`?page=last`),
 *   snackbar hosting and overlay composition.
 */
@Composable
fun MangaReaderScreen(
    workId: String,
    initialPage: Int,
    onBack: () -> Unit,
    onOpenNeighborWork: (String, Boolean) -> Unit,
    /**
     * PDF `pages` → `text` switch: receives the 1-based synthetic text chapter containing the
     * current page. Null for non-PDF callers.
     */
    onSwitchToText: ((Int) -> Unit)? = null,
    viewModel: MangaReaderViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val prefs by viewModel.prefsFlow.collectAsStateWithLifecycle(initialValue = MangaReaderPrefs())
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val config = LocalConfiguration.current
    val haptics = LocalHapticFeedback.current
    val focusRequester = remember { FocusRequester() }
    val pullState = rememberChapterEdgePullState()
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(workId, initialPage) {
        pullState.reset()
        viewModel.loadWork(workId, initialPage)
    }

    LaunchedEffect(Unit) {
        viewModel.messages.collect { message ->
            snackbarHostState.currentSnackbarData?.dismiss()
            snackbarHostState.showSnackbar(message)
        }
    }

    // Immersive system bars (hidden while the HUD is collapsed), custom brightness and
    // keep-screen-on, matching the Novel reader. Fixed-page manga always renders on black,
    // so status/navigation bar icons stay light.
    ReaderWindowEffects(
        hudVisible = state.hudVisible,
        customBrightness = prefs.customBrightness,
        keepScreenOn = prefs.keepScreenOn,
        lightSystemBars = false,
    )

    val readingMode = remember(prefs.defaultMode, state.manifest?.readingDirection) {
        MangaReadingMode.fromPrefOrManifest(prefs.defaultMode, state.manifest?.readingDirection)
    }

    val isWideScreen = config.screenWidthDp >= 600
    val useSpreads = !readingMode.isWebtoon && isWideScreen && prefs.doublePageSpreadsOnWide
    val isVerticalMode = readingMode.isWebtoon ||
        prefs.defaultMode == "VERTICAL" ||
        prefs.defaultMode == "CONTINUOUS_VERTICAL"

    val viewerItems: List<ViewerItem> = remember(
        state.pages,
        state.manifest,
        useSpreads,
        prefs.coverAloneInSpread,
        readingMode.isReversed,
    ) {
        val manifest = state.manifest ?: return@remember emptyList()
        buildViewerItems(
            pages = state.pages,
            manifest = manifest,
            useSpreads = useSpreads,
            coverAlone = prefs.coverAloneInSpread,
            isRtl = readingMode.isReversed,
        )
    }

    // PDF pages → reflowable-text switch (only shown for PDF works when the host wires navigation).
    val pdfSwitchCallback = onSwitchToText
    val switchToText: (() -> Unit)? = if (state.isPdf && pdfSwitchCallback != null) {
        { pdfSwitchCallback(viewModel.targetTextChapter()) }
    } else {
        null
    }

    val prevPullTarget = remember(state.prevWork) {
        val prev = state.prevWork
        if (prev != null) {
            ChapterPullTarget(
                label = compactPullLabel(title = prev.title, fallback = "Previous"),
                isAvailable = true,
            )
        } else {
            ChapterPullTarget(label = "Start", isAvailable = false)
        }
    }

    val nextPullTarget = remember(state.nextWork) {
        val next = state.nextWork
        if (next != null) {
            ChapterPullTarget(
                label = compactPullLabel(title = next.title, fallback = "Next"),
                isAvailable = true,
            )
        } else {
            ChapterPullTarget(label = "Finished", isAvailable = false)
        }
    }

    /**
     * Neighbor volume hand-off:
     * - Edge-pull backward passes `landAtEndOnPrev = true` → `?page=last` (last page of prev volume).
     * - Edge-pull forward / explicit HUD jumps land on page 0 of the target volume.
     */
    fun openNeighbor(direction: ChapterPullDirection, landAtEndOnPrev: Boolean) {
        val neighbor = if (direction == ChapterPullDirection.PREV) state.prevWork else state.nextWork
        if (neighbor != null) {
            viewModel.flushProgressOnExit()
            onOpenNeighborWork(neighbor.id, direction == ChapterPullDirection.PREV && landAtEndOnPrev)
        }
    }

    val viewer: MangaViewer = remember(readingMode) {
        when (readingMode) {
            MangaReadingMode.LTR -> PagerViewer(isHorizontal = true, isReversed = false)
            MangaReadingMode.RTL -> PagerViewer(isHorizontal = true, isReversed = true)
            MangaReadingMode.VERTICAL -> PagerViewer(isHorizontal = false, isReversed = false)
            MangaReadingMode.WEBTOON -> WebtoonViewer(isContinuous = true)
            MangaReadingMode.CONTINUOUS_VERTICAL -> WebtoonViewer(isContinuous = false)
        }
    }

    val pageColorFilter = remember(prefs.grayscale, prefs.invertColors) {
        buildPageColorFilter(prefs.grayscale, prefs.invertColors)
    }

    LaunchedEffect(Unit) {
        runCatching { focusRequester.requestFocus() }
    }
    LaunchedEffect(state.hudVisible) {
        if (!state.hudVisible) {
            runCatching { focusRequester.requestFocus() }
        }
    }

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = uiPrefs.effectiveSeedColor(state.coverSeed),
    ) {
        val spatialSpec = MaterialTheme.motionScheme.defaultSpatialSpec<IntOffset>()
        val effectsSpec = MaterialTheme.motionScheme.defaultEffectsSpec<Float>()
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black)
                .focusRequester(focusRequester)
                .focusable()
                .onPreviewKeyEvent { event ->
                    handleReaderKeyEvent(
                        event = event,
                        volumeKeysEnabled = prefs.volumeKeysEnabled,
                        hudVisible = state.hudVisible,
                        invertVolumeKeys = prefs.volumeKeysInverted,
                        onForward = { viewer.moveForward() },
                        onBackward = { viewer.moveBackward() },
                    )
                },
        ) {
            when {
                state.isLoading -> ExpressiveLoadingState(label = "Loading pages…")
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.retryLoad(workId, initialPage) },
                )

                else -> {
                    CompositionLocalProvider(LocalPageColorFilter provides pageColorFilter) {
                        key(viewer) {
                            viewer.Content(
                                items = viewerItems,
                                initialPageIndex = state.currentPageIndex,
                                prefs = prefs,
                                pullState = pullState,
                                prevTarget = prevPullTarget,
                                nextTarget = nextPullTarget,
                                onPageChanged = viewModel::onPageChanged,
                                onTapNormalized = { nx, ny ->
                                    if (state.showTapZoneGuide) {
                                        viewModel.toggleTapZoneGuide()
                                    } else {
                                        val action = ViewerNavigation.resolveAction(
                                            nx = nx,
                                            ny = ny,
                                            preset = TapZonePreset.fromName(prefs.tapZonePreset),
                                            invertMode = TappingInvertMode.fromName(prefs.invertTapping),
                                            isRtl = readingMode.isReversed,
                                        )
                                        when (action) {
                                            NavigationRegion.MENU -> viewModel.toggleHud()
                                            NavigationRegion.NEXT -> viewer.moveForward()
                                            NavigationRegion.PREV -> viewer.moveBackward()
                                            else -> viewModel.toggleHud()
                                        }
                                    }
                                },
                                onRetryPage = viewModel::retryPage,
                                onCommitChapterPull = { dir -> openNeighbor(dir, landAtEndOnPrev = true) },
                                modifier = Modifier.fillMaxSize(),
                            )
                        }
                    }

                    // Mihon-style brightness dim & warm-night tint overlay (content only).
                    ReaderContentOverlay(
                        customBrightness = prefs.customBrightness,
                        warmTintEnabled = prefs.warmTintEnabled,
                        warmTintAlpha = prefs.warmTintAlpha,
                    )

                    // Shared Material You 3 stretchy predictive-back chapter transition arrow.
                    StretchyChapterEdgeOverlay(
                        state = pullState,
                        hudVisible = state.hudVisible,
                    )

                    if (state.showTapZoneGuide) {
                        TapZoneOverlayGuide(
                            preset = TapZonePreset.fromName(prefs.tapZonePreset),
                            modifier = Modifier.fillMaxSize(),
                        )
                    }

                    // Page indicator pill when the HUD is hidden (solid M3 surfaceContainer pill).
                    if (prefs.showPageIndicator && !state.hudVisible && state.pages.isNotEmpty()) {
                        Surface(
                            color = MaterialTheme.colorScheme.surfaceContainer,
                            contentColor = MaterialTheme.colorScheme.onSurface,
                            shape = RoundedCornerShape(999.dp),
                            tonalElevation = 3.dp,
                            modifier = Modifier
                                .align(Alignment.BottomCenter)
                                .navigationBarsPadding()
                                .displayCutoutPadding()
                                .padding(bottom = 12.dp),
                        ) {
                            Text(
                                text = "${state.currentPageIndex + 1} / ${state.pages.size}",
                                style = MaterialTheme.typography.labelMedium,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                            )
                        }
                    }

                    AnimatedVisibility(
                        visible = state.hudVisible,
                        enter = slideInVertically(animationSpec = spatialSpec) { -it } + fadeIn(effectsSpec),
                        exit = slideOutVertically(animationSpec = spatialSpec) { -it } + fadeOut(effectsSpec),
                        modifier = Modifier.align(Alignment.TopCenter),
                    ) {
                        MangaTopHud(
                            title = state.title,
                            onBack = onBack,
                            onBookmark = viewModel::addBookmark,
                            onSwitchToText = switchToText,
                        )
                    }

                    AnimatedVisibility(
                        visible = state.hudVisible,
                        enter = slideInVertically(animationSpec = spatialSpec) { it } + fadeIn(effectsSpec),
                        exit = slideOutVertically(animationSpec = spatialSpec) { it } + fadeOut(effectsSpec),
                        modifier = Modifier.align(Alignment.BottomCenter),
                    ) {
                        MangaBottomHud(
                            state = state,
                            prefs = prefs,
                            readingMode = readingMode,
                            onScrubPage = { target ->
                                if (target != state.currentPageIndex) {
                                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                    viewer.jumpToPage(target)
                                    viewModel.onPageChanged(target)
                                }
                            },
                            onPrevWork = { openNeighbor(ChapterPullDirection.PREV, landAtEndOnPrev = false) },
                            onNextWork = { openNeighbor(ChapterPullDirection.NEXT, landAtEndOnPrev = false) },
                            onToggleVertical = {
                                viewModel.updatePrefs {
                                    it.copy(defaultMode = if (isVerticalMode) "LTR" else "WEBTOON")
                                }
                            },
                            onToggleCrop = { viewModel.updatePrefs { it.copy(cropBorders = !it.cropBorders) } },
                            onShowTapZones = viewModel::toggleTapZoneGuide,
                            onOpenSettings = { viewModel.setSettingsOpen(true) },
                        )
                    }

                    SnackbarHost(
                        hostState = snackbarHostState,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .navigationBarsPadding()
                            .displayCutoutPadding()
                            .padding(bottom = if (state.hudVisible) 180.dp else 12.dp),
                    )
                }
            }
        }

        if (state.showSettings) {
            MangaSettingsSheet(
                prefs = prefs,
                onDismiss = { viewModel.setSettingsOpen(false) },
                onUpdate = viewModel::updatePrefs,
                onSwitchToText = switchToText,
            )
        }
    }
}
