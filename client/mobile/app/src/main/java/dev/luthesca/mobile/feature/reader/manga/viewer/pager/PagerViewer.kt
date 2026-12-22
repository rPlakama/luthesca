package dev.luthesca.mobile.feature.reader.manga.viewer.pager

import android.content.Context
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PointF
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidColorFilter
import androidx.compose.ui.viewinterop.AndroidView
import androidx.viewpager.widget.DirectionalViewPager
import androidx.viewpager.widget.PagerAdapter
import androidx.viewpager.widget.ViewPager
import coil3.load
import coil3.request.ErrorResult
import coil3.request.ImageRequest
import com.davemorrissey.labs.subscaleview.ImageSource
import com.davemorrissey.labs.subscaleview.SubsamplingScaleImageView
import com.github.chrisbanes.photoview.PhotoView
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.MangaScaleType
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.ZoomStartPosition
import dev.luthesca.mobile.feature.reader.manga.model.viewerItemsSameContent
import dev.luthesca.mobile.feature.reader.manga.viewer.DisallowInterceptBarrier
import dev.luthesca.mobile.feature.reader.manga.viewer.GestureDetectorWithLongTap
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgeMapping
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgePullState
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget
import dev.luthesca.mobile.feature.reader.shared.PullEdge
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlin.math.abs

/**
 * Mihon-inspired Pager Viewer supporting LTR, RTL (reversed list), Vertical paging,
 * Mihon's SSIV fork (`setCropBorders`, scale types incl. `FIT_WIDTH`/`ORIGINAL`, zoom start),
 * `PhotoView` for animated images, double-page spreads, and `DisallowInterceptBarrier` for smooth
 * Compose pointer handoff.
 *
 * Edge-pull zoom/pan awareness: at the first/last pager item a drag only becomes a chapter pull when
 * the active page cannot pan further in that direction (works for LTR, RTL reversed list and
 * vertical paging, and for fit-width pages taller than the viewport).
 */
class PagerViewer(
    private val isHorizontal: Boolean = true,
    private val isReversed: Boolean = false,
) : MangaViewer {

    override val isScrollable: Boolean = false

    private var pager: LuthescaDirectionalPager? = null
    private var adapter: LuthescaPagerAdapter? = null
    private var displayedItems: List<ViewerItem> = emptyList()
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
        // AndroidView's factory runs once; always dispatch through refs so tap-zone prefs,
        // tap-zone guide state and page/retry callbacks never go stale.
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
                val barrier = DisallowInterceptBarrier(ctx)
                val adp = LuthescaPagerAdapter(
                    scope = scope,
                    isReversed = isReversed,
                    onRetryPage = { pageIndex -> onRetryRef.value(pageIndex) },
                )
                val vp = LuthescaDirectionalPager(ctx, isHorizontalPager = isHorizontal).apply {
                    offscreenPageLimit = 1
                    descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
                    canActivePageScroll = { pos, horizontal, dirSign ->
                        adp.canActivePageScroll(pos, horizontal, dirSign)
                    }
                    onEdgePullDelta = { edge, deltaPx ->
                        val direction = ChapterEdgeMapping.pagerPullDirection(edge, isReversed)
                        val target = if (direction == ChapterPullDirection.PREV) {
                            prevTargetRef.value
                        } else {
                            nextTargetRef.value
                        }
                        pullState.onDragDelta(edge, direction, target, deltaPx)
                    }
                    onEdgePullRelease = {
                        val committed = pullState.onRelease()
                        if (committed != null) {
                            onCommitRef.value(committed)
                        }
                    }
                    onEdgePullCancel = { pullState.onCancel() }
                    onSingleTap = { x, y ->
                        if (width > 0 && height > 0) {
                            onTapRef.value(x / width.toFloat(), y / height.toFloat())
                        }
                    }
                    addOnPageChangeListener(object : ViewPager.SimpleOnPageChangeListener() {
                        override fun onPageSelected(position: Int) {
                            val item = displayedItems.getOrNull(position) ?: return
                            val pageIdx = when (item) {
                                is ViewerItem.SinglePage -> item.page.index
                                is ViewerItem.SpreadPage -> minOf(item.first.index, item.second.index)
                            }
                            onPageChangedRef.value(pageIdx)
                        }
                    })
                }
                vp.adapter = adp
                pager = vp
                adapter = adp
                barrier.addView(
                    vp,
                    FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT,
                    ),
                )
                barrier
            },
            update = {
                val ordered = if (isReversed) items.reversed() else items
                val adp = adapter ?: return@AndroidView
                val vp = pager ?: return@AndroidView
                // Structural content diff: detects same-size spread/reorder/page-replacement changes
                // (an identity-only `!==` check missed same-size updates; a size-only check missed
                // reorders and spread pairing changes).
                val listChanged = !viewerItemsSameContent(displayedItems, ordered)
                displayedItems = ordered
                adp.updateConfig(prefs, pageColorFilter)
                if (listChanged || adp.count == 0) {
                    adp.submitItems(ordered)
                    val targetPos = findAdapterPosition(ordered, initialPageIndex)
                    if (targetPos in 0 until adp.count) {
                        vp.setCurrentItem(targetPos, false)
                    }
                }
            },
        )

        LaunchedEffect(pageColorFilter) {
            adapter?.updateColorFilter(pageColorFilter)
        }
    }

    override fun moveForward() {
        val vp = pager ?: return
        val count = vp.adapter?.count ?: 0
        if (count <= 0) return
        val delta = if (isReversed) -1 else 1
        val next = vp.currentItem + delta
        if (next in 0 until count) {
            vp.setCurrentItem(next, true)
        } else {
            commitPullCallback?.invoke(ChapterPullDirection.NEXT)
        }
    }

    override fun moveBackward() {
        val vp = pager ?: return
        val count = vp.adapter?.count ?: 0
        if (count <= 0) return
        val delta = if (isReversed) 1 else -1
        val prev = vp.currentItem + delta
        if (prev in 0 until count) {
            vp.setCurrentItem(prev, true)
        } else {
            commitPullCallback?.invoke(ChapterPullDirection.PREV)
        }
    }

    override fun jumpToPage(pageIndex: Int) {
        val vp = pager ?: return
        val pos = findAdapterPosition(displayedItems, pageIndex)
        if (pos in 0 until (vp.adapter?.count ?: 0)) {
            vp.setCurrentItem(pos, false)
        }
    }

    override fun destroy() {
        scope.cancel()
        pager = null
        adapter = null
        commitPullCallback = null
    }

    private fun findAdapterPosition(list: List<ViewerItem>, pageIndex: Int): Int {
        val idx = list.indexOfFirst { item ->
            when (item) {
                is ViewerItem.SinglePage -> item.page.index == pageIndex
                is ViewerItem.SpreadPage -> item.first.index == pageIndex || item.second.index == pageIndex
            }
        }
        return if (idx >= 0) idx else 0
    }
}

private class LuthescaDirectionalPager(
    context: Context,
    private val isHorizontalPager: Boolean,
) : DirectionalViewPager(context, isHorizontalPager) {

    var onSingleTap: ((Float, Float) -> Unit)? = null
    var canActivePageScroll: ((position: Int, horizontal: Boolean, dirSign: Int) -> Boolean)? = null
    var onEdgePullDelta: ((PullEdge, Float) -> Boolean)? = null
    var onEdgePullRelease: (() -> Unit)? = null
    var onEdgePullCancel: (() -> Unit)? = null

    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private var activePointerId = MotionEvent.INVALID_POINTER_ID
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var pullingEdge: PullEdge? = null

    private val gestureDetector = GestureDetectorWithLongTap(
        context,
        object : GestureDetectorWithLongTap.Listener() {
            override fun onSingleTap(e: MotionEvent) {
                onSingleTap?.invoke(e.x, e.y)
            }
        },
    )

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                activePointerId = ev.getPointerId(0)
                downX = ev.x
                downY = ev.y
                lastX = ev.x
                lastY = ev.y
                pullingEdge = null
            }

            MotionEvent.ACTION_POINTER_DOWN -> {
                if (pullingEdge != null) {
                    pullingEdge = null
                    onEdgePullCancel?.invoke()
                }
                activePointerId = MotionEvent.INVALID_POINTER_ID
            }

            MotionEvent.ACTION_MOVE -> {
                val ptrIdx = if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    ev.findPointerIndex(activePointerId)
                } else {
                    -1
                }
                if (ptrIdx >= 0 && ev.pointerCount == 1) {
                    val x = ev.getX(ptrIdx)
                    val y = ev.getY(ptrIdx)
                    val stepDx = x - lastX
                    val stepDy = y - lastY
                    val totalDx = x - downX
                    val totalDy = y - downY
                    lastX = x
                    lastY = y

                    val stepPrimary = if (isHorizontalPager) stepDx else stepDy
                    val totalPrimary = if (isHorizontalPager) totalDx else totalDy
                    val totalCross = if (isHorizontalPager) totalDy else totalDx

                    val activeEdge = pullingEdge
                    if (activeEdge != null) {
                        val signedStep = when (activeEdge) {
                            PullEdge.START, PullEdge.TOP -> stepPrimary
                            PullEdge.END, PullEdge.BOTTOM -> -stepPrimary
                        }
                        val consumed = onEdgePullDelta?.invoke(activeEdge, signedStep) ?: false
                        if (!consumed) {
                            pullingEdge = null
                        }
                        return true
                    }

                    val count = adapter?.count ?: 0
                    if (count > 0) {
                        val pulledEdge = ChapterEdgeMapping.resolvePagerPullEdge(
                            isHorizontal = isHorizontalPager,
                            totalPrimary = totalPrimary,
                            totalCross = totalCross,
                            touchSlop = touchSlop,
                            atStart = currentItem <= 0,
                            atEnd = currentItem >= count - 1,
                            canPanStart = canActivePageScroll?.invoke(currentItem, isHorizontalPager, -1) == true,
                            canPanEnd = canActivePageScroll?.invoke(currentItem, isHorizontalPager, +1) == true,
                        )
                        if (pulledEdge != null && onEdgePullDelta?.invoke(pulledEdge, abs(totalPrimary)) == true) {
                            pullingEdge = pulledEdge
                            cancelChildTouch(ev)
                            return true
                        }
                    }
                }
            }

            MotionEvent.ACTION_UP -> {
                activePointerId = MotionEvent.INVALID_POINTER_ID
                if (pullingEdge != null) {
                    pullingEdge = null
                    onEdgePullRelease?.invoke()
                    return true
                }
            }

            MotionEvent.ACTION_CANCEL -> {
                activePointerId = MotionEvent.INVALID_POINTER_ID
                if (pullingEdge != null) {
                    pullingEdge = null
                    onEdgePullCancel?.invoke()
                }
            }
        }

        gestureDetector.onTouchEvent(ev)
        return try {
            super.dispatchTouchEvent(ev)
        } catch (_: IllegalArgumentException) {
            false
        } catch (_: IndexOutOfBoundsException) {
            false
        }
    }

    private fun cancelChildTouch(ev: MotionEvent) {
        val cancelEv = MotionEvent.obtain(ev)
        cancelEv.action = MotionEvent.ACTION_CANCEL
        try {
            super.dispatchTouchEvent(cancelEv)
        } catch (_: Exception) {
            // Best-effort child cancel
        } finally {
            cancelEv.recycle()
        }
    }

    override fun executeKeyEvent(event: android.view.KeyEvent): Boolean = false
}

private class LuthescaPagerAdapter(
    private val scope: CoroutineScope,
    private val isReversed: Boolean,
    private val onRetryPage: (Int) -> Unit,
) : PagerAdapter() {

    private var items: List<ViewerItem> = emptyList()
    private var prefs: MangaReaderPrefs = MangaReaderPrefs()
    private var colorFilter: ColorFilter? = null
    private val activeHolders = mutableSetOf<PageSlotView>()
    private val slotsByPosition = mutableMapOf<Int, List<PageSlotView>>()

    fun submitItems(newItems: List<ViewerItem>) {
        items = newItems
        slotsByPosition.clear()
        notifyDataSetChanged()
    }

    fun canActivePageScroll(position: Int, horizontal: Boolean, dirSign: Int): Boolean {
        val slots = slotsByPosition[position] ?: return false
        return slots.any { it.canPanInDirection(horizontal, dirSign) }
    }

    fun updateConfig(newPrefs: MangaReaderPrefs, filter: ColorFilter?) {
        val visualChanged = prefs.cropBorders != newPrefs.cropBorders ||
            prefs.scaleType != newPrefs.scaleType ||
            prefs.zoomStart != newPrefs.zoomStart
        prefs = newPrefs
        colorFilter = filter
        activeHolders.forEach { it.applyColorFilter(filter) }
        if (visualChanged) {
            notifyDataSetChanged()
        }
    }

    fun updateColorFilter(filter: ColorFilter?) {
        colorFilter = filter
        activeHolders.forEach { it.applyColorFilter(filter) }
    }

    override fun getCount(): Int = items.size

    override fun isViewFromObject(view: View, obj: Any): Boolean = view === obj

    override fun getItemPosition(obj: Any): Int = POSITION_NONE

    override fun instantiateItem(container: ViewGroup, position: Int): Any {
        val ctx = container.context
        val item = items[position]
        val view: View = when (item) {
            is ViewerItem.SinglePage -> PageSlotView(ctx, scope, isReversed, onRetryPage).also {
                it.bind(item.page, prefs, colorFilter)
                activeHolders += it
                slotsByPosition[position] = listOf(it)
            }

            is ViewerItem.SpreadPage -> LinearLayout(ctx).apply {
                orientation = LinearLayout.HORIZONTAL
                layoutParams = ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                )
                val leftSlot = PageSlotView(ctx, scope, isReversed, onRetryPage).also {
                    it.bind(item.first, prefs, colorFilter)
                    activeHolders += it
                }
                val rightSlot = PageSlotView(ctx, scope, isReversed, onRetryPage).also {
                    it.bind(item.second, prefs, colorFilter)
                    activeHolders += it
                }
                addView(leftSlot, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f))
                addView(rightSlot, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f))
                val slots = listOf(leftSlot, rightSlot)
                tag = slots
                slotsByPosition[position] = slots
            }
        }
        container.addView(view)
        return view
    }

    override fun destroyItem(container: ViewGroup, position: Int, obj: Any) {
        val view = obj as View
        slotsByPosition.remove(position)
        if (view is PageSlotView) {
            view.unbind()
            activeHolders -= view
        } else {
            @Suppress("UNCHECKED_CAST")
            (view.tag as? List<PageSlotView>)?.forEach {
                it.unbind()
                activeHolders -= it
            }
        }
        container.removeView(view)
    }
}

private class PageSlotView(
    context: Context,
    private val scope: CoroutineScope,
    private val isReversed: Boolean,
    private val onRetryPage: (Int) -> Unit,
) : FrameLayout(context) {

    private var job: Job? = null
    private var ssiv: SubsamplingScaleImageView? = null
    private var photoView: PhotoView? = null
    private var currentFilter: ColorFilter? = null

    private val progressBar = ProgressBar(context).apply {
        isIndeterminate = true
        layoutParams = LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT, Gravity.CENTER)
    }

    private val errorContainer = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER
        visibility = GONE
        layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT)
    }

    private val errorText = TextView(context).apply {
        setTextColor(Color.WHITE)
        gravity = Gravity.CENTER
        setPadding(32, 0, 32, 24)
    }

    private val retryButton = Button(context).apply {
        text = "Retry"
    }

    init {
        errorContainer.addView(errorText)
        errorContainer.addView(retryButton)
        addView(progressBar)
        addView(errorContainer)
    }

    fun bind(page: MangaPage, prefs: MangaReaderPrefs, filter: ColorFilter?) {
        unbind()
        currentFilter = filter
        retryButton.setOnClickListener { onRetryPage(page.index) }
        progressBar.visibility = VISIBLE
        errorContainer.visibility = GONE

        job = scope.launch {
            page.state.collect { state ->
                when (state) {
                    PageLoadState.Queue, is PageLoadState.Loading -> {
                        progressBar.visibility = VISIBLE
                        errorContainer.visibility = GONE
                    }

                    is PageLoadState.Error -> showDecodeError(state.message)

                    is PageLoadState.Ready -> {
                        progressBar.visibility = GONE
                        errorContainer.visibility = GONE
                        showImage(state, prefs)
                    }
                }
            }
        }
    }

    private fun showDecodeError(message: String) {
        progressBar.visibility = GONE
        errorText.text = message.ifBlank { DEFAULT_DECODE_ERROR }
        errorContainer.visibility = VISIBLE
    }

    private fun showImage(ready: PageLoadState.Ready, prefs: MangaReaderPrefs) {
        clearImageViews()
        if (ready.isAnimated) {
            val pv = PhotoView(context).apply {
                layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT)
                maximumScale = 5f
                mediumScale = 2f
                colorFilter = currentFilter
                load(ready.file) {
                    listener(
                        object : ImageRequest.Listener {
                            override fun onError(request: ImageRequest, result: ErrorResult) {
                                showDecodeError(DEFAULT_DECODE_ERROR)
                            }
                        },
                    )
                }
            }
            photoView = pv
            addView(pv, 0)
        } else {
            val scaleType = runCatching { MangaScaleType.valueOf(prefs.scaleType) }
                .getOrDefault(MangaScaleType.FIT_SCREEN)
            val zoomStart = runCatching { ZoomStartPosition.valueOf(prefs.zoomStart) }
                .getOrDefault(ZoomStartPosition.AUTOMATIC)

            val view = SubsamplingScaleImageView(context).apply {
                layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT)
                setMinimumTileDpi(180)
                setMinimumDpi(1)
                setDoubleTapZoomStyle(SubsamplingScaleImageView.ZOOM_FOCUS_CENTER)
                setPanLimit(SubsamplingScaleImageView.PAN_LIMIT_INSIDE)
                setCropBorders(prefs.cropBorders)
                // SSIV's native scale types compute the right minimum scale for each mode:
                // FIT_WIDTH -> viewWidth/sWidth (horizontal fit, vertical pan),
                // ORIGINAL -> 1:1 source pixels (no upscaling), FIT_HEIGHT -> viewHeight/sHeight,
                // FIT_SCREEN -> center-inside, SMART_FIT -> aspect-aware fit.
                setMinimumScaleType(
                    when (scaleType) {
                        MangaScaleType.FIT_SCREEN -> SubsamplingScaleImageView.SCALE_TYPE_CENTER_INSIDE
                        MangaScaleType.FIT_WIDTH -> SubsamplingScaleImageView.SCALE_TYPE_FIT_WIDTH
                        MangaScaleType.FIT_HEIGHT -> SubsamplingScaleImageView.SCALE_TYPE_FIT_HEIGHT
                        MangaScaleType.ORIGINAL -> SubsamplingScaleImageView.SCALE_TYPE_ORIGINAL_SIZE
                        MangaScaleType.SMART_FIT -> SubsamplingScaleImageView.SCALE_TYPE_SMART_FIT
                    },
                )
                setOnImageEventListener(object : SubsamplingScaleImageView.DefaultOnImageEventListener() {
                    override fun onReady() {
                        maxScale = maxOf(minScale * 5f, 3f)
                        setDoubleTapZoomScale(minScale * 2f)
                        val anchorX = when (zoomStart) {
                            ZoomStartPosition.LEFT -> 0f
                            ZoomStartPosition.RIGHT -> sWidth.toFloat()
                            ZoomStartPosition.CENTER -> sWidth / 2f
                            ZoomStartPosition.AUTOMATIC -> when {
                                scaleType == MangaScaleType.FIT_WIDTH || scaleType == MangaScaleType.ORIGINAL -> sWidth / 2f
                                isReversed -> sWidth.toFloat()
                                else -> 0f
                            }
                        }
                        setScaleAndCenter(minScale, PointF(anchorX, 0f))
                    }

                    override fun onImageLoadError(e: Exception) {
                        showDecodeError(DEFAULT_DECODE_ERROR)
                    }
                })
                setImage(ImageSource.uri(context, android.net.Uri.fromFile(ready.file)))
            }
            ssiv = view
            applyLayerFilter(view, currentFilter)
            addView(view, 0)
        }
    }

    private val layerPaint = Paint()

    /**
     * Returns true if the active page can still pan in [dirSign] (`-1` = toward start/top,
     * `+1` = toward end/bottom). Room is computed from the actual viewport/source geometry rather
     * than zoom alone, so a fit-width page taller than the screen can still pan vertically at
     * minimum scale before an edge pull takes over (zoom-pan-aware edge pull for LTR/RTL/VERTICAL).
     */
    fun canPanInDirection(horizontal: Boolean, dirSign: Int): Boolean {
        val img = ssiv
        if (img != null && img.isReady) {
            val center = img.center ?: return false
            val halfVisible = if (horizontal) {
                img.width / (2f * img.scale)
            } else {
                img.height / (2f * img.scale)
            }
            val sourceSize = if (horizontal) img.sWidth else img.sHeight
            val centerAxis = if (horizontal) center.x else center.y
            val hasRoom = if (dirSign < 0) {
                centerAxis > halfVisible + 2f
            } else {
                centerAxis < sourceSize - halfVisible - 2f
            }
            if (hasRoom) return true
        }
        val pv = photoView
        if (pv != null) {
            if (pv.scale <= pv.minimumScale * 1.02f) return false
            return if (horizontal) pv.canScrollHorizontally(dirSign) else pv.canScrollVertically(dirSign)
        }
        return false
    }

    fun applyColorFilter(filter: ColorFilter?) {
        if (currentFilter == filter) return
        currentFilter = filter
        photoView?.colorFilter = filter
        ssiv?.let { applyLayerFilter(it, filter) }
    }

    private fun applyLayerFilter(view: SubsamplingScaleImageView, filter: ColorFilter?) {
        if (filter == null) {
            if (view.layerType != LAYER_TYPE_NONE) {
                view.setLayerType(LAYER_TYPE_NONE, null)
            }
        } else {
            layerPaint.colorFilter = filter
            view.setLayerType(LAYER_TYPE_HARDWARE, layerPaint)
        }
    }

    private fun clearImageViews() {
        ssiv?.let {
            it.recycle()
            removeView(it)
        }
        ssiv = null
        photoView?.let {
            it.setImageDrawable(null)
            removeView(it)
        }
        photoView = null
    }

    fun unbind() {
        job?.cancel()
        job = null
        clearImageViews()
    }

    private companion object {
        const val DEFAULT_DECODE_ERROR = "Couldn't decode this page. Tap Retry to download it again."
    }
}
