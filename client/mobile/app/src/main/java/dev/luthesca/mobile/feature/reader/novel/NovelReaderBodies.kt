package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPage
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPageItem
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPaginator
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgePullState
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget
import dev.luthesca.mobile.feature.reader.shared.handleReaderKeyEvent
import dev.luthesca.mobile.feature.reader.shared.rememberChapterEdgeNestedScrollConnection
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.ReadableWidthBox
import dev.luthesca.mobile.ui.components.readableContentMaxWidth
import kotlinx.coroutines.launch

/** Reader-surface palette derived from the selected reading preset or Material You theme. */
@Immutable
internal data class NovelPalette(
    val background: Color,
    val text: Color,
    val secondaryText: Color,
)

/**
 * Material 3 role-based highlight tints for the five annotation color slots, contrast-safe over
 * both light reading presets (Warm Paper / Sepia / Soft Sage) and dark presets: each is a translucent
 * M3 role tint layered over the reader's own background, so the palette's text stays legible.
 */
@Composable
internal fun rememberAnnotationSlotColors(): List<Color> {
    val scheme = MaterialTheme.colorScheme
    return remember(scheme.primary, scheme.secondary, scheme.tertiary, scheme.error) {
        listOf(
            scheme.primary.copy(alpha = 0.28f),
            scheme.tertiary.copy(alpha = 0.32f),
            scheme.secondary.copy(alpha = 0.32f),
            scheme.error.copy(alpha = 0.24f),
            scheme.primary.copy(alpha = 0.44f),
        )
    }
}

/**
 * Root-coordinate layout registry for rendered text blocks. Lets a long-press anywhere on a
 * paragraph resolve to the [NovelBlock.blockIdx] under the finger without attaching a competing
 * pointer-input modifier to every block (which would swallow tap-zone / HUD taps).
 *
 * When a block is split across pages/slices, the smallest containing rect wins so the visible
 * page item is chosen.
 */
class NovelBlockHitTester {
    private val bounds = mutableMapOf<Int, Rect>()

    fun update(blockIdx: Int, rect: Rect) {
        bounds[blockIdx] = rect
    }

    /** Removes [blockIdx] only if its recorded bounds still match [rect] (guards duplicate slices). */
    fun remove(blockIdx: Int, rect: Rect) {
        if (bounds[blockIdx] == rect) bounds.remove(blockIdx)
    }

    fun clear() = bounds.clear()

    fun blockCount(): Int = bounds.size

    fun findBlockAt(rootPoint: Offset): Int? {
        var bestIdx: Int? = null
        var bestArea = Float.MAX_VALUE
        for ((idx, rect) in bounds) {
            if (rect.width <= 0f || rect.height <= 0f) continue
            if (rootPoint.x < rect.left || rootPoint.x > rect.right) continue
            if (rootPoint.y < rect.top || rootPoint.y > rect.bottom) continue
            val area = rect.width * rect.height
            if (area < bestArea) {
                bestArea = area
                bestIdx = idx
            }
        }
        return bestIdx
    }
}

/**
 * Wraps a rendered block so its root bounds feed [NovelBlockHitTester] for long-press highlight
 * creation. Uses a plain array holder so layout callbacks never trigger recomposition.
 */
@Composable
private fun NovelHitBox(
    blockIdx: Int,
    hitTester: NovelBlockHitTester,
    content: @Composable () -> Unit,
) {
    val lastRect = remember(blockIdx) { arrayOfNulls<Rect>(1) }
    DisposableEffect(blockIdx, hitTester) {
        onDispose {
            lastRect[0]?.let { rect -> hitTester.remove(blockIdx, rect) }
        }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .onGloballyPositioned { coords ->
                val rect = coords.boundsInRoot()
                if (lastRect[0] != rect) {
                    lastRect[0] = rect
                    hitTester.update(blockIdx, rect)
                }
            },
    ) {
        content()
    }
}

/**
 * Continuous-scroll novel body (vertical reading):
 * - Restores the chapter anchor exactly once per load, suppressing anchor reports from the stale
 *   pre-scroll `firstVisibleItemIndex` so `chapterPct`/anchor are never reset to 0 during load.
 * - Volume keys + hardware keyboard shortcuts (`[`/`]`, arrows, PageUp/PageDown) page via the same
 *   focusable node; `focusRequester.requestFocus()` is re-issued whenever the HUD closes.
 * - Long-pressing a paragraph opens the highlight editor for that block.
 */
@Composable
internal fun NovelScrollBody(
    state: NovelReaderUiState,
    prefs: NovelReaderPrefs,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
    pullState: ChapterEdgePullState,
    prevTarget: ChapterPullTarget,
    nextTarget: ChapterPullTarget,
    annotationRanges: List<NovelAnnotationRange>,
    slotColors: List<Color>,
    onToggleHud: () -> Unit,
    onAnchorChanged: (Int, Int, Int, Double) -> Unit,
    onLongPressBlock: (Int) -> Unit,
    onPrevChapter: () -> Unit,
    onNextChapter: () -> Unit,
    onCommitChapterPull: (ChapterPullDirection) -> Unit,
) {
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val focusRequester = remember { FocusRequester() }
    val hitTester = remember { NovelBlockHitTester() }
    val gestureCoords = remember { arrayOfNulls<LayoutCoordinates>(1) }
    val pendingRestore = remember { booleanArrayOf(true) }
    val toggleHudRef = rememberUpdatedState(onToggleHud)
    val longPressRef = rememberUpdatedState(onLongPressBlock)
    val anchorRef = rememberUpdatedState(onAnchorChanged)
    val prevChapterRef = rememberUpdatedState(onPrevChapter)
    val nextChapterRef = rememberUpdatedState(onNextChapter)

    val matchesByBlock = remember(state.searchMatches) { NovelTextSearch.matchesByBlock(state.searchMatches) }
    val searchNormalStyle = SpanStyle(background = MaterialTheme.colorScheme.primary.copy(alpha = 0.22f))
    val searchActiveStyle = SpanStyle(background = MaterialTheme.colorScheme.primary.copy(alpha = 0.48f))
    val activeMatch = state.activeMatch

    fun reportAnchorFromListState() {
        val blockCount = state.blocks.size
        if (blockCount == 0) return
        val canForward = listState.canScrollForward
        val canBackward = listState.canScrollBackward
        val blockListIdx: Int
        val pct: Double
        when {
            // Landed at the bottom on purpose (`landAtEnd` / backward edge-pull) -> end anchor.
            state.landAtEnd && !canForward -> {
                blockListIdx = blockCount - 1
                pct = 1.0
            }

            // At the top (including short chapters that fit on one screen): first block. This must
            // NOT report the end anchor just because a short chapter cannot scroll, otherwise
            // merely opening it would mark it complete.
            !canBackward -> {
                blockListIdx = 0
                pct = if (blockCount <= 1) 1.0 else 1.0 / blockCount.toDouble()
            }

            // User scrolled to the bottom of a scrollable chapter -> end anchor.
            !canForward -> {
                blockListIdx = blockCount - 1
                pct = 1.0
            }

            else -> {
                blockListIdx = (listState.firstVisibleItemIndex - 1).coerceIn(0, blockCount - 1)
                pct = (blockListIdx + 1).toDouble() / blockCount.toDouble()
            }
        }
        anchorRef.value(state.chapterIdx, state.blocks[blockListIdx].blockIdx, 0, pct)
    }

    // Restore the anchor once per chapter/block-set; keep anchor reporting suppressed until the
    // list has actually settled on the target item.
    LaunchedEffect(state.chapterIdx, state.blocks, state.landAtEnd) {
        pendingRestore[0] = true
        val targetIndex = when {
            state.landAtEnd && state.blocks.isNotEmpty() -> state.blocks.size
            state.currentBlockIdx <= 0 -> 0
            else -> {
                val idx = state.blocks.indexOfFirst { it.blockIdx >= state.currentBlockIdx }
                if (idx >= 0) idx + 1 else 0
            }
        }
        listState.scrollToItem(targetIndex.coerceIn(0, state.blocks.size + 1))
        pendingRestore[0] = false
        reportAnchorFromListState()
    }

    val firstVisible by remember { derivedStateOf { listState.firstVisibleItemIndex } }
    LaunchedEffect(firstVisible, state.blocks) {
        if (pendingRestore[0]) return@LaunchedEffect
        reportAnchorFromListState()
    }

    // Jump to the active in-chapter search hit.
    LaunchedEffect(state.searchJumpToken) {
        val match = state.activeMatch ?: return@LaunchedEffect
        val target = (match.blockListIndex + 1).coerceIn(0, state.blocks.size + 1)
        listState.animateScrollToItem(target)
    }

    LaunchedEffect(focusRequester) {
        runCatching { focusRequester.requestFocus() }
    }
    LaunchedEffect(state.hudVisible) {
        if (!state.hudVisible) {
            runCatching { focusRequester.requestFocus() }
        }
    }
    LaunchedEffect(state.chapterIdx) {
        hitTester.clear()
    }

    fun scrollPage(forward: Boolean) {
        val viewport = listState.layoutInfo.viewportSize.height.toFloat().takeIf { it > 0f } ?: 1080f
        val canMove = if (forward) listState.canScrollForward else listState.canScrollBackward
        scope.launch {
            if (canMove) {
                listState.animateScrollBy(if (forward) viewport * 0.82f else -viewport * 0.82f)
            } else if (forward && nextTarget.isAvailable) {
                nextChapterRef.value()
            } else if (!forward && prevTarget.isAvailable) {
                prevChapterRef.value()
            }
        }
    }

    val edgePullConnection = rememberChapterEdgeNestedScrollConnection(
        pullState = pullState,
        isHorizontal = false,
        isAtStart = { !listState.canScrollBackward },
        isAtEnd = { !listState.canScrollForward },
        prevTarget = { prevTarget },
        nextTarget = { nextTarget },
        onCommit = onCommitChapterPull,
    )

    val safeInsets = WindowInsets.systemBarsIgnoringVisibility.asPaddingValues()
    ReadableWidthBox(modifier = Modifier.fillMaxSize()) { contentModifier ->
        LazyColumn(
            state = listState,
            contentPadding = PaddingValues(
                start = prefs.horizontalMarginDp.dp,
                end = prefs.horizontalMarginDp.dp,
                top = safeInsets.calculateTopPadding() + 24.dp,
                bottom = safeInsets.calculateBottomPadding() + 48.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(prefs.paragraphSpacingDp.dp),
            modifier = contentModifier
                .focusRequester(focusRequester)
                .focusable()
                .onPreviewKeyEvent { event ->
                    handleReaderKeyEvent(
                        event = event,
                        volumeKeysEnabled = prefs.volumeKeysEnabled,
                        hudVisible = state.hudVisible,
                        onForward = { scrollPage(forward = true) },
                        onBackward = { scrollPage(forward = false) },
                    )
                }
                .onGloballyPositioned { gestureCoords[0] = it }
                .nestedScroll(edgePullConnection)
                .pointerInput(Unit) {
                    detectTapGestures(
                        onTap = { toggleHudRef.value() },
                        onLongPress = { offset ->
                            val coords = gestureCoords[0] ?: return@detectTapGestures
                            val rootPoint = coords.localToRoot(offset)
                            hitTester.findBlockAt(rootPoint)?.let { longPressRef.value(it) }
                        },
                    )
                },
        ) {
            item(key = "header_${state.chapterIdx}", contentType = "header") {
                Text(
                    text = state.chapterTitle,
                    style = headingStyle,
                    modifier = Modifier.padding(bottom = 12.dp),
                )
            }
            itemsIndexed(
                items = state.blocks,
                key = { idx, block -> "${state.chapterIdx}_${idx}_${block.blockIdx}" },
                contentType = { _, block -> block.javaClass.simpleName },
            ) { _, block ->
                val spans = NovelAnnotationHighlighter.rangesForBlock(
                    annotations = annotationRanges,
                    blockIdx = block.blockIdx,
                    blockTextLength = NovelTextSearch.fullTextLength(block),
                )
                NovelHitBox(blockIdx = block.blockIdx, hitTester = hitTester) {
                    NovelBlockView(
                        item = NovelPageItem(block = block),
                        palette = palette,
                        bodyStyle = bodyStyle,
                        headingStyle = headingStyle,
                        sliceOffsetInBlock = 0,
                        annotationSpans = spans,
                        searchMatches = matchesByBlock[block.blockIdx],
                        activeMatch = activeMatch,
                        searchNormalStyle = searchNormalStyle,
                        searchActiveStyle = searchActiveStyle,
                        slotColors = slotColors,
                    )
                }
            }
            item(key = "tail_${state.chapterIdx}", contentType = "tail") {
                Spacer(Modifier.height(24.dp))
            }
        }
    }
}

/**
 * Paginated novel body (horizontal reading):
 * - Pagination runs on the **main thread** through Compose's [TextMeasurer] (which is not
 *   thread-safe: its `FontFamily.Resolver` and layout cache must only be touched on the UI thread).
 *   The previous `withContext(Dispatchers.Default)` call is a data race that can corrupt layout or
 *   crash; pages are keyed on chapter/blocks/typography/viewport so the work only runs on change.
 * - Land-at-end (`?pos=end` / edge-pull backward hand-off) maps to the final page.
 * - Search hits and annotations are highlighted per slice offset; the active search hit animates to
 *   its page.
 */
@Composable
internal fun NovelPaginatedBody(
    state: NovelReaderUiState,
    prefs: NovelReaderPrefs,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
    pullState: ChapterEdgePullState,
    prevTarget: ChapterPullTarget,
    nextTarget: ChapterPullTarget,
    annotationRanges: List<NovelAnnotationRange>,
    slotColors: List<Color>,
    onToggleHud: () -> Unit,
    onAnchorChanged: (Int, Int, Int, Double) -> Unit,
    onLongPressBlock: (Int) -> Unit,
    onPrevChapter: () -> Unit,
    onNextChapter: () -> Unit,
    onCommitChapterPull: (ChapterPullDirection) -> Unit,
) {
    val textMeasurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    val readableMaxWidth = readableContentMaxWidth()
    val toggleHudRef = rememberUpdatedState(onToggleHud)
    val longPressRef = rememberUpdatedState(onLongPressBlock)
    val anchorRef = rememberUpdatedState(onAnchorChanged)
    val searchNormalStyle = SpanStyle(background = MaterialTheme.colorScheme.primary.copy(alpha = 0.22f))
    val searchActiveStyle = SpanStyle(background = MaterialTheme.colorScheme.primary.copy(alpha = 0.48f))

    // Use systemBarsIgnoringVisibility so toggling the floating HUD & system bars
    // NEVER changes reader height, NEVER re-paginates, and NEVER jumps pages.
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.systemBarsIgnoringVisibility),
    ) {
        val horizontalPadPx = with(density) { (prefs.horizontalMarginDp.dp * 2).roundToPx() }
        val verticalPadPx = with(density) { 80.dp.roundToPx() }
        val readableMaxPx = if (readableMaxWidth == Dp.Unspecified) Int.MAX_VALUE else with(density) { readableMaxWidth.roundToPx() }
        val columnWidthPx = constraints.maxWidth.coerceAtMost(readableMaxPx).coerceAtLeast(1)
        val columnWidthDp = with(density) { columnWidthPx.toDp() }
        val contentWidthPx = (columnWidthPx - horizontalPadPx).coerceAtLeast(100)
        val contentHeightPx = (constraints.maxHeight - verticalPadPx).coerceAtLeast(160)
        val spacingPx = with(density) { prefs.paragraphSpacingDp.dp.roundToPx() }

        // Re-key the whole pagination scope on chapter + blocks: navigating chapters must never
        // reuse the previous chapter's pages/pager (even when both chapters paginate to the same
        // page count, which an unkeyed `produceState` / pager previously did).
        key(state.chapterIdx, state.blocks) {
            // Main-thread pagination: Compose's TextMeasurer (FontFamily.Resolver + layout cache)
            // is NOT thread-safe and must only be called on the UI thread; the previous
            // `withContext(Dispatchers.Default)` call was a data race. Pages are cached per
            // (chapter, blocks, typography, viewport) key, so this only runs on change.
            val pagesState by produceState<List<NovelPage>?>(
                initialValue = null,
                key1 = contentWidthPx,
                key2 = contentHeightPx,
                key3 = listOf(
                    prefs.fontFamily,
                    prefs.fontSizeSp,
                    prefs.lineHeightMultiplier,
                    prefs.paragraphSpacingDp,
                    prefs.justifyText,
                ),
            ) {
                value = NovelPaginator.paginate(
                    blocks = state.blocks,
                    textMeasurer = textMeasurer,
                    bodyStyle = bodyStyle,
                    headingStyle = headingStyle,
                    maxWidthPx = contentWidthPx,
                    maxHeightPx = contentHeightPx,
                    paragraphSpacingPx = spacingPx,
                )
            }

            val pages = pagesState
            when {
                pages == null -> ExpressiveLoadingState(label = "Laying out pages…")

                pages.isEmpty() -> Box(
                    Modifier
                        .fillMaxSize()
                        .pointerInput(Unit) { detectTapGestures(onTap = { toggleHudRef.value() }) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text("Empty chapter", color = palette.secondaryText)
                }

                else -> {
                    val matchesByBlock = remember(state.searchMatches) {
                        NovelTextSearch.matchesByBlock(state.searchMatches)
                    }
                    val activeMatch = state.activeMatch

                    // Key the pager by chapter, paginated result and land-at-end so a chapter switch
                    // or re-pagination (font / viewport change) rebuilds it at the exact anchor;
                    // `landAtEnd` (/`?pos=end` / backward edge-pull) maps to the final page.
                    key(state.chapterIdx, pages, state.landAtEnd) {
                        val initialPage = remember(pages, state.chapterIdx, state.landAtEnd) {
                            if (state.landAtEnd) {
                                pages.lastIndex
                            } else {
                                NovelPaginator.findPageForAnchor(pages, state.currentBlockIdx, state.currentCharOffset)
                                    .coerceIn(0, pages.lastIndex)
                            }
                        }
                        val pagerState = rememberPagerState(initialPage = initialPage, pageCount = { pages.size })
                        val focusRequester = remember { FocusRequester() }
                        val hitTester = remember(state.chapterIdx) { NovelBlockHitTester() }
                        val pagerCoords = remember { arrayOfNulls<LayoutCoordinates>(1) }

                        LaunchedEffect(pagerState.currentPage, pages, state.chapterIdx) {
                            val page = pages.getOrNull(pagerState.currentPage) ?: return@LaunchedEffect
                            anchorRef.value(state.chapterIdx, page.startBlockIdx, page.startCharOffset, page.chapterFraction)
                        }

                        // Jump to the active in-chapter search hit's page.
                        LaunchedEffect(state.searchJumpToken, pages.size) {
                            val match = state.activeMatch ?: return@LaunchedEffect
                            val target = NovelTextSearch.findPageIndex(pages, match)
                            if (target in pages.indices && target != pagerState.currentPage) {
                                pagerState.animateScrollToPage(target)
                            }
                        }

                        fun stepForward() {
                            if (pagerState.currentPage < pages.lastIndex) {
                                scope.launch { pagerState.animateScrollToPage(pagerState.currentPage + 1) }
                            } else if (nextTarget.isAvailable) {
                                onNextChapter()
                            }
                        }

                        fun stepBackward() {
                            if (pagerState.currentPage > 0) {
                                scope.launch { pagerState.animateScrollToPage(pagerState.currentPage - 1) }
                            } else if (prevTarget.isAvailable) {
                                onPrevChapter()
                            }
                        }

                        val stepForwardRef = rememberUpdatedState<() -> Unit> { stepForward() }
                        val stepBackwardRef = rememberUpdatedState<() -> Unit> { stepBackward() }

                        LaunchedEffect(focusRequester) {
                            runCatching { focusRequester.requestFocus() }
                        }
                        LaunchedEffect(state.hudVisible) {
                            if (!state.hudVisible) {
                                runCatching { focusRequester.requestFocus() }
                            }
                        }

                        val edgePullConnection = rememberChapterEdgeNestedScrollConnection(
                            pullState = pullState,
                            isHorizontal = true,
                            isAtStart = { pagerState.currentPage <= 0 },
                            isAtEnd = { pagerState.currentPage >= pages.lastIndex },
                            prevTarget = { prevTarget },
                            nextTarget = { nextTarget },
                            onCommit = onCommitChapterPull,
                        )

                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                modifier = Modifier
                                    .width(columnWidthDp)
                                    .fillMaxHeight()
                                    .focusRequester(focusRequester)
                                    .focusable()
                                    .onPreviewKeyEvent { event ->
                                        handleReaderKeyEvent(
                                            event = event,
                                            volumeKeysEnabled = prefs.volumeKeysEnabled,
                                            hudVisible = state.hudVisible,
                                            onForward = { stepForwardRef.value() },
                                            onBackward = { stepBackwardRef.value() },
                                        )
                                    },
                            ) {
                                HorizontalPager(
                                    state = pagerState,
                                    beyondViewportPageCount = 1,
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .onGloballyPositioned { pagerCoords[0] = it }
                                        .nestedScroll(edgePullConnection)
                                        .pointerInput(pages.size, state.chapterIdx) {
                                            detectTapGestures(
                                                onTap = { offset ->
                                                    val nx = offset.x / size.width.toFloat()
                                                    when {
                                                        nx < 0.30f -> stepBackwardRef.value()
                                                        nx > 0.70f -> stepForwardRef.value()
                                                        else -> toggleHudRef.value()
                                                    }
                                                },
                                                onLongPress = { offset ->
                                                    val coords = pagerCoords[0] ?: return@detectTapGestures
                                                    val rootPoint = coords.localToRoot(offset)
                                                    hitTester.findBlockAt(rootPoint)?.let { longPressRef.value(it) }
                                                },
                                            )
                                        },
                                ) { pageIdx ->
                                    val page = pages.getOrNull(pageIdx) ?: return@HorizontalPager
                                    Column(
                                        modifier = Modifier
                                            .fillMaxSize()
                                            .padding(
                                                horizontal = prefs.horizontalMarginDp.dp,
                                                vertical = 28.dp,
                                            ),
                                        verticalArrangement = Arrangement.spacedBy(prefs.paragraphSpacingDp.dp),
                                    ) {
                                        page.items.forEach { item ->
                                            val spans = NovelAnnotationHighlighter.rangesForBlock(
                                                annotations = annotationRanges,
                                                blockIdx = item.block.blockIdx,
                                                blockTextLength = NovelTextSearch.fullTextLength(item.block),
                                            )
                                            NovelHitBox(blockIdx = item.block.blockIdx, hitTester = hitTester) {
                                                NovelBlockView(
                                                    item = item,
                                                    palette = palette,
                                                    bodyStyle = bodyStyle,
                                                    headingStyle = headingStyle,
                                                    sliceOffsetInBlock = item.charOffsetInBlock,
                                                    annotationSpans = spans,
                                                    searchMatches = matchesByBlock[item.block.blockIdx],
                                                    activeMatch = activeMatch,
                                                    searchNormalStyle = searchNormalStyle,
                                                    searchActiveStyle = searchActiveStyle,
                                                    slotColors = slotColors,
                                                )
                                            }
                                        }
                                    }
                                }

                                // Subtle footer bar
                                Row(
                                    modifier = Modifier
                                        .align(Alignment.BottomCenter)
                                        .fillMaxWidth()
                                        .padding(horizontal = prefs.horizontalMarginDp.dp, vertical = 8.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = state.chapterTitle,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = palette.secondaryText,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Spacer(Modifier.width(12.dp))
                                    Text(
                                        text = "${pagerState.currentPage + 1} / ${pages.size}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = palette.secondaryText,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun NovelBlockView(
    item: NovelPageItem,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
    sliceOffsetInBlock: Int = 0,
    annotationSpans: List<NovelBlockAnnotationSpan> = emptyList(),
    searchMatches: List<NovelTextMatch>? = null,
    activeMatch: NovelTextMatch? = null,
    searchNormalStyle: SpanStyle = SpanStyle(),
    searchActiveStyle: SpanStyle = SpanStyle(),
    slotColors: List<Color> = emptyList(),
) {
    val b = item.block
    val rawText: AnnotatedString? = when (b) {
        is NovelBlock.Heading -> item.textSlice ?: b.text
        is NovelBlock.Paragraph -> item.textSlice ?: b.text
        is NovelBlock.BlockQuote -> item.textSlice ?: b.text
        is NovelBlock.ListItem -> item.textSlice ?: b.text
        is NovelBlock.ImageBlock -> null
        is NovelBlock.HorizontalRule -> null
    }
    val styledText: AnnotatedString? = if (rawText == null) {
        null
    } else {
        val withAnnotations = NovelAnnotationHighlighter.apply(
            content = rawText,
            sliceOffsetInBlock = sliceOffsetInBlock,
            spans = annotationSpans,
            slotColors = slotColors,
            fallbackColor = palette.text.copy(alpha = 0.28f),
        )
        NovelSearchHighlighter.apply(
            content = withAnnotations,
            sliceOffsetInBlock = sliceOffsetInBlock,
            matchesForBlock = searchMatches,
            activeMatch = activeMatch,
            normalStyle = searchNormalStyle,
            activeStyle = searchActiveStyle,
        )
    }

    when (b) {
        is NovelBlock.Heading -> Text(
            text = styledText ?: b.text,
            style = headingStyle,
        )

        is NovelBlock.Paragraph -> Text(
            text = styledText ?: b.text,
            style = bodyStyle,
        )

        is NovelBlock.BlockQuote -> Row(
            modifier = Modifier
                .height(IntrinsicSize.Min)
                .padding(start = 12.dp),
        ) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .fillMaxHeight()
                    .background(palette.secondaryText.copy(alpha = 0.5f)),
            )
            Spacer(Modifier.width(10.dp))
            Text(
                text = styledText ?: b.text,
                style = bodyStyle.copy(fontStyle = FontStyle.Italic, color = palette.secondaryText),
            )
        }

        is NovelBlock.ListItem -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(text = b.bullet, style = bodyStyle)
            Text(text = styledText ?: b.text, style = bodyStyle, modifier = Modifier.weight(1f))
        }

        is NovelBlock.ImageBlock -> AsyncImage(
            model = b.imageUrl,
            contentDescription = b.alt.ifBlank { null },
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .fillMaxWidth()
                .height(240.dp),
        )

        is NovelBlock.HorizontalRule -> HorizontalDivider(
            color = palette.secondaryText.copy(alpha = 0.35f),
            modifier = Modifier.padding(vertical = 8.dp),
        )
    }
}
