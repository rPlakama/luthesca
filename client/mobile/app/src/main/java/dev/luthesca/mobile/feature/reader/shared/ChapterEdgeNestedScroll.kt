package dev.luthesca.mobile.feature.reader.shared

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.Velocity

/**
 * Shared [NestedScrollConnection] adapter driving [ChapterEdgePullState] from any Compose
 * scrollable container (`HorizontalPager` for paginated novels, `LazyColumn` for scroll novels).
 *
 * - `onPreScroll`: when a pull is already active, lets the user drag back smoothly to cancel
 *   before the underlying pager/list starts scrolling.
 * - `onPostScroll`: consumes unconsumed user-drag overscroll at start/end boundaries to stretch
 *   the M3 predictive-back arrow pill.
 * - `onPreFling`: commits the chapter/volume switch when armed, or triggers elastic snap-back.
 */
@Composable
fun rememberChapterEdgeNestedScrollConnection(
    pullState: ChapterEdgePullState,
    isHorizontal: Boolean,
    isAtStart: () -> Boolean,
    isAtEnd: () -> Boolean,
    prevTarget: () -> ChapterPullTarget,
    nextTarget: () -> ChapterPullTarget,
    onCommit: (ChapterPullDirection) -> Unit,
    isRtl: Boolean = false,
): NestedScrollConnection {
    val isAtStartRef = rememberUpdatedState(isAtStart)
    val isAtEndRef = rememberUpdatedState(isAtEnd)
    val prevTargetRef = rememberUpdatedState(prevTarget)
    val nextTargetRef = rememberUpdatedState(nextTarget)
    val onCommitRef = rememberUpdatedState(onCommit)

    return remember(pullState, isHorizontal, isRtl) {
        val startEdge = if (isHorizontal) PullEdge.START else PullEdge.TOP
        val endEdge = if (isHorizontal) PullEdge.END else PullEdge.BOTTOM

        fun startDirection(): ChapterPullDirection =
            if (isHorizontal && isRtl) ChapterPullDirection.NEXT else ChapterPullDirection.PREV

        fun endDirection(): ChapterPullDirection =
            if (isHorizontal && isRtl) ChapterPullDirection.PREV else ChapterPullDirection.NEXT

        fun targetFor(dir: ChapterPullDirection): ChapterPullTarget =
            if (dir == ChapterPullDirection.PREV) prevTargetRef.value() else nextTargetRef.value()

        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                if (source != NestedScrollSource.UserInput || !pullState.isPulling) {
                    return Offset.Zero
                }
                val edge = pullState.activeEdge ?: return Offset.Zero
                val axisDelta = if (isHorizontal) available.x else available.y
                if (axisDelta == 0f) return Offset.Zero

                val signedDelta = when (edge) {
                    PullEdge.START, PullEdge.TOP -> axisDelta
                    PullEdge.END, PullEdge.BOTTOM -> -axisDelta
                }
                val dir = if (edge == startEdge) startDirection() else endDirection()
                val consumed = pullState.onDragDelta(edge, dir, targetFor(dir), signedDelta)
                if (!consumed) return Offset.Zero
                return if (isHorizontal) Offset(available.x, 0f) else Offset(0f, available.y)
            }

            override fun onPostScroll(
                consumed: Offset,
                available: Offset,
                source: NestedScrollSource,
            ): Offset {
                if (source != NestedScrollSource.UserInput) return Offset.Zero
                val axisDelta = if (isHorizontal) available.x else available.y
                if (axisDelta == 0f) return Offset.Zero

                // Positive axisDelta means finger moved right/down (pulling from START/TOP edge).
                // Negative axisDelta means finger moved left/up (pulling from END/BOTTOM edge).
                if (axisDelta > 0f && isAtStartRef.value()) {
                    val dir = startDirection()
                    if (pullState.onDragDelta(startEdge, dir, targetFor(dir), axisDelta)) {
                        return if (isHorizontal) Offset(available.x, 0f) else Offset(0f, available.y)
                    }
                } else if (axisDelta < 0f && isAtEndRef.value()) {
                    val dir = endDirection()
                    if (pullState.onDragDelta(endEdge, dir, targetFor(dir), -axisDelta)) {
                        return if (isHorizontal) Offset(available.x, 0f) else Offset(0f, available.y)
                    }
                }
                return Offset.Zero
            }

            override suspend fun onPreFling(available: Velocity): Velocity {
                if (!pullState.isPulling) return Velocity.Zero
                val committed = pullState.onRelease()
                if (committed != null) {
                    onCommitRef.value(committed)
                }
                return available
            }
        }
    }
}
