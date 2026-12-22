package dev.luthesca.mobile.feature.reader.manga.viewer.webtoon

import android.animation.ValueAnimator
import android.content.Context
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.ViewConfiguration
import android.view.animation.DecelerateInterpolator
import android.widget.FrameLayout
import androidx.recyclerview.widget.RecyclerView
import dev.luthesca.mobile.feature.reader.shared.PullEdge
import dev.luthesca.mobile.feature.reader.shared.isAxisAligned
import kotlin.math.abs

/**
 * Touch wrapper around the zoomable [WebtoonRecyclerView]:
 * - Handles pinch zoom + double-tap zoom outside the scaled view.
 * - Owns the top/bottom edge-pull detection (`onEdgePullDelta/Release/Cancel`) and only starts a
 *   pull when the RecyclerView is genuinely at the top/bottom boundary, so the shared stretchy
 *   chapter arrow works identically in Webtoon and Continuous-Vertical modes.
 * - Single taps are forwarded normalized to [onSingleTap] for the tap-zone navigation mapping.
 */
internal class WebtoonFrame(
    context: Context,
    private val recycler: WebtoonRecyclerView,
) : FrameLayout(context) {

    var onSingleTap: ((Float, Float) -> Unit)? = null
    var onEdgePullDelta: ((PullEdge, Float) -> Boolean)? = null
    var onEdgePullRelease: (() -> Unit)? = null
    var onEdgePullCancel: (() -> Unit)? = null

    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private var activePointerId = MotionEvent.INVALID_POINTER_ID
    private var downX = 0f
    private var downY = 0f
    private var lastY = 0f
    private var pullingEdge: PullEdge? = null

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
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                activePointerId = ev.getPointerId(0)
                downX = ev.x
                downY = ev.y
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
                if (ptrIdx >= 0 && ev.pointerCount == 1 && !scaleDetector.isInProgress) {
                    val x = ev.getX(ptrIdx)
                    val y = ev.getY(ptrIdx)
                    val stepDy = y - lastY
                    val totalDx = x - downX
                    val totalDy = y - downY
                    lastY = y

                    val activeEdge = pullingEdge
                    if (activeEdge != null) {
                        val signedStep = if (activeEdge == PullEdge.TOP) stepDy else -stepDy
                        val consumed = onEdgePullDelta?.invoke(activeEdge, signedStep) ?: false
                        if (!consumed) {
                            pullingEdge = null
                        }
                        return true
                    }

                    if (abs(totalDy) > touchSlop && isAxisAligned(totalDy, totalDx)) {
                        if (totalDy > 0f && !recycler.canScrollVertically(-1)) {
                            if (onEdgePullDelta?.invoke(PullEdge.TOP, totalDy) == true) {
                                pullingEdge = PullEdge.TOP
                                cancelRecyclerTouch(ev)
                                return true
                            }
                        } else if (totalDy < 0f && !recycler.canScrollVertically(1)) {
                            if (onEdgePullDelta?.invoke(PullEdge.BOTTOM, -totalDy) == true) {
                                pullingEdge = PullEdge.BOTTOM
                                cancelRecyclerTouch(ev)
                                return true
                            }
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
        return super.dispatchTouchEvent(ev)
    }

    private fun cancelRecyclerTouch(ev: MotionEvent) {
        val cancelEv = MotionEvent.obtain(ev)
        cancelEv.action = MotionEvent.ACTION_CANCEL
        try {
            super.dispatchTouchEvent(cancelEv)
        } finally {
            cancelEv.recycle()
        }
    }
}

internal class WebtoonRecyclerView(context: Context) : RecyclerView(context) {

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
