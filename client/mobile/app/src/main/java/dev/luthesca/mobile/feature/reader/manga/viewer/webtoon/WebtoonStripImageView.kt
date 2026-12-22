package dev.luthesca.mobile.feature.reader.manga.viewer.webtoon

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapRegionDecoder
import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.Rect
import android.os.Build
import android.view.View
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Pure strip-decode plan for one tall webtoon page.
 *
 * Strips are decoded as `RGB_565` (2 bytes/pixel), so the per-row byte budget must use **2 bytes**
 * per effective pixel — the previous code budgeted 4 bytes/px (ARGB_8888), producing ~2x larger
 * strips than the 4 MB target. [stripSourceHeight] is in source-image rows (before `inSampleSize`).
 */
data class WebtoonStripPlan(
    val sampleSize: Int,
    val effectiveWidth: Int,
    val stripSourceHeight: Int,
)

object WebtoonStripPlanner {
    const val TARGET_STRIP_BYTES = 4L * 1024L * 1024L
    const val LARGE_PAGE_BYTES = 24L * 1024L * 1024L

    /** `Bitmap.Config.RGB_565` = 2 bytes per pixel. */
    const val BYTES_PER_PIXEL_RGB_565 = 2L
    const val MIN_STRIP_SOURCE_HEIGHT = 512

    fun plan(
        srcWidth: Int,
        srcHeight: Int,
        maxWidth: Int,
        targetStripBytes: Long = TARGET_STRIP_BYTES,
        bytesPerPixel: Long = BYTES_PER_PIXEL_RGB_565,
    ): WebtoonStripPlan? {
        if (srcWidth <= 0 || srcHeight <= 0 || maxWidth <= 0 || targetStripBytes <= 0 || bytesPerPixel <= 0) {
            return null
        }
        var sampleSize = 1
        while (srcWidth / (sampleSize * 2) >= maxWidth) {
            sampleSize *= 2
        }
        val effectiveWidth = (srcWidth / sampleSize).coerceAtLeast(1)
        val bytesPerRow = effectiveWidth.toLong() * bytesPerPixel
        val minHeight = minOf(MIN_STRIP_SOURCE_HEIGHT, srcHeight)
        val rawStripHeight = ((targetStripBytes / bytesPerRow).toInt() * sampleSize)
            .coerceIn(minHeight, srcHeight)
        return WebtoonStripPlan(
            sampleSize = sampleSize,
            effectiveWidth = effectiveWidth,
            stripSourceHeight = rawStripHeight,
        )
    }
}

/**
 * Mihon's `WebtoonStripImageView` pattern:
 * - Decodes tall images into immutable ~4 MB horizontal RGB_565 bitmap strips (serialized via [decodeSemaphore]).
 * - `onDraw` checks `canvas.getClipBounds` to draw only visible strips.
 * - `onDetachedFromWindow` recycles bitmaps when total page bytes > [WebtoonStripPlanner.LARGE_PAGE_BYTES]
 *   while keeping `imageWidth`/`imageHeight` intact so layout never jumps; reloads automatically on re-attach.
 * - Decode failures invoke the `onError` callback so the holder can show an inline "Retry page" affordance
 *   (which evicts the cached file and re-downloads).
 */
class WebtoonStripImageView(context: Context) : View(context) {

    private var imageWidth = 0
    private var imageHeight = 0
    private var strips: List<Bitmap> = emptyList()
    private var totalBytes: Long = 0L
    private var currentFile: File? = null
    private var decodeJob: Job? = null
    private var lastScope: CoroutineScope? = null
    private var lastErrorCallback: () -> Unit = {}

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

    fun loadFile(file: File, scope: CoroutineScope, onError: () -> Unit = {}) {
        // Already decoded, or a decode for the same file is in flight -> nothing to do.
        if (currentFile == file && (strips.isNotEmpty() || decodeJob?.isActive == true)) return
        currentFile = file
        lastScope = scope
        lastErrorCallback = onError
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
            } else if (isActive) {
                onError()
            }
        }
    }

    fun clear() {
        decodeJob?.cancel()
        decodeJob = null
        currentFile = null
        lastScope = null
        lastErrorCallback = {}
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
        if (totalBytes > WebtoonStripPlanner.LARGE_PAGE_BYTES) {
            recycleStrips()
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        val f = currentFile
        val s = lastScope
        if (strips.isEmpty() && f != null && s != null) {
            loadFile(f, s, lastErrorCallback)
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

            // RGB_565 strips: bytesPerRow is width * 2 (see WebtoonStripPlanner).
            val plan = WebtoonStripPlanner.plan(srcW, srcH, maxWidth) ?: return null

            val regionDecoder = runCatching {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    BitmapRegionDecoder.newInstance(file.absolutePath)
                } else {
                    @Suppress("DEPRECATION")
                    BitmapRegionDecoder.newInstance(file.absolutePath, false)
                }
            }.getOrNull()

            if (regionDecoder == null || srcH <= plan.stripSourceHeight) {
                regionDecoder?.recycle()
                if (!isStillActive()) return null
                val opts = BitmapFactory.Options().apply {
                    inSampleSize = plan.sampleSize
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
                inSampleSize = plan.sampleSize
                inPreferredConfig = Bitmap.Config.RGB_565
            }
            try {
                while (y < srcH) {
                    if (!isStillActive()) {
                        result.forEach { if (!it.isRecycled) it.recycle() }
                        return null
                    }
                    val endY = (y + plan.stripSourceHeight).coerceAtMost(srcH)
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
