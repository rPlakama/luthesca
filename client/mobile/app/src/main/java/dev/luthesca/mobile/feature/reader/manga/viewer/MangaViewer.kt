package dev.luthesca.mobile.feature.reader.manga.viewer

import android.content.Context
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.widget.FrameLayout
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ColorFilter
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.shared.ChapterEdgePullState
import dev.luthesca.mobile.feature.reader.shared.ChapterPullDirection
import dev.luthesca.mobile.feature.reader.shared.ChapterPullTarget

/**
 * Applied strictly to page images (grayscale / invert), never to HUD, loading indicators,
 * or chapter transition overlays — matching Mihon's `LocalPageColorFilter`.
 */
val LocalPageColorFilter = compositionLocalOf<ColorFilter?> { null }

/**
 * Pluggable Manga Viewer interface modeled directly on Mihon's `Viewer.kt`.
 * Enables swapping Classic SSIV / Webtoon hybrid (v1) and future WebGPU viewers cleanly.
 */
interface MangaViewer {
    val isScrollable: Boolean

    @Composable
    fun Content(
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
    )

    fun moveForward()
    fun moveBackward()
    fun jumpToPage(pageIndex: Int)
    fun destroy()
}

/**
 * Mihon's critical Compose interop fix: Compose's `AndroidView` pointer interop cancels
 * a gesture if a child re-allows intercepting mid-drag (e.g. handing a drag from a zoomed
 * SSIV page to `DirectionalViewPager` at its edge). Absorbing `requestDisallowInterceptTouchEvent`
 * at this barrier keeps edge handoffs silky smooth.
 */
class DisallowInterceptBarrier(context: Context) : FrameLayout(context) {
    override fun requestDisallowInterceptTouchEvent(disallowIntercept: Boolean) {
        // Intentionally absorb to prevent Compose interop from cancelling edge-handoff drags.
    }
}

/**
 * Mihon's `GestureDetectorWithLongTap` pattern: suppresses long-tap when the finger comes
 * back down within `doubleTapTimeout` so double-tap-and-drag quick-scale never triggers
 * long-press menus.
 */
open class GestureDetectorWithLongTap(
    context: Context,
    private val listener: Listener,
) : GestureDetector(context, listener) {

    private var lastUpTime = 0L
    private val doubleTapTimeout = ViewConfiguration.getDoubleTapTimeout().toLong()

    override fun onTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_UP) {
            lastUpTime = ev.eventTime
        }
        return super.onTouchEvent(ev)
    }

    open class Listener : SimpleOnGestureListener() {
        open fun onSingleTap(e: MotionEvent) {}
        override fun onSingleTapConfirmed(e: MotionEvent): Boolean {
            onSingleTap(e)
            return true
        }
    }

    fun isQuickScaleWindow(downTime: Long): Boolean =
        (downTime - lastUpTime) <= doubleTapTimeout
}
