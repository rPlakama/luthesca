package dev.luthesca.mobile.feature.reader.manga.viewer.webtoon

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapRegionDecoder
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.Rect
import android.os.Build
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewGroup
import android.view.animation.DecelerateInterpolator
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
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.WorkTransition
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import java.io.File
import java.util.WeakHashMap
import kotlin.math.abs

/**
 * Mihon-inspired Webtoon & Continuous-Vertical Viewer:
 * - `WebtoonFrame` runs `ScaleGestureDetector` + `GestureDetector` outside the scaled RecyclerView.
 * - `WebtoonRecyclerView` scales/pans the entire viewport (`0.5x..3x`), double-tap toggles `1x↔2x`.
 * - `WebtoonStripImageView` slices tall images into ~4 MB immutable bitmap strips, draws only
 *   `clipRect`-visible strips, and recycles pages >64 MB on `onDetachedFromWindow()` while preserving
 *   measured aspect ratio so scrolling never jumps.
 */
class WebtoonViewer(
    private val isContinuous: Boolean = true,
) : MangaViewer {

    override val isScrollable: Boolean = true

    private var recyclerView: WebtoonRecyclerView? = null
    private var adapter: WebtoonAdapter? = null
    private var items: List<ViewerItem> = emptyList()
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
                            if (item is ViewerItem.SinglePage) {
                                onPageChanged(item.page.index)
                            }
                        }
                    })
                }
                val adp = WebtoonAdapter(
                    scope = scope,
                    isContinuous = isContinuous,
                    onRetryPage = onRetryPage,
                    onOpenNeighborWork = onOpenNeighborWork,
                )
                rv.adapter = adp
                recyclerView = rv
                adapter = adp

                WebtoonFrame(ctx, rv).apply {
                    onSingleTap = { x, y ->
                        if (width > 0 && height > 0) {
                            onTapNormalized(x / width.toFloat(), y / height.toFloat())
                        }
                    }
                }
            },
            update = {
                val adp = adapter ?: return@AndroidView
                val rv = recyclerView ?: return@AndroidView
                val changed = this.items !== items && this.items.size != items.size
                this.items = items
                adp.updateConfig(prefs, pageColorFilter)
                if (changed || adp.itemCount == 0) {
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
        val delta = (rv.resources.displayMetrics.heightPixels * 3) / 4
        rv.smoothScrollBy(0, delta)
    }

    override fun moveBackward() {
        val rv = recyclerView ?: return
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
    }
}

private class WebtoonFrame(
    context: Context,
    private val recycler: WebtoonRecyclerView,
) : FrameLayout(context) {

    var onSingleTap: ((Float, Float) -> Unit)? = null

    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(detector: ScaleGestureDetector): Boolean {
                recycler.onScaleBy(detector.scaleFactor)
                return true
            }
        },
    )

    private val gestureDetector = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onSingleTapConfirmed(e: MotionEvent): Boolean {
                onSingleTap?.invoke(e.x, e.y)
                return true
            }

            override fun onDoubleTap(e: MotionEvent): Boolean {
                recycler.toggleDoubleTapZoom()
                return true
            }

            override fun onScroll(
                e1: MotionEvent?,
                e2: MotionEvent,
                distanceX: Float,
                distanceY: Float,
            ): Boolean {
                if (recycler.currentScale > 1f) {
                    recycler.panBy(-distanceX, 0f)
                }
                return false
            }
        },
    )

    init {
        addView(
            recycler,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        scaleDetector.onTouchEvent(ev)
        gestureDetector.onTouchEvent(ev)
        return super.dispatchTouchEvent(ev)
    }
}

private class WebtoonRecyclerView(context: Context) : RecyclerView(context) {

    var currentScale: Float = 1f
        private set

    private var zoomAnimator: ValueAnimator? = null

    fun onScaleBy(factor: Float) {
        setZoomScale((currentScale * factor).coerceIn(MIN_SCALE, MAX_SCALE))
    }

    fun toggleDoubleTapZoom() {
        val target = if (currentScale > 1.05f) 1f else 2f
        zoomAnimator?.cancel()
        zoomAnimator = ValueAnimator.ofFloat(currentScale, target).apply {
            duration = 200L
            interpolator = DecelerateInterpolator()
            addUpdateListener { anim ->
                setZoomScale(anim.animatedValue as Float)
            }
            start()
        }
    }

    fun panBy(dx: Float, dy: Float) {
        if (currentScale <= 1f) {
            translationX = 0f
            return
        }
        val maxOffsetX = (width * (currentScale - 1f)) / 2f
        translationX = (translationX + dx).coerceIn(-maxOffsetX, maxOffsetX)
        if (abs(dy) > 0f) scrollBy(0, -dy.toInt())
    }

    private fun setZoomScale(newScale: Float) {
        currentScale = newScale
        scaleX = newScale
        scaleY = newScale
        if (newScale <= 1f) {
            translationX = 0f
        } else {
            val maxOffsetX = (width * (newScale - 1f)) / 2f
            translationX = translationX.coerceIn(-maxOffsetX, maxOffsetX)
        }
    }

    companion object {
        private const val MIN_SCALE = 0.5f
        private const val MAX_SCALE = 3.0f
    }
}

private class WebtoonAdapter(
    private val scope: CoroutineScope,
    private val isContinuous: Boolean,
    private val onRetryPage: (Int) -> Unit,
    private val onOpenNeighborWork: (String) -> Unit,
) : RecyclerView.Adapter<RecyclerView.ViewHolder>() {

    private var items: List<ViewerItem> = emptyList()
    private var prefs: MangaReaderPrefs = MangaReaderPrefs()
    private var colorFilter: ColorFilter? = null
    private val boundStripViews = WeakHashMap<WebtoonStripImageView, Boolean>()

    fun submitItems(newItems: List<ViewerItem>) {
        items = newItems
        notifyDataSetChanged()
    }

    fun updateConfig(newPrefs: MangaReaderPrefs, filter: ColorFilter?) {
        val padChanged = prefs.webtoonSidePaddingPercent != newPrefs.webtoonSidePaddingPercent
        prefs = newPrefs
        colorFilter = filter
        updateColorFilter(filter)
        if (padChanged) notifyDataSetChanged()
    }

    fun updateColorFilter(filter: ColorFilter?) {
        colorFilter = filter
        boundStripViews.keys.forEach { it.setPageColorFilter(filter) }
    }

    override fun getItemCount(): Int = items.size

    override fun getItemViewType(position: Int): Int = when (items[position]) {
        is ViewerItem.Transition -> TYPE_TRANSITION
        else -> TYPE_PAGE
    }

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RecyclerView.ViewHolder {
        val ctx = parent.context
        return if (viewType == TYPE_TRANSITION) {
            val container = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER
                setPadding(48, 96, 48, 96)
                layoutParams = RecyclerView.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                )
            }
            TransitionVH(container, onOpenNeighborWork)
        } else {
            val frame = FrameLayout(ctx).apply {
                layoutParams = RecyclerView.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                )
            }
            PageVH(frame, scope, boundStripViews, onRetryPage)
        }
    }

    override fun onBindViewHolder(holder: RecyclerView.ViewHolder, position: Int) {
        val item = items[position]
        when (holder) {
            is PageVH -> {
                val page = when (item) {
                    is ViewerItem.SinglePage -> item.page
                    is ViewerItem.SpreadPage -> item.first
                    is ViewerItem.Transition -> return
                }
                val screenW = holder.itemView.resources.displayMetrics.widthPixels
                val sidePadPx = (screenW * prefs.webtoonSidePaddingPercent.coerceIn(0, 25)) / 100
                val bottomGapPx = if (isContinuous) 0 else (15 * holder.itemView.resources.displayMetrics.density).toInt()
                holder.bind(page, sidePadPx, bottomGapPx, colorFilter)
            }

            is TransitionVH -> {
                if (item is ViewerItem.Transition) holder.bind(item.transition)
            }
        }
    }

    override fun onViewRecycled(holder: RecyclerView.ViewHolder) {
        if (holder is PageVH) holder.unbind()
        super.onViewRecycled(holder)
    }

    private class PageVH(
        private val container: FrameLayout,
        private val scope: CoroutineScope,
        private val registry: WeakHashMap<WebtoonStripImageView, Boolean>,
        private val onRetryPage: (Int) -> Unit,
    ) : RecyclerView.ViewHolder(container) {

        private var job: Job? = null
        private val stripView = WebtoonStripImageView(container.context).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        private val progressBar = ProgressBar(container.context).apply {
            isIndeterminate = true
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
        }
        private val retryButton = Button(container.context).apply {
            text = "Retry page"
            visibility = View.GONE
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
        }

        init {
            container.addView(stripView)
            container.addView(progressBar)
            container.addView(retryButton)
            registry[stripView] = true
        }

        fun bind(page: MangaPage, sidePadPx: Int, bottomGapPx: Int, filter: ColorFilter?) {
            unbind()
            val lp = container.layoutParams as RecyclerView.LayoutParams
            lp.setMargins(sidePadPx, 0, sidePadPx, bottomGapPx)
            container.layoutParams = lp

            stripView.setAspectHint(page.width, page.height)
            stripView.setPageColorFilter(filter)
            retryButton.setOnClickListener { onRetryPage(page.index) }

            job = scope.launch {
                page.state.collect { state ->
                    when (state) {
                        PageLoadState.Queue, is PageLoadState.Loading -> {
                            progressBar.visibility = View.VISIBLE
                            retryButton.visibility = View.GONE
                        }

                        is PageLoadState.Error -> {
                            progressBar.visibility = View.GONE
                            retryButton.visibility = View.VISIBLE
                        }

                        is PageLoadState.Ready -> {
                            progressBar.visibility = View.GONE
                            retryButton.visibility = View.GONE
                            stripView.loadFile(state.file, scope)
                        }
                    }
                }
            }
        }

        fun unbind() {
            job?.cancel()
            job = null
            stripView.clear()
        }
    }

    private class TransitionVH(
        private val container: LinearLayout,
        private val onOpenNeighborWork: (String) -> Unit,
    ) : RecyclerView.ViewHolder(container) {
        fun bind(transition: WorkTransition) {
            container.removeAllViews()
            val ctx = container.context
            val title = TextView(ctx).apply {
                setTextColor(Color.WHITE)
                textSize = 18f
                gravity = Gravity.CENTER
                text = when (transition) {
                    is WorkTransition.Prev -> "Previous: ${transition.prevWork?.title.orEmpty()}"
                    is WorkTransition.Next -> "Finished ${transition.currentTitle}"
                }
            }
            container.addView(title)
            val neighbor = when (transition) {
                is WorkTransition.Prev -> transition.prevWork
                is WorkTransition.Next -> transition.nextWork
            }
            if (neighbor != null) {
                val btn = Button(ctx).apply {
                    text = if (transition is WorkTransition.Prev) "Open previous" else "Open next: ${neighbor.title}"
                    setOnClickListener { onOpenNeighborWork(neighbor.id) }
                }
                container.addView(btn)
            }
        }
    }

    companion object {
        private const val TYPE_PAGE = 0
        private const val TYPE_TRANSITION = 1
    }
}

/**
 * Mihon's `WebtoonStripImageView` pattern:
 * - Decodes tall images into immutable ~4 MB horizontal bitmap strips (serialized via [decodeSemaphore]).
 * - `onDraw` checks `canvas.getClipBounds` to draw only visible strips.
 * - `onDetachedFromWindow` recycles bitmaps when total page bytes > 64 MB while keeping
 *   `imageWidth`/`imageHeight` intact so layout never jumps; reloads automatically on re-attach.
 */
class WebtoonStripImageView(context: Context) : View(context) {

    private var imageWidth = 0
    private var imageHeight = 0
    private var strips: List<Bitmap> = emptyList()
    private var totalBytes: Long = 0L
    private var currentFile: File? = null
    private var decodeJob: Job? = null
    private var lastScope: CoroutineScope? = null

    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val clipRect = Rect()
    private val destRect = Rect()

    fun setAspectHint(w: Int, h: Int) {
        if (w > 0 && h > 0 && (imageWidth == 0 || imageHeight == 0)) {
            imageWidth = w
            imageHeight = h
            requestLayout()
        }
    }

    fun setPageColorFilter(filter: ColorFilter?) {
        paint.colorFilter = filter
        invalidate()
    }

    fun loadFile(file: File, scope: CoroutineScope) {
        if (currentFile == file && strips.isNotEmpty()) return
        currentFile = file
        lastScope = scope
        val targetWidth = resources.displayMetrics.widthPixels.coerceIn(720, 2048)
        decodeJob?.cancel()
        decodeJob = scope.launch {
            val decoded = withContext(Dispatchers.IO) {
                decodeSemaphore.withPermit {
                    decodeIntoStrips(file, maxWidth = targetWidth) { isActive }
                }
            }
            if (decoded != null) {
                recycleStrips()
                imageWidth = decoded.width
                imageHeight = decoded.height
                strips = decoded.strips
                totalBytes = decoded.totalBytes
                requestLayout()
                invalidate()
            }
        }
    }

    fun clear() {
        decodeJob?.cancel()
        decodeJob = null
        currentFile = null
        recycleStrips()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val measuredW = MeasureSpec.getSize(widthMeasureSpec)
        val measuredH = if (imageWidth > 0 && imageHeight > 0 && measuredW > 0) {
            ((measuredW.toLong() * imageHeight) / imageWidth).toInt().coerceAtLeast(1)
        } else {
            (measuredW * 1.4f).toInt().coerceAtLeast(300)
        }
        setMeasuredDimension(measuredW, measuredH)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (strips.isEmpty() || width <= 0 || height <= 0) return
        canvas.getClipBounds(clipRect)

        val scale = width.toFloat() / imageWidth.coerceAtLeast(1)
        var yCursor = 0f
        for (strip in strips) {
            val stripDrawHeight = strip.height * scale
            val top = yCursor.toInt()
            val bottom = (yCursor + stripDrawHeight).toInt()
            yCursor += stripDrawHeight

            if (bottom < clipRect.top) continue
            if (top > clipRect.bottom) break

            destRect.set(0, top, width, bottom)
            canvas.drawBitmap(strip, null, destRect, paint)
        }
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        if (totalBytes > LARGE_PAGE_BYTES) {
            recycleStrips()
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        val f = currentFile
        val s = lastScope
        if (strips.isEmpty() && f != null && s != null) {
            loadFile(f, s)
        }
    }

    private fun recycleStrips() {
        strips.forEach { if (!it.isRecycled) it.recycle() }
        strips = emptyList()
        totalBytes = 0L
    }

    private data class DecodedStrips(
        val width: Int,
        val height: Int,
        val strips: List<Bitmap>,
        val totalBytes: Long,
    )

    companion object {
        private const val TARGET_STRIP_BYTES = 4L * 1024L * 1024L
        private const val LARGE_PAGE_BYTES = 24L * 1024L * 1024L
        private val decodeSemaphore = Semaphore(1)

        private fun decodeIntoStrips(
            file: File,
            maxWidth: Int,
            isStillActive: () -> Boolean,
        ): DecodedStrips? = runCatching {
            if (!isStillActive()) return null
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.absolutePath, bounds)
            val srcW = bounds.outWidth
            val srcH = bounds.outHeight
            if (srcW <= 0 || srcH <= 0) return null

            var sampleSize = 1
            while (srcW / (sampleSize * 2) >= maxWidth) {
                sampleSize *= 2
            }
            val effW = (srcW / sampleSize).coerceAtLeast(1)
            val bytesPerRow = effW.toLong() * 4L
            val stripSrcHeight = ((TARGET_STRIP_BYTES / bytesPerRow).toInt() * sampleSize)
                .coerceIn(512, srcH)

            val regionDecoder = runCatching {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    BitmapRegionDecoder.newInstance(file.absolutePath)
                } else {
                    @Suppress("DEPRECATION")
                    BitmapRegionDecoder.newInstance(file.absolutePath, false)
                }
            }.getOrNull()

            if (regionDecoder == null || srcH <= stripSrcHeight) {
                regionDecoder?.recycle()
                if (!isStillActive()) return null
                val opts = BitmapFactory.Options().apply {
                    inSampleSize = sampleSize
                    inPreferredConfig = Bitmap.Config.RGB_565
                }
                val bmp = BitmapFactory.decodeFile(file.absolutePath, opts) ?: return null
                if (!isStillActive()) {
                    bmp.recycle()
                    return null
                }
                return DecodedStrips(bmp.width, bmp.height, listOf(bmp), bmp.allocationByteCount.toLong())
            }

            val result = mutableListOf<Bitmap>()
            var total = 0L
            var y = 0
            val opts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.RGB_565
            }
            try {
                while (y < srcH) {
                    if (!isStillActive()) {
                        result.forEach { if (!it.isRecycled) it.recycle() }
                        return null
                    }
                    val endY = (y + stripSrcHeight).coerceAtMost(srcH)
                    val region = regionDecoder.decodeRegion(Rect(0, y, srcW, endY), opts)
                    if (region != null) {
                        result += region
                        total += region.allocationByteCount.toLong()
                    }
                    y = endY
                }
            } catch (t: Throwable) {
                result.forEach { if (!it.isRecycled) it.recycle() }
                throw t
            } finally {
                regionDecoder.recycle()
            }

            if (result.isEmpty()) return null
            val outW = result.first().width
            val outH = result.sumOf { it.height }
            DecodedStrips(outW, outH, result, total)
        }.getOrNull()
    }
}
