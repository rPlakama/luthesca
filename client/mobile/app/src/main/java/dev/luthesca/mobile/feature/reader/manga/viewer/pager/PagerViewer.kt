package dev.luthesca.mobile.feature.reader.manga.viewer.pager

import android.content.Context
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PointF
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidColorFilter
import androidx.compose.ui.viewinterop.AndroidView
import androidx.viewpager.widget.DirectionalViewPager
import androidx.viewpager.widget.PagerAdapter
import androidx.viewpager.widget.ViewPager
import coil3.load
import com.davemorrissey.labs.subscaleview.ImageSource
import com.davemorrissey.labs.subscaleview.SubsamplingScaleImageView
import com.github.chrisbanes.photoview.PhotoView
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.MangaScaleType
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.WorkTransition
import dev.luthesca.mobile.feature.reader.manga.model.ZoomStartPosition
import dev.luthesca.mobile.feature.reader.manga.viewer.DisallowInterceptBarrier
import dev.luthesca.mobile.feature.reader.manga.viewer.GestureDetectorWithLongTap
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * Mihon-inspired Pager Viewer supporting LTR, RTL (reversed list), Vertical paging,
 * Mihon's SSIV fork (`setCropBorders`, scale types, zoom start), `PhotoView` for animated images,
 * double-page spreads, and `DisallowInterceptBarrier` for smooth Compose pointer handoff.
 */
class PagerViewer(
    private val isHorizontal: Boolean = true,
    private val isReversed: Boolean = false,
) : MangaViewer {

    override val isScrollable: Boolean = false

    private var pager: LuthescaDirectionalPager? = null
    private var adapter: LuthescaPagerAdapter? = null
    private var displayedItems: List<ViewerItem> = emptyList()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @Composable
    override fun Content(
        items: List<ViewerItem>,
        initialPageIndex: Int,
        prefs: MangaReaderPrefs,
        onPageChanged: (Int) -> Unit,
        onTapNormalized: (Float, Float) -> Unit,
        onRetryPage: (Int) -> Unit,
        onOpenNeighborWork: (String) -> Unit,
        modifier: Modifier,
    ) {
        val pageColorFilter = LocalPageColorFilter.current?.asAndroidColorFilter()

        DisposableEffect(this) {
            onDispose { destroy() }
        }

        AndroidView(
            modifier = modifier,
            factory = { ctx ->
                val barrier = DisallowInterceptBarrier(ctx)
                val vp = LuthescaDirectionalPager(ctx, isHorizontal = isHorizontal).apply {
                    offscreenPageLimit = 1
                    descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
                    onSingleTap = { x, y ->
                        if (width > 0 && height > 0) {
                            onTapNormalized(x / width.toFloat(), y / height.toFloat())
                        }
                    }
                    addOnPageChangeListener(object : ViewPager.SimpleOnPageChangeListener() {
                        override fun onPageSelected(position: Int) {
                            val item = displayedItems.getOrNull(position) ?: return
                            val pageIdx = when (item) {
                                is ViewerItem.SinglePage -> item.page.index
                                is ViewerItem.SpreadPage -> minOf(item.first.index, item.second.index)
                                is ViewerItem.Transition -> null
                            }
                            if (pageIdx != null) {
                                onPageChanged(pageIdx)
                            }
                        }
                    })
                }
                val adp = LuthescaPagerAdapter(
                    scope = scope,
                    isReversed = isReversed,
                    onRetryPage = onRetryPage,
                    onOpenNeighborWork = onOpenNeighborWork,
                )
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
                val listChanged = displayedItems !== ordered && displayedItems.size != ordered.size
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
        val delta = if (isReversed) -1 else 1
        val next = (vp.currentItem + delta).coerceIn(0, (vp.adapter?.count ?: 1) - 1)
        vp.setCurrentItem(next, true)
    }

    override fun moveBackward() {
        val vp = pager ?: return
        val delta = if (isReversed) 1 else -1
        val prev = (vp.currentItem + delta).coerceIn(0, (vp.adapter?.count ?: 1) - 1)
        vp.setCurrentItem(prev, true)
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
    }

    private fun findAdapterPosition(list: List<ViewerItem>, pageIndex: Int): Int {
        val idx = list.indexOfFirst { item ->
            when (item) {
                is ViewerItem.SinglePage -> item.page.index == pageIndex
                is ViewerItem.SpreadPage -> item.first.index == pageIndex || item.second.index == pageIndex
                is ViewerItem.Transition -> false
            }
        }
        return if (idx >= 0) idx else 0
    }
}

private class LuthescaDirectionalPager(
    context: Context,
    isHorizontal: Boolean,
) : DirectionalViewPager(context, isHorizontal) {

    var onSingleTap: ((Float, Float) -> Unit)? = null

    private val gestureDetector = GestureDetectorWithLongTap(
        context,
        object : GestureDetectorWithLongTap.Listener() {
            override fun onSingleTap(e: MotionEvent) {
                onSingleTap?.invoke(e.x, e.y)
            }
        },
    )

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        gestureDetector.onTouchEvent(ev)
        return try {
            super.dispatchTouchEvent(ev)
        } catch (_: IllegalArgumentException) {
            false
        } catch (_: IndexOutOfBoundsException) {
            false
        }
    }

    override fun executeKeyEvent(event: android.view.KeyEvent): Boolean = false
}

private class LuthescaPagerAdapter(
    private val scope: CoroutineScope,
    private val isReversed: Boolean,
    private val onRetryPage: (Int) -> Unit,
    private val onOpenNeighborWork: (String) -> Unit,
) : PagerAdapter() {

    private var items: List<ViewerItem> = emptyList()
    private var prefs: MangaReaderPrefs = MangaReaderPrefs()
    private var colorFilter: ColorFilter? = null
    private val activeHolders = mutableSetOf<PageSlotView>()

    fun submitItems(newItems: List<ViewerItem>) {
        items = newItems
        notifyDataSetChanged()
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
                tag = listOf(leftSlot, rightSlot)
            }

            is ViewerItem.Transition -> buildTransitionView(ctx, item.transition, onOpenNeighborWork)
        }
        container.addView(view)
        return view
    }

    override fun destroyItem(container: ViewGroup, position: Int, obj: Any) {
        val view = obj as View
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

    private fun buildTransitionView(
        context: Context,
        transition: WorkTransition,
        onOpenNeighborWork: (String) -> Unit,
    ): View {
        return LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setPadding(48, 48, 48, 48)
            setBackgroundColor(Color.parseColor("#141218"))

            val heading = TextView(context).apply {
                setTextColor(Color.WHITE)
                textSize = 20f
                gravity = Gravity.CENTER
                text = when (transition) {
                    is WorkTransition.Prev -> "Previous in series"
                    is WorkTransition.Next -> "Finished ${transition.currentTitle}"
                }
            }
            addView(heading)

            val neighbor = when (transition) {
                is WorkTransition.Prev -> transition.prevWork
                is WorkTransition.Next -> transition.nextWork
            }
            val sub = TextView(context).apply {
                setTextColor(Color.LTGRAY)
                textSize = 15f
                gravity = Gravity.CENTER
                setPadding(0, 16, 0, 32)
                text = neighbor?.title ?: "No more works in this series."
            }
            addView(sub)

            if (neighbor != null) {
                val btn = Button(context).apply {
                    text = if (transition is WorkTransition.Prev) "Open previous" else "Open next"
                    setOnClickListener { onOpenNeighborWork(neighbor.id) }
                }
                addView(btn)
            }
        }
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

        job = scope.launch {
            page.state.collect { state ->
                when (state) {
                    PageLoadState.Queue, is PageLoadState.Loading -> {
                        progressBar.visibility = VISIBLE
                        errorContainer.visibility = GONE
                    }

                    is PageLoadState.Error -> {
                        progressBar.visibility = GONE
                        errorText.text = state.message
                        errorContainer.visibility = VISIBLE
                    }

                    is PageLoadState.Ready -> {
                        progressBar.visibility = GONE
                        errorContainer.visibility = GONE
                        showImage(state, prefs)
                    }
                }
            }
        }
    }

    private fun showImage(ready: PageLoadState.Ready, prefs: MangaReaderPrefs) {
        clearImageViews()
        if (ready.isAnimated) {
            val pv = PhotoView(context).apply {
                layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT)
                maximumScale = 5f
                mediumScale = 2f
                colorFilter = currentFilter
                load(ready.file)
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
                setMinimumScaleType(
                    when (scaleType) {
                        MangaScaleType.FIT_SCREEN -> SubsamplingScaleImageView.SCALE_TYPE_CENTER_INSIDE
                        MangaScaleType.FIT_WIDTH -> SubsamplingScaleImageView.SCALE_TYPE_CUSTOM
                        MangaScaleType.FIT_HEIGHT -> SubsamplingScaleImageView.SCALE_TYPE_CENTER_CROP
                        MangaScaleType.ORIGINAL -> SubsamplingScaleImageView.SCALE_TYPE_CUSTOM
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
                            ZoomStartPosition.AUTOMATIC -> if (isReversed) sWidth.toFloat() else 0f
                        }
                        setScaleAndCenter(minScale, PointF(anchorX, 0f))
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
}
