package dev.luthesca.mobile.feature.reader.manga.viewer.webtoon

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidColorFilter
import androidx.compose.ui.viewinterop.AndroidView
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.viewerItemsSameContent
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgeMapping
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgePullState
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel

/**
 * Mihon-inspired Webtoon & Continuous-Vertical Viewer:
 * - [WebtoonFrame] runs `ScaleGestureDetector` + `GestureDetector` outside the scaled RecyclerView.
 * - [WebtoonRecyclerView] scales/pans the entire viewport (`0.5x..3x`), double-tap toggles `1x↔2x`.
 * - [WebtoonStripImageView] slices tall images into ~4 MB RGB_565 bitmap strips, draws only
 *   `clipRect`-visible strips, and recycles pages above [WebtoonStripPlanner.LARGE_PAGE_BYTES] on
 *   detach while preserving measured aspect ratio so scrolling never jumps.
 */
class WebtoonViewer(
    private val isContinuous: Boolean = true,
) : MangaViewer {

    override val isScrollable: Boolean = true

    private var recyclerView: WebtoonRecyclerView? = null
    private var adapter: WebtoonAdapter? = null
    private var items: List<ViewerItem> = emptyList()
    private var lastReportedPage: Int = -1
    private var commitPullCallback: ((ChapterPullDirection) -> Unit)? = null
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @Composable
    override fun Content(
        items: List<ViewerItem>,
        initialPageIndex: Int,
        prefs: MangaReaderPrefs,
        pullState: ChapterEdgePullState,
        prevTarget: ChapterPullTarget,
        nextTarget: ChapterPullTarget,
        onPageChanged: (Int) -> Unit,
        onTapNormalized: (Float, Float) -> Unit,
        onRetryPage: (Int) -> Unit,
        onCommitChapterPull: (ChapterPullDirection) -> Unit,
        modifier: Modifier,
    ) {
        val pageColorFilter = LocalPageColorFilter.current?.asAndroidColorFilter()
        val prevTargetRef = rememberUpdatedState(prevTarget)
        val nextTargetRef = rememberUpdatedState(nextTarget)
        val onCommitRef = rememberUpdatedState(onCommitChapterPull)
        // AndroidView's factory/scroll listener outlive recompositions: always dispatch via refs so
        // tap-zone prefs / page / retry callbacks never go stale.
        val onPageChangedRef = rememberUpdatedState(onPageChanged)
        val onTapRef = rememberUpdatedState(onTapNormalized)
        val onRetryRef = rememberUpdatedState(onRetryPage)
        commitPullCallback = onCommitRef.value

        DisposableEffect(this) {
            onDispose { destroy() }
        }

        AndroidView(
            modifier = modifier,
            factory = { ctx ->
                val rv = WebtoonRecyclerView(ctx).apply {
                    itemAnimator = null
                    setItemViewCacheSize(2)
                    layoutManager = object : LinearLayoutManager(ctx, VERTICAL, false) {
                        init {
                            isItemPrefetchEnabled = false
                        }

                        @Deprecated("Using extra layout space matching Mihon's WebtoonLayoutManager")
                        override fun calculateExtraLayoutSpace(state: RecyclerView.State, extraLayoutSpace: IntArray) {
                            val extra = (ctx.resources.displayMetrics.heightPixels * 3) / 4
                            extraLayoutSpace[0] = extra
                            extraLayoutSpace[1] = extra
                        }
                    }
                    addOnScrollListener(object : RecyclerView.OnScrollListener() {
                        override fun onScrolled(rv: RecyclerView, dx: Int, dy: Int) {
                            val lm = rv.layoutManager as? LinearLayoutManager ?: return
                            val pos = lm.findFirstVisibleItemPosition()
                            val item = this@WebtoonViewer.items.getOrNull(pos)
                            // Deduplicate: only report when the leading page actually changes.
                            if (item is ViewerItem.SinglePage && item.page.index != this@WebtoonViewer.lastReportedPage) {
                                this@WebtoonViewer.lastReportedPage = item.page.index
                                onPageChangedRef.value(item.page.index)
                            }
                        }
                    })
                }
                val adp = WebtoonAdapter(
                    scope = scope,
                    isContinuous = isContinuous,
                    onRetryPage = { pageIndex -> onRetryRef.value(pageIndex) },
                )
                rv.adapter = adp
                recyclerView = rv
                adapter = adp

                WebtoonFrame(ctx, rv).apply {
                    onSingleTap = { x, y ->
                        if (width > 0 && height > 0) {
                            onTapRef.value(x / width.toFloat(), y / height.toFloat())
                        }
                    }
                    onEdgePullDelta = { edge, deltaPx ->
                        val direction = ChapterEdgeMapping.webtoonPullDirection(edge)
                        if (direction == null) {
                            false
                        } else {
                            val target = if (direction == ChapterPullDirection.PREV) {
                                prevTargetRef.value
                            } else {
                                nextTargetRef.value
                            }
                            pullState.onDragDelta(edge, direction, target, deltaPx)
                        }
                    }
                    onEdgePullRelease = {
                        val committed = pullState.onRelease()
                        if (committed != null) {
                            onCommitRef.value(committed)
                        }
                    }
                    onEdgePullCancel = { pullState.onCancel() }
                }
            },
            update = {
                val adp = adapter ?: return@AndroidView
                val rv = recyclerView ?: return@AndroidView
                // Structural content diff: same-size dataset changes (spread re-pairing, page
                // replacement) are detected; identical refreshes avoid a needless re-bind/scroll reset.
                val changed = !viewerItemsSameContent(this@WebtoonViewer.items, items)
                this@WebtoonViewer.items = items
                adp.updateConfig(prefs, pageColorFilter)
                if (changed || adp.itemCount == 0) {
                    lastReportedPage = -1
                    adp.submitItems(items)
                    val pos = items.indexOfFirst {
                        it is ViewerItem.SinglePage && it.page.index == initialPageIndex
                    }.coerceAtLeast(0)
                    rv.scrollToPosition(pos)
                }
            },
        )

        LaunchedEffect(pageColorFilter) {
            adapter?.updateColorFilter(pageColorFilter)
        }
    }

    override fun moveForward() {
        val rv = recyclerView ?: return
        if (!rv.canScrollVertically(1)) {
            commitPullCallback?.invoke(ChapterPullDirection.NEXT)
            return
        }
        val delta = (rv.resources.displayMetrics.heightPixels * 3) / 4
        rv.smoothScrollBy(0, delta)
    }

    override fun moveBackward() {
        val rv = recyclerView ?: return
        if (!rv.canScrollVertically(-1)) {
            commitPullCallback?.invoke(ChapterPullDirection.PREV)
            return
        }
        val delta = (rv.resources.displayMetrics.heightPixels * 3) / 4
        rv.smoothScrollBy(0, -delta)
    }

    override fun jumpToPage(pageIndex: Int) {
        val rv = recyclerView ?: return
        val pos = items.indexOfFirst { it is ViewerItem.SinglePage && it.page.index == pageIndex }
        if (pos >= 0) rv.scrollToPosition(pos)
    }

    override fun destroy() {
        scope.cancel()
        recyclerView = null
        adapter = null
        commitPullCallback = null
    }
}
