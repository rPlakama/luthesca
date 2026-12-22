package dev.luthesca.mobile.feature.reader.shared

import android.content.Context
import android.os.Build
import android.provider.Settings
import android.view.HapticFeedbackConstants
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.FirstPage
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.sqrt

/**
 * Shared Material You 3 Expressive predictive-back-inspired stretchy chapter arrow overlay.
 *
 * Inherited by all mobile readers (Local Novel, AO3, Manga Pager LTR/RTL/Vertical, Manga Webtoon):
 * - Solid M3 tonal roles (`surfaceContainerHigh` → `primaryContainer` on threshold lock;
 *   `surfaceContainer` / `onSurfaceVariant` on muted start/end boundaries) driven by cover HCT palette.
 * - Stretchy asymmetric teardrop morphing into a full pill via `MotionScheme.expressive()`.
 * - Single crisp haptic tick on threshold lock, and reduced-motion crossfade fallback.
 */
@Composable
fun StretchyChapterEdgeOverlay(
    state: ChapterEdgePullState,
    hudVisible: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val snapshot = state.snapshot
    val edge = snapshot.edge
    val target = snapshot.target
    val context = LocalContext.current
    val view = LocalView.current
    val haptics = LocalHapticFeedback.current
    val reducedMotion = remember(context) { isReducedMotionEnabled(context) }

    val fastSpatial = MaterialTheme.motionScheme.fastSpatialSpec<Float>()
    val defaultSpatial = MaterialTheme.motionScheme.defaultSpatialSpec<Float>()
    val fastEffects = MaterialTheme.motionScheme.fastEffectsSpec<Float>()
    val colorSpec = MaterialTheme.motionScheme.fastEffectsSpec<androidx.compose.ui.graphics.Color>()

    // Single crisp haptic tick when transitioning PULLING -> ARMED.
    LaunchedEffect(snapshot.armedTickCount) {
        if (snapshot.armedTickCount > 0) {
            val performed = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                view.performHapticFeedback(HapticFeedbackConstants.GESTURE_THRESHOLD_ACTIVATE)
            } else {
                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            }
            if (!performed) {
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            }
        }
    }

    // Drive elastic spring snap-back (CANCELLING) or expressive surge-out (COMMITTING).
    val releaseProgress = remember { Animatable(1f) }
    val commitSurge = remember { Animatable(0f) }

    LaunchedEffect(snapshot.phase) {
        when (snapshot.phase) {
            PullPhase.PULLING, PullPhase.ARMED -> {
                releaseProgress.snapTo(1f)
                commitSurge.snapTo(0f)
            }

            PullPhase.CANCELLING -> {
                if (reducedMotion) {
                    releaseProgress.snapTo(0f)
                } else {
                    releaseProgress.animateTo(0f, animationSpec = defaultSpatial)
                }
                state.finishAnimation()
            }

            PullPhase.COMMITTING -> {
                if (reducedMotion) {
                    releaseProgress.snapTo(0f)
                } else {
                    commitSurge.animateTo(1f, animationSpec = fastSpatial)
                    releaseProgress.animateTo(0f, animationSpec = fastEffects)
                }
                state.finishAnimation()
            }

            PullPhase.IDLE -> {
                releaseProgress.snapTo(1f)
                commitSurge.snapTo(0f)
            }
        }
    }

    if (edge == null || target == null || snapshot.phase == PullPhase.IDLE) return

    val animatedPresence = releaseProgress.value
    val alpha = (snapshot.phaseInAlpha * animatedPresence).coerceIn(0f, 1f)
    if (alpha <= 0.005f) return

    val isArmed = snapshot.isArmed || snapshot.phase == PullPhase.COMMITTING
    val isMuted = snapshot.isMutedBoundary

    val containerColor by animateColorAsState(
        targetValue = when {
            isMuted -> MaterialTheme.colorScheme.surfaceContainer
            isArmed -> MaterialTheme.colorScheme.primaryContainer
            else -> MaterialTheme.colorScheme.surfaceContainerHigh
        },
        animationSpec = colorSpec,
        label = "chapterPullContainer",
    )
    val contentColor by animateColorAsState(
        targetValue = when {
            isMuted -> MaterialTheme.colorScheme.onSurfaceVariant
            isArmed -> MaterialTheme.colorScheme.onPrimaryContainer
            else -> MaterialTheme.colorScheme.onSurface
        },
        animationSpec = colorSpec,
        label = "chapterPullContent",
    )

    val armedPopScale by animateFloatAsState(
        targetValue = if (isArmed && !reducedMotion) 1.07f else 1f,
        animationSpec = fastSpatial,
        label = "chapterPullPop",
    )

    // Asymmetric teardrop corner morph: trailing screen-edge corners soften into a full pill at ARMED.
    val trailingCornerDp = if (isArmed || reducedMotion) 28.dp else (14f + 14f * snapshot.progress.coerceIn(0f, 1f)).dp
    val pillShape = when (edge) {
        PullEdge.START -> RoundedCornerShape(
            topStart = trailingCornerDp,
            bottomStart = trailingCornerDp,
            topEnd = 28.dp,
            bottomEnd = 28.dp,
        )

        PullEdge.END -> RoundedCornerShape(
            topStart = 28.dp,
            bottomStart = 28.dp,
            topEnd = trailingCornerDp,
            bottomEnd = trailingCornerDp,
        )

        PullEdge.TOP -> RoundedCornerShape(
            topStart = trailingCornerDp,
            topEnd = trailingCornerDp,
            bottomStart = 28.dp,
            bottomEnd = 28.dp,
        )

        PullEdge.BOTTOM -> RoundedCornerShape(
            topStart = 28.dp,
            topEnd = 28.dp,
            bottomStart = trailingCornerDp,
            bottomEnd = trailingCornerDp,
        )
    }

    val iconVector = when {
        isMuted && snapshot.direction == ChapterPullDirection.PREV -> Icons.Rounded.FirstPage
        isMuted -> Icons.Rounded.Check
        edge == PullEdge.START -> Icons.AutoMirrored.Rounded.ArrowBack
        edge == PullEdge.END -> Icons.AutoMirrored.Rounded.ArrowForward
        edge == PullEdge.TOP -> Icons.Rounded.ArrowUpward
        else -> Icons.Rounded.ArrowDownward
    }

    val stretch = if (reducedMotion) 1f else snapshot.stretchFactor
    val crossSquash = if (reducedMotion) 1f else (1f / sqrt(stretch)).coerceIn(0.84f, 1f)
    val scaleX = (if (edge.isHorizontal) stretch else crossSquash) * armedPopScale
    val scaleY = (if (edge.isHorizontal) crossSquash else stretch) * armedPopScale

    val surgeExtraPx = if (reducedMotion) 0f else commitSurge.value * 36f
    val travelPx = if (reducedMotion) {
        28f * animatedPresence
    } else {
        (snapshot.easedOffsetPx * animatedPresence) + surgeExtraPx
    }

    val alignment = when (edge) {
        PullEdge.START -> Alignment.CenterStart
        PullEdge.END -> Alignment.CenterEnd
        PullEdge.TOP -> Alignment.TopCenter
        PullEdge.BOTTOM -> Alignment.BottomCenter
    }

    val edgeInsetsPadding = when (edge) {
        PullEdge.TOP -> Modifier
            .displayCutoutPadding()
            .statusBarsPadding()
            .padding(top = if (hudVisible) 72.dp else 16.dp)

        PullEdge.BOTTOM -> Modifier
            .displayCutoutPadding()
            .navigationBarsPadding()
            .padding(bottom = if (hudVisible) 88.dp else 20.dp)

        // Horizontal edges respect landscape display cutouts (notch / punch-hole) before the
        // 8dp edge offset so the pill is never clipped in immersive mode.
        PullEdge.START -> Modifier
            .displayCutoutPadding()
            .padding(start = 8.dp)

        PullEdge.END -> Modifier
            .displayCutoutPadding()
            .padding(end = 8.dp)
    }

    val transformOrigin = when (edge) {
        PullEdge.START -> TransformOrigin(0f, 0.5f)
        PullEdge.END -> TransformOrigin(1f, 0.5f)
        PullEdge.TOP -> TransformOrigin(0.5f, 0f)
        PullEdge.BOTTOM -> TransformOrigin(0.5f, 1f)
    }

    val announcement = when {
        isMuted -> target.label
        isArmed -> "Release to open ${target.label}"
        else -> target.label
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .then(edgeInsetsPadding),
    ) {
        Surface(
            shape = pillShape,
            color = containerColor,
            contentColor = contentColor,
            tonalElevation = if (isArmed) 6.dp else 4.dp,
            shadowElevation = if (isArmed) 4.dp else 2.dp,
            modifier = Modifier
                .align(alignment)
                .semantics {
                    liveRegion = LiveRegionMode.Polite
                    contentDescription = announcement
                }
                .graphicsLayer {
                    this.alpha = alpha
                    this.transformOrigin = transformOrigin
                    this.scaleX = scaleX
                    this.scaleY = scaleY
                    translationX = when (edge) {
                        PullEdge.START -> travelPx - 12f
                        PullEdge.END -> -(travelPx - 12f)
                        else -> 0f
                    }
                    translationY = when (edge) {
                        PullEdge.TOP -> travelPx - 12f
                        PullEdge.BOTTOM -> -(travelPx - 12f)
                        else -> 0f
                    }
                },
        ) {
            val showLabel = snapshot.labelProgress > 0.05f && target.label.isNotBlank()
            val arrowNudgePx = if (reducedMotion) 0f else (snapshot.progress.coerceIn(0f, 1f) * 4f)
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(if (showLabel) 6.dp else 0.dp),
                modifier = Modifier.padding(
                    horizontal = if (showLabel) 14.dp else 12.dp,
                    vertical = 12.dp,
                ),
            ) {
                if (edge == PullEdge.END && showLabel) {
                    Text(
                        text = target.label,
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = if (isArmed) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.graphicsLayer {
                            this.alpha = snapshot.labelProgress
                        },
                    )
                }

                Icon(
                    imageVector = iconVector,
                    contentDescription = null,
                    modifier = Modifier
                        .size(22.dp)
                        .graphicsLayer {
                            when (edge) {
                                PullEdge.START -> translationX = -arrowNudgePx
                                PullEdge.END -> translationX = arrowNudgePx
                                PullEdge.TOP -> translationY = -arrowNudgePx
                                PullEdge.BOTTOM -> translationY = arrowNudgePx
                            }
                        },
                )

                if (edge != PullEdge.END && showLabel) {
                    Text(
                        text = target.label,
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = if (isArmed) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.graphicsLayer {
                            this.alpha = snapshot.labelProgress
                        },
                    )
                }
            }
        }
    }
}

private fun isReducedMotionEnabled(context: Context): Boolean = runCatching {
    Settings.Global.getFloat(
        context.contentResolver,
        Settings.Global.ANIMATOR_DURATION_SCALE,
        1f,
    ) == 0f
}.getOrDefault(false)
