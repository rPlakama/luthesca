package dev.luthesca.mobile.feature.reader.novel

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget
import dev.luthesca.mobile.feature.reader.shared.ReaderWindowEffects
import dev.luthesca.mobile.feature.reader.shared.StretchyChapterEdgeOverlay
import dev.luthesca.mobile.feature.reader.shared.compactPullLabel
import dev.luthesca.mobile.feature.reader.shared.rememberChapterEdgePullState
import dev.luthesca.mobile.feature.reader.shared.resolveReadableNeighborChapter
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import dev.luthesca.mobile.ui.theme.ReadingMonoFontFamily
import dev.luthesca.mobile.ui.theme.ReadingSansFontFamily
import dev.luthesca.mobile.ui.theme.ReadingSerifFontFamily
import kotlinx.coroutines.launch
import kotlin.math.abs

/**
 * Novel / AO3 reader shell.
 *
 * Responsibilities kept in this file (see sibling files for the rest):
 * - `NovelReaderViewModel.kt` — immutable UI state, progress sync, search, highlights CRUD, prefs.
 * - `NovelReaderBodies.kt` — continuous scroll + paginated renderers and block rendering.
 * - `NovelReaderChrome.kt` — HUD bars, drawer tabs, find bar, highlight editor, settings sheet.
 * - Here: theme/palette selection, immersive window effects, drawer + edge-pull navigation
 *   (including seamless multi-volume hand-off through `onOpenNeighborWork`), HUD/search/snackbar
 *   composition and bottom-sheet hosting.
 */
@Composable
fun NovelReaderScreen(
    workId: String,
    initialChapter: Int,
    onBack: () -> Unit,
    source: String = "local",
    initialOriginal: Boolean = false,
    initialFromEnd: Boolean = false,
    onOpenNeighborWork: ((String, Boolean) -> Unit)? = null,
    /**
     * PDF `text` → `pages` switch: receives the 0-based fixed page to open for the current
     * synthetic text chapter. Null for AO3 / non-PDF callers.
     */
    onSwitchToFixedPages: ((Int) -> Unit)? = null,
    viewModel: NovelReaderViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val prefs by viewModel.prefsFlow.collectAsStateWithLifecycle(initialValue = NovelReaderPrefs())
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val pullState = rememberChapterEdgePullState()
    val snackbarHostState = remember { SnackbarHostState() }
    var drawerTab by remember { mutableIntStateOf(0) }

    LaunchedEffect(workId, source, initialOriginal, initialFromEnd) {
        pullState.reset()
        viewModel.openWork(workId, initialChapter, source, initialOriginal, initialFromEnd)
    }

    // System back closes the in-chapter find bar first (instead of leaving the reader).
    BackHandler(enabled = state.searchOpen) {
        viewModel.closeSearch()
    }

    // One-shot reader messages (bookmark / translation / highlight failures) as Snackbars.
    LaunchedEffect(Unit) {
        viewModel.messages.collect { message ->
            snackbarHostState.currentSnackbarData?.dismiss()
            snackbarHostState.showSnackbar(message)
        }
    }

    // Blank-chapter skipping consistent with the Web reader: only skip wordCount == 0 chapters
    // when the work actually reports word counts, so front/back matter never traps the pull edge.
    val prevChapter = remember(state.chapters, state.chapterIdx) {
        resolveReadableNeighborChapter(state.chapters, state.chapterIdx, -1)
    }
    val nextChapter = remember(state.chapters, state.chapterIdx) {
        resolveReadableNeighborChapter(state.chapters, state.chapterIdx, +1)
    }
    // PDF text → fixed-pages switch (only shown for PDF works when the host wires navigation).
    val pdfSwitchCallback = onSwitchToFixedPages
    val switchToFixedPages: (() -> Unit)? = if (state.isPdf && pdfSwitchCallback != null) {
        { pdfSwitchCallback(viewModel.targetFixedPage()) }
    } else {
        null
    }

    val prevWork = state.prevWork
    val nextWork = state.nextWork
    val prevPullTarget = remember(prevChapter, prevWork, onOpenNeighborWork) {
        when {
            prevChapter != null -> ChapterPullTarget(
                label = compactPullLabel(chapterIdx = prevChapter.idx, title = prevChapter.displayTitle, fallback = "Previous"),
                isAvailable = true,
            )

            prevWork != null && onOpenNeighborWork != null -> ChapterPullTarget(
                label = compactPullLabel(title = prevWork.title, fallback = "Prev volume"),
                isAvailable = true,
            )

            else -> ChapterPullTarget(label = "Start", isAvailable = false)
        }
    }
    val nextPullTarget = remember(nextChapter, nextWork, onOpenNeighborWork) {
        when {
            nextChapter != null -> ChapterPullTarget(
                label = compactPullLabel(chapterIdx = nextChapter.idx, title = nextChapter.displayTitle, fallback = "Next"),
                isAvailable = true,
            )

            nextWork != null && onOpenNeighborWork != null -> ChapterPullTarget(
                label = compactPullLabel(title = nextWork.title, fallback = "Next volume"),
                isAvailable = true,
            )

            else -> ChapterPullTarget(label = "Finished", isAvailable = false)
        }
    }

    /**
     * Shared chapter/volume navigation:
     * - Edge-pull commits pass `landAtEndOnPrev = true` so backward pulls land at the END of the
     *   previous chapter or previous volume (`?pos=end` hand-off); forward pulls land at the START.
     * - Explicit HUD / keyboard / tap-zone jumps pass `false` and always land at the start.
     */
    fun navigateAdjacent(direction: ChapterPullDirection, landAtEndOnPrev: Boolean) {
        when (direction) {
            ChapterPullDirection.PREV -> {
                val prev = prevChapter
                if (prev != null) {
                    viewModel.goToChapter(prev.idx, landAtEnd = landAtEndOnPrev)
                } else {
                    val previousWork = state.prevWork
                    if (previousWork != null && onOpenNeighborWork != null) {
                        viewModel.flushProgressOnExit()
                        onOpenNeighborWork(previousWork.id, landAtEndOnPrev)
                    }
                }
            }

            ChapterPullDirection.NEXT -> {
                val next = nextChapter
                if (next != null) {
                    viewModel.goToChapter(next.idx, landAtEnd = false)
                } else {
                    val followingWork = state.nextWork
                    if (followingWork != null && onOpenNeighborWork != null) {
                        viewModel.flushProgressOnExit()
                        onOpenNeighborWork(followingWork.id, false)
                    }
                }
            }
        }
    }

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = uiPrefs.effectiveSeedColor(state.coverSeed),
    ) {
        // Aligned with client/web/css/tokens.css reading presets + Material You / Per-Series option.
        val palette = novelPalette(prefs.theme)
        val lightSystemBars = palette.background.luminance() > 0.5f

        val fontFamily = when (prefs.fontFamily) {
            "SERIF" -> ReadingSerifFontFamily
            "SANS" -> ReadingSansFontFamily
            "MONO" -> ReadingMonoFontFamily
            else -> FontFamily.Default
        }

        val bodyStyle = remember(fontFamily, prefs.fontSizeSp, prefs.lineHeightMultiplier, palette.text, prefs.justifyText) {
            TextStyle(
                fontFamily = fontFamily,
                fontSize = prefs.fontSizeSp.sp,
                lineHeight = (prefs.fontSizeSp * prefs.lineHeightMultiplier).sp,
                color = palette.text,
                textAlign = if (prefs.justifyText) TextAlign.Justify else TextAlign.Start,
            )
        }
        val headingStyle = remember(bodyStyle, prefs.fontSizeSp) {
            bodyStyle.copy(
                fontSize = (prefs.fontSizeSp * 1.35f).sp,
                lineHeight = (prefs.fontSizeSp * 1.35f * 1.25f).sp,
                fontWeight = FontWeight.Bold,
                textAlign = TextAlign.Start,
            )
        }

        val slotColors = rememberAnnotationSlotColors()
        val annotationRanges = remember(state.annotations, state.chapterIdx) {
            state.annotationsForCurrentChapter
        }
        val spatialSpec = MaterialTheme.motionScheme.defaultSpatialSpec<IntOffset>()
        val effectsSpec = MaterialTheme.motionScheme.defaultEffectsSpec<Float>()

        // Shared immersive bars + keep-screen-on + custom brightness + status-bar icon contrast.
        ReaderWindowEffects(
            hudVisible = state.hudVisible,
            customBrightness = prefs.customBrightness,
            keepScreenOn = prefs.keepScreenOn,
            lightSystemBars = lightSystemBars,
        )

        ModalNavigationDrawer(
            drawerState = drawerState,
            // Prevent the drawer edge-drag from hijacking HorizontalPager edge-pulls / page turns.
            gesturesEnabled = drawerState.isOpen,
            drawerContent = {
                ModalDrawerSheet {
                    NovelChapterDrawerContent(
                        state = state,
                        drawerTab = drawerTab,
                        onSelectTab = { drawerTab = it },
                        onSelectChapter = { chapterIdx ->
                            viewModel.goToChapter(chapterIdx)
                            scope.launch { drawerState.close() }
                        },
                        onSelectBookmark = { bookmark ->
                            viewModel.goToChapter(bookmark.chapterIdx, bookmark.blockIdx, bookmark.charOffset)
                            scope.launch { drawerState.close() }
                        },
                        onDeleteBookmark = viewModel::deleteBookmark,
                        onJumpAnnotation = { annotation ->
                            viewModel.goToChapter(annotation.chapterIdx, annotation.startBlock, annotation.startOffset)
                            scope.launch { drawerState.close() }
                        },
                        onEditAnnotation = { annotationId ->
                            viewModel.openAnnotationEditor(annotationId)
                            scope.launch { drawerState.close() }
                        },
                        onDeleteAnnotation = viewModel::deleteAnnotation,
                        slotColors = slotColors,
                    )
                }
            },
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(palette.background),
            ) {
                when {
                    state.isLoading -> ExpressiveLoadingState(label = "Loading chapter…")
                    state.error != null -> ErrorRetryState(
                        message = state.error.orEmpty(),
                        onRetry = viewModel::retryChapter,
                    )

                    prefs.layoutMode == "SCROLL" -> NovelScrollBody(
                        state = state,
                        prefs = prefs,
                        palette = palette,
                        bodyStyle = bodyStyle,
                        headingStyle = headingStyle,
                        pullState = pullState,
                        prevTarget = prevPullTarget,
                        nextTarget = nextPullTarget,
                        annotationRanges = annotationRanges,
                        slotColors = slotColors,
                        onToggleHud = viewModel::toggleHud,
                        onAnchorChanged = viewModel::onAnchorChanged,
                        onLongPressBlock = viewModel::openAnnotationForBlock,
                        onPrevChapter = { navigateAdjacent(ChapterPullDirection.PREV, landAtEndOnPrev = false) },
                        onNextChapter = { navigateAdjacent(ChapterPullDirection.NEXT, landAtEndOnPrev = false) },
                        onCommitChapterPull = { dir -> navigateAdjacent(dir, landAtEndOnPrev = true) },
                    )

                    else -> NovelPaginatedBody(
                        state = state,
                        prefs = prefs,
                        palette = palette,
                        bodyStyle = bodyStyle,
                        headingStyle = headingStyle,
                        pullState = pullState,
                        prevTarget = prevPullTarget,
                        nextTarget = nextPullTarget,
                        annotationRanges = annotationRanges,
                        slotColors = slotColors,
                        onToggleHud = viewModel::toggleHud,
                        onAnchorChanged = viewModel::onAnchorChanged,
                        onLongPressBlock = viewModel::openAnnotationForBlock,
                        onPrevChapter = { navigateAdjacent(ChapterPullDirection.PREV, landAtEndOnPrev = false) },
                        onNextChapter = { navigateAdjacent(ChapterPullDirection.NEXT, landAtEndOnPrev = false) },
                        onCommitChapterPull = { dir -> navigateAdjacent(dir, landAtEndOnPrev = true) },
                    )
                }

                StretchyChapterEdgeOverlay(
                    state = pullState,
                    hudVisible = state.hudVisible,
                )

                // Custom negative brightness dim (content grading, not chrome).
                if (prefs.customBrightness < 0) {
                    Canvas(modifier = Modifier.fillMaxSize()) {
                        drawRect(Color.Black.copy(alpha = (abs(prefs.customBrightness) / 100f).coerceIn(0f, 0.75f)))
                    }
                }

                // Expressive Animated Top HUD (solid M3 surfaceContainer; hidden while searching).
                AnimatedVisibility(
                    visible = state.hudVisible && !state.searchOpen,
                    enter = slideInVertically(animationSpec = spatialSpec) { -it } + fadeIn(effectsSpec),
                    exit = slideOutVertically(animationSpec = spatialSpec) { -it } + fadeOut(effectsSpec),
                    modifier = Modifier.align(Alignment.TopCenter),
                ) {
                    NovelTopHud(
                        state = state,
                        onBack = onBack,
                        onTranslate = viewModel::translateCurrentChapter,
                        onAddBookmark = viewModel::addBookmark,
                        onOpenSearch = viewModel::openSearch,
                        onOpenDrawer = { scope.launch { drawerState.open() } },
                    )
                }

                // Expressive Animated Bottom HUD (solid M3 surfaceContainer).
                AnimatedVisibility(
                    visible = state.hudVisible && !state.searchOpen,
                    enter = slideInVertically(animationSpec = spatialSpec) { it } + fadeIn(effectsSpec),
                    exit = slideOutVertically(animationSpec = spatialSpec) { it } + fadeOut(effectsSpec),
                    modifier = Modifier.align(Alignment.BottomCenter),
                ) {
                    NovelBottomHud(
                        state = state,
                        prefs = prefs,
                        prevEnabled = prevPullTarget.isAvailable,
                        nextEnabled = nextPullTarget.isAvailable,
                        onPrev = { navigateAdjacent(ChapterPullDirection.PREV, landAtEndOnPrev = false) },
                        onNext = { navigateAdjacent(ChapterPullDirection.NEXT, landAtEndOnPrev = false) },
                        onToggleLayout = {
                            val isVertical = prefs.layoutMode == "SCROLL"
                            viewModel.updatePrefs {
                                it.copy(layoutMode = if (isVertical) "PAGINATED" else "SCROLL")
                            }
                        },
                        onOpenSettings = { viewModel.setSettingsOpen(true) },
                        onSwitchToFixedPages = switchToFixedPages,
                    )
                }

                // In-chapter find bar, lifted above the IME and navigation bar.
                if (state.searchOpen) {
                    NovelSearchBar(
                        query = state.searchQuery,
                        matchCount = state.searchMatches.size,
                        activeMatchPosition = if (state.activeMatchIndex >= 0) state.activeMatchIndex + 1 else 0,
                        onQueryChange = viewModel::updateSearchQuery,
                        onNext = viewModel::nextSearchMatch,
                        onPrevious = viewModel::previousSearchMatch,
                        onClose = viewModel::closeSearch,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .navigationBarsPadding()
                            .imePadding()
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }

                SnackbarHost(
                    hostState = snackbarHostState,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .displayCutoutPadding()
                        .padding(bottom = if (state.hudVisible || state.searchOpen) 88.dp else 12.dp),
                )
            }
        }

        if (state.showSettings) {
            NovelSettingsSheet(
                prefs = prefs,
                showOriginal = state.showOriginal,
                onSetShowOriginal = viewModel::setShowOriginal,
                onTranslateChapter = viewModel::translateCurrentChapter,
                onDismiss = { viewModel.setSettingsOpen(false) },
                onUpdate = viewModel::updatePrefs,
            )
        }

        state.annotationEditor?.let { editor ->
            NovelAnnotationEditorSheet(
                editor = editor,
                slotColors = slotColors,
                bodyStyle = bodyStyle,
                onDismiss = viewModel::dismissAnnotationEditor,
                onSave = viewModel::saveAnnotation,
                onDelete = editor.annotationId?.let { id -> { viewModel.deleteAnnotation(id) } },
            )
        }
    }
}

/** Reading-preset palettes matching `client/web/css/tokens.css`, falling back to Material You roles. */
@Composable
private fun novelPalette(theme: String): NovelPalette = when (theme) {
    "WARM_PAPER" -> NovelPalette(Color(0xFFFAF6EE), Color(0xFF231F1A), Color(0xFF6B6257))
    "SEPIA" -> NovelPalette(Color(0xFFF3E7D3), Color(0xFF332619), Color(0xFF6F5943))
    "SOFT_SAGE" -> NovelPalette(Color(0xFFEAF0E6), Color(0xFF1F2B21), Color(0xFF546657))
    "DEEP_SLATE", "DARK" -> NovelPalette(Color(0xFF171A21), Color(0xFFE4E7EE), Color(0xFF9EA6B8))
    "OLED" -> NovelPalette(Color(0xFF000000), Color(0xFFDCDCDC), Color(0xFF8C8C8C))
    else -> NovelPalette(
        MaterialTheme.colorScheme.background,
        MaterialTheme.colorScheme.onBackground,
        MaterialTheme.colorScheme.onSurfaceVariant,
    )
}
