package dev.luthesca.mobile.feature.reader.novel

import android.app.Activity
import android.view.WindowManager
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.automirrored.rounded.NavigateBefore
import androidx.compose.material.icons.automirrored.rounded.NavigateNext
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.TextFields
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.Button
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.layout.FlowRow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import coil3.compose.AsyncImage
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPage
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPageItem
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPaginator
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.theme.ReadingMonoFontFamily
import dev.luthesca.mobile.ui.theme.ReadingSansFontFamily
import dev.luthesca.mobile.ui.theme.ReadingSerifFontFamily
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import javax.inject.Inject
import kotlin.math.abs

data class NovelReaderUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val source: String = "local",
    val workId: String = "",
    val workTitle: String = "",
    val coverSeed: Color? = null,
    val chapters: List<ChapterSummaryDto> = emptyList(),
    val chapterIdx: Int = 1,
    val chapterTitle: String = "",
    val blocks: List<NovelBlock> = emptyList(),
    val currentBlockIdx: Int = 0,
    val currentCharOffset: Int = 0,
    val chapterPct: Double = 0.0,
    val bookmarks: List<BookmarkDto> = emptyList(),
    val showOriginal: Boolean = false,
    val hudVisible: Boolean = false,
    val showSettings: Boolean = false,
)

@HiltViewModel
class NovelReaderViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val progressSync: ProgressSyncManager,
    private val translationMonitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(NovelReaderUiState())
    val state: StateFlow<NovelReaderUiState> = _state.asStateFlow()
    val prefsFlow = store.novelPrefsFlow
    val uiPrefsFlow = store.uiPrefsFlow

    private var ao3ProgressJob: Job? = null

    init {
        viewModelScope.launch {
            translationMonitor.completedWorkIds.collect { finishedId ->
                val st = _state.value
                if (st.workId.isNotBlank() && finishedId == st.workId && !st.showOriginal) {
                    loadChapterInternal(
                        st.source,
                        st.workId,
                        st.chapterIdx,
                        st.currentBlockIdx,
                        st.currentCharOffset,
                        forceRefresh = true,
                        preferOriginal = false,
                    )
                }
            }
        }
    }

    fun openWork(
        workId: String,
        initialChapter: Int,
        source: String = "local",
        preferOriginal: Boolean = false,
    ) {
        viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = true,
                    error = null,
                    workId = workId,
                    source = source,
                    showOriginal = preferOriginal,
                )
            }
            runCatching {
                if (source == "ao3") {
                    val detail = repository.ao3WorkDetail(workId)
                    val work = detail.work
                    val totalChapters = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                    val chapterList = if (work.chapters.isNotEmpty()) {
                        work.chapters.map { ChapterSummaryDto(idx = it.index, title = it.displayTitle) }
                    } else {
                        (1..totalChapters).map { ChapterSummaryDto(idx = it, title = "Chapter $it") }
                    }
                    val startChapter = initialChapter.coerceIn(1, totalChapters)
                    val initialBlock = if (detail.progress?.chapterIdx == startChapter) detail.progress.blockIdx else 0
                    val initialOffset = if (detail.progress?.chapterIdx == startChapter) detail.progress.charOffset else 0

                    _state.update {
                        it.copy(
                            source = "ao3",
                            workId = workId,
                            workTitle = work.title,
                            chapters = chapterList,
                            bookmarks = emptyList(),
                        )
                    }
                    loadChapterInternal("ao3", workId, startChapter, initialBlock, initialOffset)
                } else {
                    val workDef = async { repository.workDetail(workId) }
                    val bmDef = async { runCatching { repository.workBookmarks(workId) }.getOrDefault(emptyList()) }
                    val work = workDef.await()
                    val bookmarks = bmDef.await()
                    val totalChapters = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                    val chapterList = if (work.chapters.isNotEmpty()) {
                        work.chapters
                    } else {
                        (1..totalChapters).map { ChapterSummaryDto(idx = it, title = "Chapter $it") }
                    }
                    val startChapter = initialChapter.coerceIn(1, totalChapters)
                    val initialBlock = if (work.progress?.chapterIdx == startChapter) work.progress.blockIdx else 0
                    val initialOffset = if (work.progress?.chapterIdx == startChapter) work.progress.charOffset else 0

                    val seed = work.seedColor() ?: work.seriesId?.takeIf { it.isNotBlank() }?.let { sid ->
                        runCatching { repository.seriesDetail(sid).series.seedColor() }.getOrNull()
                    }
                    _state.update {
                        it.copy(
                            source = "local",
                            workId = workId,
                            workTitle = work.title,
                            coverSeed = seed,
                            chapters = chapterList,
                            bookmarks = bookmarks,
                        )
                    }
                    loadChapterInternal("local", workId, startChapter, initialBlock, initialOffset)
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun goToChapter(chapterIdx: Int, blockIdx: Int = 0, charOffset: Int = 0) {
        val st = _state.value
        val maxCh = st.chapters.size.coerceAtLeast(1)
        val clamped = chapterIdx.coerceIn(1, maxCh)
        viewModelScope.launch {
            loadChapterInternal(st.source, st.workId, clamped, blockIdx, charOffset)
        }
    }

    fun setShowOriginal(preferOriginal: Boolean) {
        val st = _state.value
        if (st.showOriginal == preferOriginal) return
        _state.update { it.copy(showOriginal = preferOriginal) }
        viewModelScope.launch {
            loadChapterInternal(
                st.source,
                st.workId,
                st.chapterIdx,
                st.currentBlockIdx,
                st.currentCharOffset,
                forceRefresh = true,
                preferOriginal = preferOriginal,
            )
        }
    }

    fun translateCurrentChapter() {
        val st = _state.value
        if (st.workId.isBlank()) return
        viewModelScope.launch {
            runCatching {
                if (st.source == "ao3") {
                    repository.translateAo3Chapter(st.workId, st.chapterIdx)
                } else {
                    repository.translateLocalChapter(st.workId, st.chapterIdx)
                }
            }.onSuccess {
                _state.update { it.copy(showOriginal = false) }
                translationMonitor.trackStarted(st.workTitle)
                loadChapterInternal(
                    st.source,
                    st.workId,
                    st.chapterIdx,
                    st.currentBlockIdx,
                    st.currentCharOffset,
                    forceRefresh = true,
                    preferOriginal = false,
                )
            }
        }
    }

    private suspend fun loadChapterInternal(
        source: String,
        workId: String,
        chapterIdx: Int,
        anchorBlock: Int,
        anchorOffset: Int,
        forceRefresh: Boolean = false,
        preferOriginal: Boolean = _state.value.showOriginal,
    ) {
        _state.update { it.copy(isLoading = true, error = null) }
        runCatching {
            val parsed = if (source == "ao3") {
                repository.parsedAo3Chapter(workId, chapterIdx, forceRefresh = forceRefresh, preferOriginal = preferOriginal)
            } else {
                repository.parsedChapter(workId, chapterIdx, forceRefresh = forceRefresh, preferOriginal = preferOriginal)
            }
            _state.update {
                it.copy(
                    isLoading = false,
                    chapterIdx = chapterIdx,
                    chapterTitle = parsed.title.ifBlank { "Chapter $chapterIdx" },
                    blocks = parsed.blocks,
                    currentBlockIdx = anchorBlock,
                    currentCharOffset = anchorOffset,
                    chapterPct = 0.0,
                )
            }
            prefetchAdjacent(source, workId, chapterIdx)
        }.onFailure { err ->
            _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
        }
    }

    private fun prefetchAdjacent(source: String, workId: String, current: Int) {
        val maxCh = _state.value.chapters.size.coerceAtLeast(1)
        listOf(current + 1, current - 1)
            .filter { it in 1..maxCh }
            .forEach { target ->
                viewModelScope.launch(Dispatchers.IO) {
                    runCatching {
                        if (source == "ao3") {
                            repository.parsedAo3Chapter(workId, target)
                        } else {
                            repository.parsedChapter(workId, target)
                        }
                    }
                }
            }
    }

    fun onAnchorChanged(blockIdx: Int, charOffset: Int, chapterFraction: Double) {
        val st = _state.value
        val clampedPct = chapterFraction.coerceIn(0.0, 1.0)
        _state.update {
            it.copy(
                currentBlockIdx = blockIdx,
                currentCharOffset = charOffset,
                chapterPct = clampedPct,
            )
        }
        if (st.source == "ao3") {
            ao3ProgressJob?.cancel()
            ao3ProgressJob = viewModelScope.launch(Dispatchers.IO) {
                delay(1500)
                runCatching {
                    repository.ao3UpsertProgress(
                        st.workId,
                        Ao3ProgressUpdateRequest(
                            chapterIdx = st.chapterIdx,
                            blockIdx = blockIdx,
                            charOffset = charOffset,
                            pct = clampedPct,
                        ),
                    )
                }
            }
            return
        }
        val isLastChapter = st.chapterIdx >= st.chapters.size.coerceAtLeast(1)
        val completed = isLastChapter && clampedPct >= 0.98
        progressSync.reportProgress(
            workId = st.workId,
            chapterIdx = st.chapterIdx,
            pageIdx = 0,
            blockIdx = blockIdx,
            charOffset = charOffset,
            pct = clampedPct,
            completed = completed,
            immediate = completed,
        )
    }

    fun addBookmark() {
        val st = _state.value
        if (st.source == "ao3") return
        viewModelScope.launch {
            runCatching {
                repository.createWorkBookmark(
                    st.workId,
                    CreateBookmarkRequest(
                        chapterIdx = st.chapterIdx,
                        blockIdx = st.currentBlockIdx,
                        charOffset = st.currentCharOffset,
                        label = "${st.chapterTitle} (${(st.chapterPct * 100).toInt()}%)",
                    ),
                )
                val updated = repository.workBookmarks(st.workId)
                _state.update { it.copy(bookmarks = updated) }
            }
        }
    }

    fun deleteBookmark(bookmarkId: String) {
        val workId = _state.value.workId
        viewModelScope.launch {
            runCatching {
                repository.deleteWorkBookmark(workId, bookmarkId)
                val updated = repository.workBookmarks(workId)
                _state.update { it.copy(bookmarks = updated) }
            }
        }
    }

    fun toggleHud() = _state.update { it.copy(hudVisible = !it.hudVisible) }
    fun setSettingsOpen(open: Boolean) = _state.update { it.copy(showSettings = open) }
    fun updatePrefs(transform: (NovelReaderPrefs) -> NovelReaderPrefs) {
        viewModelScope.launch { store.updateNovelPrefs(transform) }
    }

    fun flushProgressOnExit() {
        val st = _state.value
        if (st.workId.isBlank()) return
        if (st.source == "ao3") {
            progressSync.flushAo3ProgressNow(
                workId = st.workId,
                chapterIdx = st.chapterIdx,
                blockIdx = st.currentBlockIdx,
                charOffset = st.currentCharOffset,
                pct = st.chapterPct,
            )
            return
        }
        progressSync.flushNow(
            st.workId,
            ProgressUpdateRequest(
                chapterIdx = st.chapterIdx,
                blockIdx = st.currentBlockIdx,
                charOffset = st.currentCharOffset,
                pct = st.chapterPct,
                completed = st.chapterIdx >= st.chapters.size.coerceAtLeast(1) && st.chapterPct >= 0.98,
                updatedAt = System.currentTimeMillis(),
            ),
        )
    }

    override fun onCleared() {
        flushProgressOnExit()
        super.onCleared()
    }
}

private data class NovelPalette(
    val background: Color,
    val text: Color,
    val secondaryText: Color,
)

@Composable
fun NovelReaderScreen(
    workId: String,
    initialChapter: Int,
    onBack: () -> Unit,
    source: String = "local",
    initialOriginal: Boolean = false,
    viewModel: NovelReaderViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val prefs by viewModel.prefsFlow.collectAsStateWithLifecycle(initialValue = NovelReaderPrefs())
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val focusRequester = remember { FocusRequester() }

    LaunchedEffect(workId, source, initialOriginal) {
        viewModel.openWork(workId, initialChapter, source, initialOriginal)
    }

    // Mihon-style immersive reader mode synced with HUD visibility
    DisposableEffect(state.hudVisible, prefs.customBrightness, prefs.keepScreenOn) {
        val activity = context as? Activity
        val window = activity?.window
        val controller = window?.let { WindowCompat.getInsetsController(it, it.decorView) }
        if (window != null && controller != null) {
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (state.hudVisible) {
                controller.show(WindowInsetsCompat.Type.systemBars())
            } else {
                controller.hide(WindowInsetsCompat.Type.systemBars())
            }
            if (prefs.keepScreenOn) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            val lp = window.attributes
            lp.screenBrightness = when {
                prefs.customBrightness > 0 -> prefs.customBrightness / 100f
                prefs.customBrightness < 0 -> 0.01f
                else -> WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
            }
            window.attributes = lp
        }
        onDispose {
            controller?.show(WindowInsetsCompat.Type.systemBars())
            if (window != null) {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                val lp = window.attributes
                lp.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                window.attributes = lp
            }
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            viewModel.flushProgressOnExit()
        }
    }

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = uiPrefs.effectiveSeedColor(state.coverSeed),
    ) {
        // Aligned with client/web/css/tokens.css reading presets + Material You / Per-Series option.
        val palette = when (prefs.theme) {
            "WARM_PAPER" -> NovelPalette(Color(0xFFFAF6EE), Color(0xFF231F1A), Color(0xFF6B6257))
            "SEPIA" -> NovelPalette(Color(0xFFF3E7D3), Color(0xFF332619), Color(0xFF6F5943))
            "SOFT_SAGE" -> NovelPalette(Color(0xFFEAF0E6), Color(0xFF1F2B21), Color(0xFF546657))
            "DEEP_SLATE", "DARK" -> NovelPalette(Color(0xFF171A21), Color(0xFFE4E7EE), Color(0xFF9EA6B8))
            "OLED" -> NovelPalette(Color(0xFF000000), Color(0xFFDCDCDC), Color(0xFF8C8C8C))
            else -> NovelPalette(
                MaterialTheme.colorScheme.background,
                MaterialTheme.colorScheme.onBackground,
                MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

    val fontFamily = when (prefs.fontFamily) {
        "SERIF" -> ReadingSerifFontFamily
        "SANS" -> ReadingSansFontFamily
        "MONO" -> ReadingMonoFontFamily
        else -> FontFamily.Default
    }

    val bodyStyle = remember(fontFamily, prefs.fontSizeSp, prefs.lineHeightMultiplier, palette.text, prefs.justifyText) {
        TextStyle(
            fontFamily = fontFamily,
            fontSize = prefs.fontSizeSp.sp,
            lineHeight = (prefs.fontSizeSp * prefs.lineHeightMultiplier).sp,
            color = palette.text,
            textAlign = if (prefs.justifyText) TextAlign.Justify else TextAlign.Start,
        )
    }
    val headingStyle = remember(bodyStyle, prefs.fontSizeSp) {
        bodyStyle.copy(
            fontSize = (prefs.fontSizeSp * 1.35f).sp,
            lineHeight = (prefs.fontSizeSp * 1.35f * 1.25f).sp,
            fontWeight = FontWeight.Bold,
            textAlign = TextAlign.Start,
        )
    }

    var drawerTab by remember { mutableIntStateOf(0) }
    val spatialSpec = MaterialTheme.motionScheme.defaultSpatialSpec<androidx.compose.ui.unit.IntOffset>()
    val effectsSpec = MaterialTheme.motionScheme.defaultEffectsSpec<Float>()

    ModalNavigationDrawer(
        drawerState = drawerState,
        // Prevent drawer edge-drag from hijacking HorizontalPager page turns
        gesturesEnabled = drawerState.isOpen,
        drawerContent = {
            ModalDrawerSheet {
                if (state.source == "local") {
                    PrimaryTabRow(selectedTabIndex = drawerTab) {
                        Tab(selected = drawerTab == 0, onClick = { drawerTab = 0 }, text = { Text("Chapters") })
                        Tab(selected = drawerTab == 1, onClick = { drawerTab = 1 }, text = { Text("Bookmarks") })
                    }
                } else {
                    Text(
                        text = "Chapters (${state.chapters.size})",
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier.padding(16.dp),
                    )
                    HorizontalDivider()
                }
                if (drawerTab == 0 || state.source == "ao3") {
                    LazyColumn {
                        items(state.chapters, key = { it.idx }) { ch ->
                            val selected = ch.idx == state.chapterIdx
                            ListItem(
                                headlineContent = {
                                    Text(
                                        ch.displayTitle,
                                        fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                                        color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                                    )
                                },
                                modifier = Modifier.clickable {
                                    viewModel.goToChapter(ch.idx)
                                    scope.launch { drawerState.close() }
                                },
                            )
                            HorizontalDivider()
                        }
                    }
                } else {
                    if (state.bookmarks.isEmpty()) {
                        Box(Modifier.padding(24.dp)) {
                            Text("No in-reader bookmarks yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    } else {
                        LazyColumn {
                            items(state.bookmarks, key = { it.id }) { bm ->
                                ListItem(
                                    headlineContent = { Text(bm.label ?: "Chapter ${bm.chapterIdx}") },
                                    supportingContent = { Text("Chapter ${bm.chapterIdx} • Block ${bm.blockIdx}") },
                                    trailingContent = {
                                        IconButton(onClick = { viewModel.deleteBookmark(bm.id) }) {
                                            Icon(Icons.Rounded.Delete, contentDescription = "Delete bookmark")
                                        }
                                    },
                                    modifier = Modifier.clickable {
                                        viewModel.goToChapter(bm.chapterIdx, bm.blockIdx, bm.charOffset)
                                        scope.launch { drawerState.close() }
                                    },
                                )
                                HorizontalDivider()
                            }
                        }
                    }
                }
            }
        },
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(palette.background)
                .focusRequester(focusRequester)
                .focusable(),
        ) {
            when {
                state.isLoading -> ExpressiveLoadingState(label = "Loading chapter…")
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.goToChapter(state.chapterIdx) },
                )

                prefs.layoutMode == "SCROLL" -> {
                    NovelScrollBody(
                        state = state,
                        prefs = prefs,
                        palette = palette,
                        bodyStyle = bodyStyle,
                        headingStyle = headingStyle,
                        onToggleHud = viewModel::toggleHud,
                        onAnchorChanged = viewModel::onAnchorChanged,
                        onPrevChapter = { viewModel.goToChapter(state.chapterIdx - 1) },
                        onNextChapter = { viewModel.goToChapter(state.chapterIdx + 1) },
                    )
                }

                else -> {
                    NovelPaginatedBody(
                        state = state,
                        prefs = prefs,
                        palette = palette,
                        bodyStyle = bodyStyle,
                        headingStyle = headingStyle,
                        onToggleHud = viewModel::toggleHud,
                        onAnchorChanged = viewModel::onAnchorChanged,
                        onPrevChapter = { viewModel.goToChapter(state.chapterIdx - 1) },
                        onNextChapter = { viewModel.goToChapter(state.chapterIdx + 1) },
                    )
                }
            }

            if (prefs.customBrightness < 0) {
                Canvas(modifier = Modifier.fillMaxSize()) {
                    drawRect(Color.Black.copy(alpha = (abs(prefs.customBrightness) / 100f).coerceIn(0f, 0.75f)))
                }
            }

            // Expressive Animated Top HUD
            AnimatedVisibility(
                visible = state.hudVisible,
                enter = slideInVertically(animationSpec = spatialSpec) { -it } + fadeIn(effectsSpec),
                exit = slideOutVertically(animationSpec = spatialSpec) { -it } + fadeOut(effectsSpec),
                modifier = Modifier.align(Alignment.TopCenter),
            ) {
                TopAppBar(
                    title = {
                        Column {
                            Text(state.workTitle, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(
                                state.chapterTitle,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    },
                    navigationIcon = {
                        IconButton(onClick = onBack) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
                        }
                    },
                    actions = {
                        IconButton(onClick = viewModel::translateCurrentChapter) {
                            Icon(Icons.Rounded.Translate, contentDescription = "Translate chapter")
                        }
                        if (state.source == "local") {
                            IconButton(onClick = viewModel::addBookmark) {
                                Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark")
                            }
                        }
                        IconButton(onClick = { scope.launch { drawerState.open() } }) {
                            Icon(Icons.AutoMirrored.Rounded.FormatListBulleted, contentDescription = "Chapters")
                        }
                    },
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainer.copy(alpha = 0.96f),
                    ),
                    modifier = Modifier.statusBarsPadding(),
                )
            }

            // Expressive Animated Bottom HUD
            AnimatedVisibility(
                visible = state.hudVisible,
                enter = slideInVertically(animationSpec = spatialSpec) { it } + fadeIn(effectsSpec),
                exit = slideOutVertically(animationSpec = spatialSpec) { it } + fadeOut(effectsSpec),
                modifier = Modifier.align(Alignment.BottomCenter),
            ) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainer.copy(alpha = 0.96f),
                    tonalElevation = 6.dp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .navigationBarsPadding(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconButton(
                            enabled = state.chapterIdx > 1,
                            onClick = { viewModel.goToChapter(state.chapterIdx - 1) },
                        ) {
                            Icon(Icons.AutoMirrored.Rounded.NavigateBefore, contentDescription = "Previous chapter")
                        }
                        Text(
                            text = "Ch. ${state.chapterIdx}/${state.chapters.size.coerceAtLeast(1)} • ${(state.chapterPct * 100).toInt()}%",
                            style = MaterialTheme.typography.labelLarge,
                        )
                        Row {
                            val isVertical = prefs.layoutMode == "SCROLL"
                            IconButton(
                                onClick = {
                                    viewModel.updatePrefs {
                                        it.copy(layoutMode = if (isVertical) "PAGINATED" else "SCROLL")
                                    }
                                },
                            ) {
                                Icon(
                                    imageVector = if (isVertical) Icons.Rounded.SwapVert else Icons.Rounded.SwapHoriz,
                                    contentDescription = if (isVertical) "Vertical reading (tap for Horizontal)" else "Horizontal reading (tap for Vertical)",
                                )
                            }
                            IconButton(onClick = { viewModel.setSettingsOpen(true) }) {
                                Icon(Icons.Rounded.TextFields, contentDescription = "Typography & theme")
                            }
                            IconButton(
                                enabled = state.chapterIdx < state.chapters.size,
                                onClick = { viewModel.goToChapter(state.chapterIdx + 1) },
                            ) {
                                Icon(Icons.AutoMirrored.Rounded.NavigateNext, contentDescription = "Next chapter")
                            }
                        }
                    }
                }
            }
        }
    }

    if (state.showSettings) {
        NovelSettingsSheet(
            prefs = prefs,
            showOriginal = state.showOriginal,
            onSetShowOriginal = viewModel::setShowOriginal,
            onTranslateChapter = viewModel::translateCurrentChapter,
            onDismiss = { viewModel.setSettingsOpen(false) },
            onUpdate = viewModel::updatePrefs,
        )
    }
    }
}

@Composable
private fun NovelScrollBody(
    state: NovelReaderUiState,
    prefs: NovelReaderPrefs,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
    onToggleHud: () -> Unit,
    onAnchorChanged: (Int, Int, Double) -> Unit,
    onPrevChapter: () -> Unit,
    onNextChapter: () -> Unit,
) {
    val listState = rememberLazyListState()

    LaunchedEffect(state.chapterIdx, state.blocks) {
        val targetIndex = if (state.currentBlockIdx <= 0) {
            0
        } else {
            val idx = state.blocks.indexOfFirst { it.blockIdx >= state.currentBlockIdx }
            if (idx >= 0) idx + 1 else 0
        }
        listState.scrollToItem(targetIndex)
    }

    val firstVisible by remember { derivedStateOf { listState.firstVisibleItemIndex } }
    LaunchedEffect(firstVisible, state.blocks) {
        val blockListIdx = (firstVisible - 1).coerceAtLeast(0)
        val block = state.blocks.getOrNull(blockListIdx) ?: return@LaunchedEffect
        val pct = if (state.blocks.size <= 1) 1.0 else (blockListIdx + 1).toDouble() / state.blocks.size.toDouble()
        onAnchorChanged(block.blockIdx, 0, pct)
    }

    val safeInsets = WindowInsets.systemBarsIgnoringVisibility.asPaddingValues()
    LazyColumn(
        state = listState,
        contentPadding = PaddingValues(
            start = prefs.horizontalMarginDp.dp,
            end = prefs.horizontalMarginDp.dp,
            top = safeInsets.calculateTopPadding() + 24.dp,
            bottom = safeInsets.calculateBottomPadding() + 48.dp,
        ),
        verticalArrangement = Arrangement.spacedBy(prefs.paragraphSpacingDp.dp),
        modifier = Modifier
            .fillMaxSize()
            .pointerInput(Unit) {
                detectTapGestures(onTap = { onToggleHud() })
            },
    ) {
        item(key = "header_${state.chapterIdx}", contentType = "header") {
            Text(
                text = state.chapterTitle,
                style = headingStyle,
                modifier = Modifier.padding(bottom = 12.dp),
            )
        }
        itemsIndexed(
            items = state.blocks,
            key = { idx, block -> "${state.chapterIdx}_${idx}_${block.blockIdx}" },
            contentType = { _, block -> block.javaClass.simpleName },
        ) { _, block ->
            NovelBlockView(
                item = NovelPageItem(block = block),
                palette = palette,
                bodyStyle = bodyStyle,
                headingStyle = headingStyle,
            )
        }
        item(key = "footer_${state.chapterIdx}", contentType = "footer") {
            Spacer(Modifier.height(24.dp))
            Row(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                if (state.chapterIdx > 1) {
                    OutlinedButton(onClick = onPrevChapter, modifier = Modifier.weight(1f)) {
                        Text("Previous chapter")
                    }
                }
                if (state.chapterIdx < state.chapters.size) {
                    Button(onClick = onNextChapter, modifier = Modifier.weight(1f)) {
                        Text("Next chapter")
                    }
                }
            }
        }
    }
}

@Composable
private fun NovelPaginatedBody(
    state: NovelReaderUiState,
    prefs: NovelReaderPrefs,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
    onToggleHud: () -> Unit,
    onAnchorChanged: (Int, Int, Double) -> Unit,
    onPrevChapter: () -> Unit,
    onNextChapter: () -> Unit,
) {
    val textMeasurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()

    // Use systemBarsIgnoringVisibility so toggling the floating HUD & system bars
    // NEVER changes reader height, NEVER re-paginates, and NEVER jumps pages.
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.systemBarsIgnoringVisibility),
    ) {
        val horizontalPadPx = with(density) { (prefs.horizontalMarginDp.dp * 2).roundToPx() }
        val verticalPadPx = with(density) { 80.dp.roundToPx() }
        val contentWidthPx = (constraints.maxWidth - horizontalPadPx).coerceAtLeast(100)
        val contentHeightPx = (constraints.maxHeight - verticalPadPx).coerceAtLeast(160)
        val spacingPx = with(density) { prefs.paragraphSpacingDp.dp.roundToPx() }

        // Async off-main-thread pagination so large chapters never jank or ANR the UI thread!
        val pagesState by produceState<List<NovelPage>?>(
            initialValue = null,
            key1 = state.chapterIdx,
            key2 = state.blocks,
            key3 = listOf(
                contentWidthPx,
                contentHeightPx,
                prefs.fontFamily,
                prefs.fontSizeSp,
                prefs.lineHeightMultiplier,
                prefs.paragraphSpacingDp,
                prefs.justifyText,
            ),
        ) {
            value = withContext(Dispatchers.Default) {
                NovelPaginator.paginate(
                    blocks = state.blocks,
                    textMeasurer = textMeasurer,
                    bodyStyle = bodyStyle,
                    headingStyle = headingStyle,
                    maxWidthPx = contentWidthPx,
                    maxHeightPx = contentHeightPx,
                    paragraphSpacingPx = spacingPx,
                )
            }
        }

        val pages = pagesState
        if (pages == null) {
            ExpressiveLoadingState(label = "Laying out pages…")
            return@BoxWithConstraints
        }

        if (pages.isEmpty()) {
            Box(
                Modifier
                    .fillMaxSize()
                    .pointerInput(Unit) { detectTapGestures(onTap = { onToggleHud() }) },
                contentAlignment = Alignment.Center,
            ) {
                Text("Empty chapter", color = palette.secondaryText)
            }
            return@BoxWithConstraints
        }

        // Key pager by chapterIdx so navigating chapters always resets cleanly to the target anchor!
        key(state.chapterIdx, pages.size) {
            val initialPage = remember(pages, state.chapterIdx) {
                NovelPaginator.findPageForAnchor(pages, state.currentBlockIdx, state.currentCharOffset)
                    .coerceIn(0, pages.lastIndex)
            }
            val pagerState = rememberPagerState(initialPage = initialPage, pageCount = { pages.size })

            LaunchedEffect(pagerState.currentPage, pages) {
                val page = pages.getOrNull(pagerState.currentPage) ?: return@LaunchedEffect
                onAnchorChanged(page.startBlockIdx, page.startCharOffset, page.chapterFraction)
            }

            fun stepForward() {
                if (pagerState.currentPage < pages.lastIndex) {
                    scope.launch { pagerState.animateScrollToPage(pagerState.currentPage + 1) }
                } else if (state.chapterIdx < state.chapters.size) {
                    onNextChapter()
                }
            }

            fun stepBackward() {
                if (pagerState.currentPage > 0) {
                    scope.launch { pagerState.animateScrollToPage(pagerState.currentPage - 1) }
                } else if (state.chapterIdx > 1) {
                    onPrevChapter()
                }
            }

            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .onPreviewKeyEvent { event ->
                        if (!prefs.volumeKeysEnabled || state.hudVisible) return@onPreviewKeyEvent false
                        if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                        when (event.key) {
                            Key.VolumeDown -> { stepForward(); true }
                            Key.VolumeUp -> { stepBackward(); true }
                            else -> false
                        }
                    },
            ) {
                HorizontalPager(
                    state = pagerState,
                    beyondViewportPageCount = 1,
                    modifier = Modifier
                        .fillMaxSize()
                        .pointerInput(pages.size) {
                            detectTapGestures { offset ->
                                val nx = offset.x / size.width.toFloat()
                                when {
                                    nx < 0.30f -> stepBackward()
                                    nx > 0.70f -> stepForward()
                                    else -> onToggleHud()
                                }
                            }
                        },
                ) { pageIdx ->
                    val page = pages.getOrNull(pageIdx) ?: return@HorizontalPager
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(
                                horizontal = prefs.horizontalMarginDp.dp,
                                vertical = 28.dp,
                            ),
                        verticalArrangement = Arrangement.spacedBy(prefs.paragraphSpacingDp.dp),
                    ) {
                        page.items.forEach { item ->
                            NovelBlockView(
                                item = item,
                                palette = palette,
                                bodyStyle = bodyStyle,
                                headingStyle = headingStyle,
                            )
                        }
                    }
                }

                // Subtle footer bar
                Row(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .padding(horizontal = prefs.horizontalMarginDp.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = state.chapterTitle,
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.secondaryText,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(Modifier.width(12.dp))
                    Text(
                        text = "${pagerState.currentPage + 1} / ${pages.size}",
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.secondaryText,
                    )
                }
            }
        }
    }
}

@Composable
private fun NovelBlockView(
    item: NovelPageItem,
    palette: NovelPalette,
    bodyStyle: TextStyle,
    headingStyle: TextStyle,
) {
    when (val b = item.block) {
        is NovelBlock.Heading -> Text(
            text = item.textSlice ?: b.text,
            style = headingStyle,
        )

        is NovelBlock.Paragraph -> Text(
            text = item.textSlice ?: b.text,
            style = bodyStyle,
        )

        is NovelBlock.BlockQuote -> Row(modifier = Modifier.padding(start = 12.dp)) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .height(24.dp)
                    .background(palette.secondaryText.copy(alpha = 0.5f)),
            )
            Spacer(Modifier.width(10.dp))
            Text(
                text = item.textSlice ?: b.text,
                style = bodyStyle.copy(fontStyle = FontStyle.Italic, color = palette.secondaryText),
            )
        }

        is NovelBlock.ListItem -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(text = b.bullet, style = bodyStyle)
            Text(text = item.textSlice ?: b.text, style = bodyStyle, modifier = Modifier.weight(1f))
        }

        is NovelBlock.ImageBlock -> AsyncImage(
            model = b.imageUrl,
            contentDescription = b.alt,
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .fillMaxWidth()
                .height(240.dp),
        )

        is NovelBlock.HorizontalRule -> HorizontalDivider(
            color = palette.secondaryText.copy(alpha = 0.35f),
            modifier = Modifier.padding(vertical = 8.dp),
        )
    }
}

@Composable
private fun NovelSettingsSheet(
    prefs: NovelReaderPrefs,
    showOriginal: Boolean,
    onSetShowOriginal: (Boolean) -> Unit,
    onTranslateChapter: () -> Unit,
    onDismiss: () -> Unit,
    onUpdate: ((NovelReaderPrefs) -> NovelReaderPrefs) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Novel Reader Settings", style = MaterialTheme.typography.titleLarge)

            Text("Translation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = !showOriginal,
                    onClick = { onSetShowOriginal(false) },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Translated") }
                SegmentedButton(
                    selected = showOriginal,
                    onClick = { onSetShowOriginal(true) },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Original") }
            }
            OutlinedButton(
                onClick = onTranslateChapter,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Rounded.Translate, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text("Translate this chapter")
            }

            Text("Reading Orientation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                listOf("PAGINATED" to "Horizontal", "SCROLL" to "Vertical").forEachIndexed { idx, (id, label) ->
                    SegmentedButton(
                        selected = prefs.layoutMode == id,
                        onClick = { onUpdate { it.copy(layoutMode = id) } },
                        shape = SegmentedButtonDefaults.itemShape(idx, 2),
                    ) { Text(label) }
                }
            }

            Text("Theme", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                NOVEL_THEME_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.theme == id || (id == "DEEP_SLATE" && prefs.theme == "DARK"),
                        onClick = { onUpdate { it.copy(theme = id) } },
                        label = { Text(label) },
                    )
                }
            }

            Text("Font Family", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                NOVEL_FONT_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.fontFamily == id,
                        onClick = { onUpdate { it.copy(fontFamily = id) } },
                        label = { Text(label) },
                    )
                }
            }

            var fontSizeDraft by remember(prefs.fontSizeSp) { mutableStateOf(prefs.fontSizeSp) }
            Text("Font Size (${fontSizeDraft.toInt()} sp)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = fontSizeDraft,
                onValueChange = { fontSizeDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(fontSizeSp = fontSizeDraft) } },
                valueRange = 13f..28f,
            )

            var lineHeightDraft by remember(prefs.lineHeightMultiplier) { mutableStateOf(prefs.lineHeightMultiplier) }
            Text("Line Height (${String.format(java.util.Locale.ROOT, "%.2f", lineHeightDraft)}x)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = lineHeightDraft,
                onValueChange = { lineHeightDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(lineHeightMultiplier = lineHeightDraft) } },
                valueRange = 1.2f..2.2f,
            )

            var marginDraft by remember(prefs.horizontalMarginDp) { mutableStateOf(prefs.horizontalMarginDp) }
            Text("Margins (${marginDraft.toInt()} dp)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = marginDraft,
                onValueChange = { marginDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(horizontalMarginDp = marginDraft) } },
                valueRange = 8f..40f,
            )

            ListItem(
                headlineContent = { Text("Justify text") },
                trailingContent = {
                    Switch(checked = prefs.justifyText, onCheckedChange = { v -> onUpdate { it.copy(justifyText = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Volume key page turns") },
                trailingContent = {
                    Switch(checked = prefs.volumeKeysEnabled, onCheckedChange = { v -> onUpdate { it.copy(volumeKeysEnabled = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Keep screen on") },
                trailingContent = {
                    Switch(checked = prefs.keepScreenOn, onCheckedChange = { v -> onUpdate { it.copy(keepScreenOn = v) } })
                },
            )
        }
    }
}

private val NOVEL_THEME_OPTIONS = listOf(
    "MATERIAL_YOU" to "Material You",
    "WARM_PAPER" to "Warm Paper",
    "SEPIA" to "Sepia",
    "SOFT_SAGE" to "Soft Sage",
    "DEEP_SLATE" to "Deep Slate",
    "OLED" to "OLED Black",
)

private val NOVEL_FONT_OPTIONS = listOf(
    "SERIF" to "Serif",
    "SANS" to "Sans",
    "MONO" to "Mono",
    "SYSTEM" to "System",
)
