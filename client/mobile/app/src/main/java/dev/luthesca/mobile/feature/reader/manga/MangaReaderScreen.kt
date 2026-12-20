package dev.luthesca.mobile.feature.reader.manga

import android.app.Activity
import android.content.Context
import android.view.WindowManager
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.Crop
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.layout.FlowRow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import javax.inject.Named
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.NeighborWorkDto
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.feature.reader.manga.loader.LuthescaPageLoader
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.MangaReadingMode
import dev.luthesca.mobile.feature.reader.manga.model.MangaScaleType
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import dev.luthesca.mobile.feature.reader.manga.model.buildViewerItems
import dev.luthesca.mobile.feature.reader.manga.navigation.NavigationRegion
import dev.luthesca.mobile.feature.reader.manga.navigation.TapZonePreset
import dev.luthesca.mobile.feature.reader.manga.navigation.TappingInvertMode
import dev.luthesca.mobile.feature.reader.manga.navigation.ViewerNavigation
import dev.luthesca.mobile.feature.reader.manga.viewer.LocalPageColorFilter
import dev.luthesca.mobile.feature.reader.manga.viewer.MangaViewer
import dev.luthesca.mobile.feature.reader.manga.viewer.pager.PagerViewer
import dev.luthesca.mobile.feature.reader.manga.viewer.webtoon.WebtoonViewer
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import java.io.File
import javax.inject.Inject
import kotlin.math.abs

data class MangaReaderUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val workId: String = "",
    val title: String = "",
    val coverSeed: Color? = null,
    val manifest: PageManifestDto? = null,
    val pages: List<MangaPage> = emptyList(),
    val prevWork: NeighborWorkDto? = null,
    val nextWork: NeighborWorkDto? = null,
    val currentPageIndex: Int = 0,
    val hudVisible: Boolean = false,
    val showTapZoneGuide: Boolean = false,
    val showSettings: Boolean = false,
)

@HiltViewModel
class MangaReaderViewModel @Inject constructor(
    @ApplicationContext private val appContext: Context,
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    @Named("image") private val okHttpClient: OkHttpClient,
    private val progressSync: ProgressSyncManager,
) : ViewModel() {

    private val _state = MutableStateFlow(MangaReaderUiState())
    val state: StateFlow<MangaReaderUiState> = _state.asStateFlow()
    val prefsFlow = store.mangaPrefsFlow
    val uiPrefsFlow = store.uiPrefsFlow

    private var loader: LuthescaPageLoader? = null

    fun loadWork(workId: String, initialPage: Int) {
        loader?.recycle()
        loader = null
        viewModelScope.launch {
            _state.update { it.copy(isLoading = true, error = null, workId = workId) }
            runCatching {
                val workDef = async { repository.workDetail(workId) }
                val manifestDef = async { repository.pageManifest(workId) }
                val neighborsDef = async { runCatching { repository.neighbors(workId) }.getOrNull() }

                val work = workDef.await()
                val manifest = manifestDef.await()
                val neighbors = neighborsDef.await()
                val pages = manifest.pages.map(MangaPage::fromDim)
                val startPage = initialPage.coerceIn(0, (pages.size - 1).coerceAtLeast(0))

                val pageCacheDir = File(appContext.cacheDir, "manga_pages")
                val pageLoader = LuthescaPageLoader(
                    workId = workId,
                    pages = pages,
                    okHttpClient = okHttpClient,
                    credentialsStore = store,
                    cacheDir = pageCacheDir,
                )
                loader = pageLoader
                pageLoader.onPageSelected(startPage)

                val seed = work.seedColor() ?: work.seriesId?.takeIf { it.isNotBlank() }?.let { sid ->
                    runCatching { repository.seriesDetail(sid).series.seedColor() }.getOrNull()
                }
                _state.update {
                    it.copy(
                        isLoading = false,
                        workId = workId,
                        title = work.title,
                        coverSeed = seed,
                        manifest = manifest,
                        pages = pages,
                        prevWork = neighbors?.effectivePrev,
                        nextWork = neighbors?.effectiveNext,
                        currentPageIndex = startPage,
                    )
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun onPageChanged(pageIndex: Int) {
        val current = _state.value
        val total = current.pages.size
        if (total <= 0) return
        val clamped = pageIndex.coerceIn(0, total - 1)
        _state.update { it.copy(currentPageIndex = clamped) }
        loader?.onPageSelected(clamped)

        val pct = if (total <= 1) 1.0 else (clamped + 1).toDouble() / total.toDouble()
        val completed = clamped >= total - 1
        progressSync.reportProgress(
            workId = current.workId,
            chapterIdx = 1,
            pageIdx = clamped,
            pct = pct,
            completed = completed,
            immediate = completed,
        )
    }

    fun retryPage(pageIndex: Int) {
        val page = _state.value.pages.getOrNull(pageIndex) ?: return
        loader?.retryPage(page)
    }

    fun toggleHud() {
        _state.update { it.copy(hudVisible = !it.hudVisible, showTapZoneGuide = false) }
    }

    fun setSettingsOpen(open: Boolean) {
        _state.update { it.copy(showSettings = open) }
    }

    fun toggleTapZoneGuide() {
        _state.update { it.copy(showTapZoneGuide = !it.showTapZoneGuide) }
    }

    fun addBookmark() {
        val st = _state.value
        viewModelScope.launch {
            runCatching {
                repository.createWorkBookmark(
                    st.workId,
                    CreateBookmarkRequest(
                        chapterIdx = 1,
                        pageIdx = st.currentPageIndex,
                        label = "Page ${st.currentPageIndex + 1}",
                    ),
                )
            }
        }
    }

    fun updatePrefs(transform: (MangaReaderPrefs) -> MangaReaderPrefs) {
        viewModelScope.launch { store.updateMangaPrefs(transform) }
    }

    fun flushProgressOnExit() {
        val st = _state.value
        val total = st.pages.size
        if (st.workId.isBlank() || total <= 0) return
        val pct = if (total <= 1) 1.0 else (st.currentPageIndex + 1).toDouble() / total.toDouble()
        progressSync.flushNow(
            st.workId,
            ProgressUpdateRequest(
                chapterIdx = 1,
                pageIdx = st.currentPageIndex,
                pct = pct,
                completed = st.currentPageIndex >= total - 1,
                updatedAt = System.currentTimeMillis(),
            ),
        )
    }

    override fun onCleared() {
        flushProgressOnExit()
        loader?.recycle()
        loader = null
        super.onCleared()
    }
}

@Composable
fun MangaReaderScreen(
    workId: String,
    initialPage: Int,
    onBack: () -> Unit,
    onOpenNeighborWork: (String) -> Unit,
    viewModel: MangaReaderViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val prefs by viewModel.prefsFlow.collectAsStateWithLifecycle(initialValue = MangaReaderPrefs())
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val config = LocalConfiguration.current
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    val focusRequester = remember { FocusRequester() }

    LaunchedEffect(workId) {
        viewModel.loadWork(workId, initialPage)
    }

    // Apply window brightness & keep-screen-on
    DisposableEffect(prefs.customBrightness, prefs.keepScreenOn) {
        val activity = context as? Activity
        val window = activity?.window
        if (window != null) {
            if (prefs.keepScreenOn) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
            val lp = window.attributes
            lp.screenBrightness = when {
                prefs.customBrightness > 0 -> prefs.customBrightness / 100f
                prefs.customBrightness < 0 -> 0.01f
                else -> WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
            }
            window.attributes = lp
        }
        onDispose {
            if (window != null) {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                val lp = window.attributes
                lp.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                window.attributes = lp
            }
        }
    }

    DisposableEffect(Unit) {
        onDispose { viewModel.flushProgressOnExit() }
    }

    val readingMode = remember(prefs.defaultMode, state.manifest?.readingDirection) {
        MangaReadingMode.fromPrefOrManifest(prefs.defaultMode, state.manifest?.readingDirection)
    }

    val isWideScreen = config.screenWidthDp >= 600
    val useSpreads = !readingMode.isWebtoon && isWideScreen && prefs.doublePageSpreadsOnWide

    val viewerItems: List<ViewerItem> = remember(
        state.pages,
        state.manifest,
        state.prevWork,
        state.nextWork,
        useSpreads,
        prefs.coverAloneInSpread,
        readingMode.isReversed,
    ) {
        val manifest = state.manifest ?: return@remember emptyList()
        buildViewerItems(
            pages = state.pages,
            manifest = manifest,
            workTitle = state.title,
            prevWork = state.prevWork,
            nextWork = state.nextWork,
            useSpreads = useSpreads,
            coverAlone = prefs.coverAloneInSpread,
            isRtl = readingMode.isReversed,
        )
    }

    val viewer: MangaViewer = remember(readingMode) {
        when (readingMode) {
            MangaReadingMode.LTR -> PagerViewer(isHorizontal = true, isReversed = false)
            MangaReadingMode.RTL -> PagerViewer(isHorizontal = true, isReversed = true)
            MangaReadingMode.VERTICAL -> PagerViewer(isHorizontal = false, isReversed = false)
            MangaReadingMode.WEBTOON -> WebtoonViewer(isContinuous = true)
            MangaReadingMode.CONTINUOUS_VERTICAL -> WebtoonViewer(isContinuous = false)
        }
    }

    val pageColorFilter = remember(prefs.grayscale, prefs.invertColors) {
        buildPageColorFilter(prefs.grayscale, prefs.invertColors)
    }

    LaunchedEffect(Unit) {
        runCatching { focusRequester.requestFocus() }
    }

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = uiPrefs.effectiveSeedColor(state.coverSeed),
    ) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black)
            .focusRequester(focusRequester)
            .focusable()
            .onPreviewKeyEvent { event ->
                if (!prefs.volumeKeysEnabled || state.hudVisible) return@onPreviewKeyEvent false
                if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                when (event.key) {
                    Key.VolumeDown -> {
                        if (prefs.volumeKeysInverted) viewer.moveBackward() else viewer.moveForward()
                        true
                    }

                    Key.VolumeUp -> {
                        if (prefs.volumeKeysInverted) viewer.moveForward() else viewer.moveBackward()
                        true
                    }

                    else -> false
                }
            },
    ) {
        when {
            state.isLoading -> ExpressiveLoadingState(label = "Loading pages…")
            state.error != null -> ErrorRetryState(
                message = state.error.orEmpty(),
                onRetry = { viewModel.loadWork(workId, initialPage) },
            )

            else -> {
                CompositionLocalProvider(LocalPageColorFilter provides pageColorFilter) {
                    key(viewer) {
                        viewer.Content(
                            items = viewerItems,
                            initialPageIndex = state.currentPageIndex,
                            prefs = prefs,
                            onPageChanged = viewModel::onPageChanged,
                            onTapNormalized = { nx, ny ->
                                if (state.showTapZoneGuide) {
                                    viewModel.toggleTapZoneGuide()
                                } else {
                                    val action = ViewerNavigation.resolveAction(
                                        nx = nx,
                                        ny = ny,
                                        preset = TapZonePreset.fromName(prefs.tapZonePreset),
                                        invertMode = TappingInvertMode.fromName(prefs.invertTapping),
                                        isRtl = readingMode.isReversed,
                                    )
                                    when (action) {
                                        NavigationRegion.MENU -> viewModel.toggleHud()
                                        NavigationRegion.NEXT -> viewer.moveForward()
                                        NavigationRegion.PREV -> viewer.moveBackward()
                                        else -> viewModel.toggleHud()
                                    }
                                }
                            },
                            onRetryPage = viewModel::retryPage,
                            onOpenNeighborWork = onOpenNeighborWork,
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                }

                // Mihon-style brightness dim & warm-night tint overlay
                ReaderContentOverlay(
                    customBrightness = prefs.customBrightness,
                    warmTintEnabled = prefs.warmTintEnabled,
                    warmTintAlpha = prefs.warmTintAlpha,
                )

                // Tap-zone overlay guide
                if (state.showTapZoneGuide) {
                    TapZoneOverlayGuide(
                        preset = TapZonePreset.fromName(prefs.tapZonePreset),
                        modifier = Modifier.fillMaxSize(),
                    )
                }

                // Page indicator pill when HUD is hidden
                if (prefs.showPageIndicator && !state.hudVisible && state.pages.isNotEmpty()) {
                    Surface(
                        color = Color.Black.copy(alpha = 0.62f),
                        shape = RoundedCornerShape(999.dp),
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .navigationBarsPadding()
                            .padding(bottom = 12.dp),
                    ) {
                        Text(
                            text = "${state.currentPageIndex + 1} / ${state.pages.size}",
                            style = MaterialTheme.typography.labelMedium,
                            color = Color.White,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                        )
                    }
                }

                // Animated Top Bar
                AnimatedVisibility(
                    visible = state.hudVisible,
                    enter = slideInVertically { -it } + fadeIn(),
                    exit = slideOutVertically { -it } + fadeOut(),
                    modifier = Modifier.align(Alignment.TopCenter),
                ) {
                    TopAppBar(
                        title = {
                            Text(
                                text = state.title,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        navigationIcon = {
                            IconButton(onClick = onBack) {
                                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
                            }
                        },
                        actions = {
                            IconButton(onClick = viewModel::addBookmark) {
                                Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark page")
                            }
                        },
                        colors = TopAppBarDefaults.topAppBarColors(
                            containerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.92f),
                        ),
                        modifier = Modifier.statusBarsPadding(),
                    )
                }

                // Animated Bottom Navigator + Controls
                AnimatedVisibility(
                    visible = state.hudVisible,
                    enter = slideInVertically { it } + fadeIn(),
                    exit = slideOutVertically { it } + fadeOut(),
                    modifier = Modifier.align(Alignment.BottomCenter),
                ) {
                    Surface(
                        color = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f),
                        tonalElevation = 6.dp,
                        modifier = Modifier
                            .fillMaxWidth()
                            .navigationBarsPadding(),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (state.pages.size > 1) {
                                val sliderDir = if (readingMode.isReversed) LayoutDirection.Rtl else LayoutDirection.Ltr
                                CompositionLocalProvider(LocalLayoutDirection provides sliderDir) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Text(
                                            text = "${state.currentPageIndex + 1}",
                                            style = MaterialTheme.typography.labelLarge,
                                        )
                                        Slider(
                                            value = state.currentPageIndex.toFloat(),
                                            onValueChange = { raw ->
                                                val target = raw.toInt().coerceIn(0, state.pages.lastIndex)
                                                if (target != state.currentPageIndex) {
                                                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                                    viewer.jumpToPage(target)
                                                    viewModel.onPageChanged(target)
                                                }
                                            },
                                            valueRange = 0f..state.pages.lastIndex.toFloat(),
                                            modifier = Modifier.weight(1f),
                                        )
                                        Text(
                                            text = "${state.pages.size}",
                                            style = MaterialTheme.typography.labelLarge,
                                        )
                                    }
                                }
                            }

                            Row(
                                horizontalArrangement = Arrangement.SpaceEvenly,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                val isVerticalMode = readingMode.isWebtoon ||
                                    prefs.defaultMode == "VERTICAL" ||
                                    prefs.defaultMode == "CONTINUOUS_VERTICAL"
                                IconButton(
                                    onClick = {
                                        viewModel.updatePrefs {
                                            it.copy(defaultMode = if (isVerticalMode) "LTR" else "WEBTOON")
                                        }
                                    },
                                ) {
                                    Icon(
                                        imageVector = if (isVerticalMode) Icons.Rounded.SwapVert else Icons.Rounded.SwapHoriz,
                                        contentDescription = if (isVerticalMode) "Vertical reading (tap for Horizontal)" else "Horizontal reading (tap for Vertical)",
                                        tint = MaterialTheme.colorScheme.primary,
                                    )
                                }
                                IconButton(
                                    onClick = { viewModel.updatePrefs { it.copy(cropBorders = !it.cropBorders) } },
                                ) {
                                    Icon(
                                        Icons.Rounded.Crop,
                                        contentDescription = "Toggle border crop",
                                        tint = if (prefs.cropBorders) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.onSurfaceVariant
                                        },
                                    )
                                }
                                IconButton(onClick = viewModel::toggleTapZoneGuide) {
                                    Icon(Icons.Rounded.TouchApp, contentDescription = "Show tap zones")
                                }
                                IconButton(onClick = { viewModel.setSettingsOpen(true) }) {
                                    Icon(Icons.Rounded.Settings, contentDescription = "Reader settings")
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (state.showSettings) {
        MangaSettingsSheet(
            prefs = prefs,
            onDismiss = { viewModel.setSettingsOpen(false) },
            onUpdate = viewModel::updatePrefs,
        )
    }
    }
}

@Composable
private fun ReaderContentOverlay(
    customBrightness: Int,
    warmTintEnabled: Boolean,
    warmTintAlpha: Float,
) {
    if (customBrightness < 0) {
        val dimAlpha = (abs(customBrightness) / 100f).coerceIn(0f, 0.75f)
        Canvas(modifier = Modifier.fillMaxSize()) {
            drawRect(color = Color.Black.copy(alpha = dimAlpha))
        }
    }
    if (warmTintEnabled && warmTintAlpha > 0f) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            drawRect(
                color = Color(0xFFFFB74D).copy(alpha = warmTintAlpha.coerceIn(0.05f, 0.5f)),
                blendMode = BlendMode.Multiply,
            )
        }
    }
}

@Composable
private fun TapZoneOverlayGuide(
    preset: TapZonePreset,
    modifier: Modifier = Modifier,
) {
    val regions = remember(preset) { ViewerNavigation.regionsFor(preset) }
    Canvas(modifier = modifier) {
        regions.forEach { box ->
            val color = when (box.region) {
                NavigationRegion.PREV, NavigationRegion.LEFT -> Color(0x552979FF)
                NavigationRegion.NEXT, NavigationRegion.RIGHT -> Color(0x5500E676)
                NavigationRegion.MENU -> Color(0x44FFFFFF)
            }
            drawRect(
                color = color,
                topLeft = Offset(box.rect.left * size.width, box.rect.top * size.height),
                size = Size(box.rect.width() * size.width, box.rect.height() * size.height),
            )
        }
    }
}

@Composable
private fun MangaSettingsSheet(
    prefs: MangaReaderPrefs,
    onDismiss: () -> Unit,
    onUpdate: ((MangaReaderPrefs) -> MangaReaderPrefs) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Manga Reader Settings", style = MaterialTheme.typography.titleLarge)

            val isVerticalPref = prefs.defaultMode == "WEBTOON" ||
                prefs.defaultMode == "VERTICAL" ||
                prefs.defaultMode == "CONTINUOUS_VERTICAL"
            Text("Reading Orientation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = !isVerticalPref,
                    onClick = {
                        onUpdate {
                            it.copy(defaultMode = if (it.defaultMode == "RTL") "RTL" else "LTR")
                        }
                    },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Horizontal") }
                SegmentedButton(
                    selected = isVerticalPref,
                    onClick = { onUpdate { it.copy(defaultMode = "WEBTOON") } },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Vertical") }
            }

            Text("Reading Mode", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                MANGA_MODE_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.defaultMode == id,
                        onClick = { onUpdate { it.copy(defaultMode = id) } },
                        label = { Text(label) },
                    )
                }
            }

            Text("Scale Type", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                MangaScaleType.entries.forEach { st ->
                    FilterChip(
                        selected = prefs.scaleType == st.name,
                        onClick = { onUpdate { it.copy(scaleType = st.name) } },
                        label = { Text(st.label) },
                    )
                }
            }

            Text("Tap Zones", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                TapZonePreset.entries.forEach { preset ->
                    FilterChip(
                        selected = prefs.tapZonePreset == preset.name,
                        onClick = { onUpdate { it.copy(tapZonePreset = preset.name) } },
                        label = { Text(preset.label) },
                    )
                }
            }

            ListItem(
                headlineContent = { Text("Crop borders (SSIV)") },
                trailingContent = {
                    Switch(checked = prefs.cropBorders, onCheckedChange = { v -> onUpdate { it.copy(cropBorders = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Double-page spreads on wide screens") },
                trailingContent = {
                    Switch(
                        checked = prefs.doublePageSpreadsOnWide,
                        onCheckedChange = { v -> onUpdate { it.copy(doublePageSpreadsOnWide = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Keep cover page alone in spread") },
                trailingContent = {
                    Switch(
                        checked = prefs.coverAloneInSpread,
                        onCheckedChange = { v -> onUpdate { it.copy(coverAloneInSpread = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Volume key paging") },
                trailingContent = {
                    Switch(
                        checked = prefs.volumeKeysEnabled,
                        onCheckedChange = { v -> onUpdate { it.copy(volumeKeysEnabled = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Keep screen on") },
                trailingContent = {
                    Switch(
                        checked = prefs.keepScreenOn,
                        onCheckedChange = { v -> onUpdate { it.copy(keepScreenOn = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Show page indicator") },
                trailingContent = {
                    Switch(
                        checked = prefs.showPageIndicator,
                        onCheckedChange = { v -> onUpdate { it.copy(showPageIndicator = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Warm night tint") },
                trailingContent = {
                    Switch(
                        checked = prefs.warmTintEnabled,
                        onCheckedChange = { v -> onUpdate { it.copy(warmTintEnabled = v) } },
                    )
                },
            )
            ListItem(
                headlineContent = { Text("Grayscale pages") },
                trailingContent = {
                    Switch(checked = prefs.grayscale, onCheckedChange = { v -> onUpdate { it.copy(grayscale = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Invert page colors") },
                trailingContent = {
                    Switch(checked = prefs.invertColors, onCheckedChange = { v -> onUpdate { it.copy(invertColors = v) } })
                },
            )

            var brightnessDraft by remember(prefs.customBrightness) { mutableStateOf(prefs.customBrightness.toFloat()) }
            Text("Custom Brightness (${brightnessDraft.toInt()}%)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = brightnessDraft,
                onValueChange = { brightnessDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(customBrightness = brightnessDraft.toInt()) } },
                valueRange = -75f..100f,
            )

            var padDraft by remember(prefs.webtoonSidePaddingPercent) { mutableStateOf(prefs.webtoonSidePaddingPercent.toFloat()) }
            Text("Webtoon Side Padding (${padDraft.toInt()}%)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = padDraft,
                onValueChange = { padDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(webtoonSidePaddingPercent = padDraft.toInt()) } },
                valueRange = 0f..25f,
            )
        }
    }
}

private val MANGA_MODE_OPTIONS = listOf(
    "AUTO" to "Auto",
    "LTR" to "LTR",
    "RTL" to "RTL",
    "WEBTOON" to "Webtoon",
    "VERTICAL" to "Vertical",
    "CONTINUOUS_VERTICAL" to "Continuous (Gaps)",
)

private fun buildPageColorFilter(grayscale: Boolean, invert: Boolean): ColorFilter? {
    if (!grayscale && !invert) return null
    val combined = ColorMatrix()
    if (grayscale) {
        combined.setToSaturation(0f)
    }
    if (invert) {
        val inv = ColorMatrix(
            floatArrayOf(
                -1f, 0f, 0f, 0f, 255f,
                0f, -1f, 0f, 0f, 255f,
                0f, 0f, -1f, 0f, 255f,
                0f, 0f, 0f, 1f, 0f,
            ),
        )
        combined.timesAssign(inv)
    }
    return ColorFilter.colorMatrix(combined)
}
