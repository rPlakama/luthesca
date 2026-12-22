package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.AnnotationDto
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import dev.luthesca.mobile.core.network.dto.CreateAnnotationRequest
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.NeighborWorkDto
import dev.luthesca.mobile.core.network.dto.PdfViewSupport
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.UpdateAnnotationRequest
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import dev.luthesca.mobile.feature.reader.shared.resolveEdgeReadableChapter
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import javax.inject.Inject

/**
 * Immutable UI state for the Novel / AO3 reader. Lists are [ImmutableList]s so Compose can skip
 * recomposition of the reader bodies when unrelated fields (HUD, drawer, search query) change.
 */
@Immutable
data class NovelReaderUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val source: String = "local",
    val workId: String = "",
    val workTitle: String = "",
    val coverSeed: Color? = null,
    /** True when the current local work is a PDF read through the reflowable text view. */
    val isPdf: Boolean = false,
    /** Page count of the current work (PDF fixed-page ↔ text view switching). */
    val pageCount: Int = 0,
    val chapters: ImmutableList<ChapterSummaryDto> = persistentListOf(),
    val prevWork: NeighborWorkDto? = null,
    val nextWork: NeighborWorkDto? = null,
    val chapterIdx: Int = 1,
    val chapterTitle: String = "",
    val blocks: ImmutableList<NovelBlock> = persistentListOf(),
    val currentBlockIdx: Int = 0,
    val currentCharOffset: Int = 0,
    val landAtEnd: Boolean = false,
    val chapterPct: Double = 0.0,
    val bookmarks: ImmutableList<BookmarkDto> = persistentListOf(),
    val annotations: ImmutableList<AnnotationDto> = persistentListOf(),
    val showOriginal: Boolean = false,
    val hudVisible: Boolean = false,
    val showSettings: Boolean = false,
    // In-chapter search ("find in chapter")
    val searchOpen: Boolean = false,
    val searchQuery: String = "",
    val searchMatches: ImmutableList<NovelTextMatch> = persistentListOf(),
    val activeMatchIndex: Int = -1,
    val searchJumpToken: Int = 0,
    // Highlight/annotation create-or-edit sheet (local works only)
    val annotationEditor: NovelAnnotationEditorState? = null,
) {
    val activeMatch: NovelTextMatch?
        get() = searchMatches.getOrNull(activeMatchIndex)

    val annotationsForCurrentChapter: List<NovelAnnotationRange>
        get() = annotations.mapNotNull { ann ->
            if (ann.chapterIdx != chapterIdx) null else ann.toRange()
        }
}

internal fun AnnotationDto.toRange(): NovelAnnotationRange = NovelAnnotationRange(
    id = id,
    chapterIdx = chapterIdx,
    startBlock = startBlock,
    startOffset = startOffset,
    endBlock = endBlock,
    endOffset = endOffset,
    selectedText = selectedText,
    noteMd = noteMd,
    colorSlot = colorSlot,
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

    /** One-shot user-facing messages surfaced as Snackbars (bookmark / translation / highlight failures). */
    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val messages: SharedFlow<String> = _messages.asSharedFlow()

    private var searchJob: Job? = null
    private var translateJob: Job? = null
    private var chapterLoadJob: Job? = null
    private var exitFlushed = false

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
        initialFromEnd: Boolean = false,
    ) {
        chapterLoadJob?.cancel()
        searchJob?.cancel()
        translateJob?.cancel()
        chapterLoadJob = viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = true,
                    error = null,
                    workId = workId,
                    source = source,
                    isPdf = false,
                    pageCount = 0,
                    showOriginal = preferOriginal,
                    prevWork = null,
                    nextWork = null,
                    landAtEnd = initialFromEnd,
                    searchOpen = false,
                    searchQuery = "",
                    searchMatches = persistentListOf(),
                    activeMatchIndex = -1,
                    annotationEditor = null,
                    annotations = persistentListOf(),
                    bookmarks = persistentListOf(),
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
                    val startChapter = if (initialChapter <= 0 || initialFromEnd) {
                        resolveEdgeReadableChapter(chapterList, fromEnd = true)
                    } else {
                        initialChapter.coerceIn(1, totalChapters)
                    }
                    val initialBlock = if (!initialFromEnd && detail.progress?.chapterIdx == startChapter) detail.progress.blockIdx else 0
                    val initialOffset = if (!initialFromEnd && detail.progress?.chapterIdx == startChapter) detail.progress.charOffset else 0

                    _state.update {
                        it.copy(
                            source = "ao3",
                            workId = workId,
                            workTitle = work.title,
                            isPdf = false,
                            pageCount = 0,
                            chapters = chapterList.toImmutableList(),
                            bookmarks = persistentListOf(),
                        )
                    }
                    loadChapterInternal("ao3", workId, startChapter, initialBlock, initialOffset, landAtEnd = initialFromEnd)
                } else {
                    val workDef = async { repository.workDetail(workId) }
                    val bmDef = async { runCatching { repository.workBookmarks(workId) }.getOrDefault(emptyList()) }
                    val annDef = async { runCatching { repository.workAnnotations(workId) }.getOrDefault(emptyList()) }
                    val neighborsDef = async { runCatching { repository.neighbors(workId) }.getOrNull() }
                    val work = workDef.await()
                    val bookmarks = bmDef.await()
                    val annotations = annDef.await()
                    val neighbors = neighborsDef.await()
                    // PDF fixed-page works carry no chapters; synthesize Web-parity `Pages X–Y`
                    // groups (15 pages each) so the reflowable reader, TOC, progress and neighbor
                    // chaining work unchanged (see PdfViewSupport / server `is_pdf_reflow`).
                    val isPdf = PdfViewSupport.isPdf(work)
                    val totalChapters = if (isPdf) {
                        PdfViewSupport.chapterCountFor(work)
                    } else {
                        work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                    }
                    val chapterList = when {
                        work.chapters.isNotEmpty() -> work.chapters
                        isPdf -> PdfViewSupport.syntheticChapters(work.pageCount)
                        else -> (1..totalChapters).map { ChapterSummaryDto(idx = it, title = "Chapter $it") }
                    }
                    val startChapter = if (initialChapter <= 0 || initialFromEnd) {
                        resolveEdgeReadableChapter(chapterList, fromEnd = true)
                    } else {
                        val clamped = initialChapter.coerceIn(1, totalChapters)
                        val row = chapterList.firstOrNull { it.idx == clamped }
                        val hasWordEvidence = chapterList.any { it.wordCount > 0 }
                        if (hasWordEvidence && row != null && row.wordCount <= 0) {
                            resolveEdgeReadableChapter(chapterList, fromEnd = false)
                        } else {
                            clamped
                        }
                    }
                    // Resume the saved in-chapter anchor. For PDFs, page-view progress maps to its
                    // synthetic text chapter via `initialChapterFor`, so the saved block/char
                    // offsets are only reused when that chapter matches the one being opened.
                    val progress = work.progress
                    val progressChapter = if (isPdf) {
                        progress?.let { PdfViewSupport.initialChapterFor(work) }
                    } else {
                        progress?.chapterIdx
                    }
                    val anchorMatches = !initialFromEnd && progress != null && progressChapter == startChapter
                    val initialBlock = if (anchorMatches) progress.blockIdx else 0
                    val initialOffset = if (anchorMatches) progress.charOffset else 0

                    val seed = work.seedColor() ?: work.seriesId?.takeIf { it.isNotBlank() }?.let { sid ->
                        runCatching { repository.seriesDetail(sid).series.seedColor() }.getOrNull()
                    }
                    _state.update {
                        it.copy(
                            source = "local",
                            workId = workId,
                            workTitle = work.title,
                            coverSeed = seed,
                            isPdf = isPdf,
                            pageCount = work.pageCount,
                            chapters = chapterList.toImmutableList(),
                            prevWork = neighbors?.effectivePrev,
                            nextWork = neighbors?.effectiveNext,
                            bookmarks = bookmarks.toImmutableList(),
                            annotations = annotations.toImmutableList(),
                        )
                    }
                    loadChapterInternal("local", workId, startChapter, initialBlock, initialOffset, landAtEnd = initialFromEnd)
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun goToChapter(chapterIdx: Int, blockIdx: Int = 0, charOffset: Int = 0, landAtEnd: Boolean = false) {
        val st = _state.value
        val maxCh = st.chapters.size.coerceAtLeast(1)
        val clamped = chapterIdx.coerceIn(1, maxCh)
        chapterLoadJob?.cancel()
        chapterLoadJob = viewModelScope.launch {
            loadChapterInternal(st.source, st.workId, clamped, blockIdx, charOffset, landAtEnd = landAtEnd)
        }
    }

    fun retryChapter() {
        val st = _state.value
        if (st.workId.isBlank()) return
        goToChapter(st.chapterIdx, st.currentBlockIdx, st.currentCharOffset)
    }

    fun setShowOriginal(preferOriginal: Boolean) {
        val st = _state.value
        if (st.showOriginal == preferOriginal) return
        _state.update { it.copy(showOriginal = preferOriginal) }
        chapterLoadJob?.cancel()
        chapterLoadJob = viewModelScope.launch {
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
        translateJob?.cancel()
        translateJob = viewModelScope.launch {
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
            }.onFailure { err ->
                notify("Couldn't start translation: ${repository.formatError(err)}")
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
        landAtEnd: Boolean = false,
    ) {
        _state.update { it.copy(isLoading = true, error = null) }
        runCatching {
            val parsed = if (source == "ao3") {
                repository.parsedAo3Chapter(workId, chapterIdx, forceRefresh = forceRefresh, preferOriginal = preferOriginal)
            } else {
                repository.parsedChapter(workId, chapterIdx, forceRefresh = forceRefresh, preferOriginal = preferOriginal)
            }
            val immutableBlocks = parsed.blocks.toImmutableList()
            _state.update {
                it.copy(
                    isLoading = false,
                    chapterIdx = chapterIdx,
                    chapterTitle = parsed.title.ifBlank { "Chapter $chapterIdx" },
                    blocks = immutableBlocks,
                    currentBlockIdx = anchorBlock,
                    currentCharOffset = anchorOffset,
                    landAtEnd = landAtEnd,
                    chapterPct = if (landAtEnd) 1.0 else 0.0,
                )
            }
            refreshSearchForBlocks(immutableBlocks)
            prefetchAdjacent(source, workId, chapterIdx)
        }.onFailure { err ->
            _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
        }
    }

    /**
     * Re-runs the active in-chapter search against newly loaded blocks (e.g. after translate/original
     * toggle or chapter jump) and resets the active hit without forcing a scroll jump.
     */
    private fun refreshSearchForBlocks(blocks: List<NovelBlock>) {
        val st = _state.value
        val query = st.searchQuery
        if (!st.searchOpen || query.trim().length < NovelTextSearch.MIN_QUERY_LENGTH) return
        searchJob?.cancel()
        searchJob = viewModelScope.launch {
            val matches = withContext(Dispatchers.Default) { NovelTextSearch.findMatches(blocks, query) }
            if (_state.value.searchQuery == query && _state.value.blocks === blocks) {
                _state.update {
                    // Keep no active hit after a chapter/translation refresh: the reader must stay
                    // on its landing anchor (start/end) instead of jumping to the first match; the
                    // next/previous controls select and jump explicitly.
                    it.copy(
                        searchMatches = matches.toImmutableList(),
                        activeMatchIndex = -1,
                    )
                }
            }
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

    /**
     * Reports the reader's current anchor. [chapterIdx] is passed by the bodies so a stale anchor
     * callback from the previously displayed chapter can never overwrite the freshly loaded
     * chapter's progress (the old reset-to-0 / anchor overwrite race).
     */
    fun onAnchorChanged(chapterIdx: Int, blockIdx: Int, charOffset: Int, chapterFraction: Double) {
        val st = _state.value
        if (st.isLoading || chapterIdx != st.chapterIdx || st.workId.isBlank()) return
        val clampedPct = chapterFraction.coerceIn(0.0, 1.0)
        _state.update {
            if (it.chapterIdx != chapterIdx) it else it.copy(
                currentBlockIdx = blockIdx,
                currentCharOffset = charOffset,
                chapterPct = clampedPct,
            )
        }
        if (st.source == "ao3") {
            // Debounce + outbox + retry live inside ProgressSyncManager (source-tagged "ao3").
            progressSync.reportAo3Progress(
                workId = st.workId,
                chapterIdx = st.chapterIdx,
                blockIdx = blockIdx,
                charOffset = charOffset,
                pct = clampedPct,
                immediate = false,
            )
            return
        }
        val lastChapterIdx = st.chapters.maxOfOrNull { it.idx } ?: st.chapters.size.coerceAtLeast(1)
        val completed = st.chapterIdx >= lastChapterIdx && clampedPct >= 0.98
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

    // ---- Bookmarks -------------------------------------------------------------------------

    fun addBookmark() {
        val st = _state.value
        if (st.source == "ao3" || st.workId.isBlank()) return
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
                _state.update { it.copy(bookmarks = updated.toImmutableList()) }
            }.onSuccess {
                notify("Bookmark added")
            }.onFailure { err ->
                notify("Couldn't add bookmark: ${repository.formatError(err)}")
            }
        }
    }

    fun deleteBookmark(bookmarkId: String) {
        val workId = _state.value.workId
        if (workId.isBlank()) return
        viewModelScope.launch {
            runCatching {
                repository.deleteWorkBookmark(workId, bookmarkId)
                val updated = repository.workBookmarks(workId)
                _state.update { it.copy(bookmarks = updated.toImmutableList()) }
            }.onFailure { err ->
                notify("Couldn't delete bookmark: ${repository.formatError(err)}")
            }
        }
    }

    // ---- In-chapter search -----------------------------------------------------------------

    fun openSearch() {
        _state.update {
            it.copy(
                searchOpen = true,
                hudVisible = false,
                showSettings = false,
                annotationEditor = null,
            )
        }
    }

    fun closeSearch() {
        searchJob?.cancel()
        _state.update {
            it.copy(
                searchOpen = false,
                searchQuery = "",
                searchMatches = persistentListOf(),
                activeMatchIndex = -1,
            )
        }
    }

    fun updateSearchQuery(query: String) {
        _state.update { it.copy(searchQuery = query, activeMatchIndex = -1) }
        searchJob?.cancel()
        val blocks = _state.value.blocks
        val needle = query.trim()
        if (needle.length < NovelTextSearch.MIN_QUERY_LENGTH) {
            _state.update { it.copy(searchMatches = persistentListOf(), activeMatchIndex = -1) }
            return
        }
        searchJob = viewModelScope.launch {
            val matches = withContext(Dispatchers.Default) { NovelTextSearch.findMatches(blocks, needle) }
            if (_state.value.searchQuery != query) return@launch
            _state.update {
                it.copy(
                    searchMatches = matches.toImmutableList(),
                    activeMatchIndex = if (matches.isEmpty()) -1 else 0,
                    searchJumpToken = if (matches.isEmpty()) it.searchJumpToken else it.searchJumpToken + 1,
                )
            }
        }
    }

    fun nextSearchMatch() = stepSearchMatch(+1)

    fun previousSearchMatch() = stepSearchMatch(-1)

    private fun stepSearchMatch(delta: Int) {
        val st = _state.value
        if (st.searchMatches.isEmpty()) return
        val next = NovelTextSearch.cycleIndex(st.activeMatchIndex, st.searchMatches.size, delta)
        if (next < 0) return
        _state.update { it.copy(activeMatchIndex = next, searchJumpToken = it.searchJumpToken + 1) }
    }

    // ---- Highlights / annotations (local works) --------------------------------------------

    fun openAnnotationForBlock(blockIdx: Int) {
        val st = _state.value
        if (st.source != "local" || st.isLoading) return
        val block = st.blocks.firstOrNull { it.blockIdx == blockIdx } ?: return
        val text = NovelTextSearch.searchableText(block)?.takeIf { it.isNotBlank() } ?: return
        _state.update {
            it.copy(
                annotationEditor = novelCreateAnnotationState(st.chapterIdx, blockIdx, text),
                hudVisible = false,
                showSettings = false,
                // Drop any active find session so highlights/jump state never linger behind the sheet.
                searchOpen = false,
                searchQuery = "",
                searchMatches = persistentListOf(),
                activeMatchIndex = -1,
            )
        }
    }

    fun openAnnotationEditor(annotationId: String) {
        val st = _state.value
        if (st.source != "local") return
        val ann = st.annotations.firstOrNull { it.id == annotationId } ?: return
        val range = ann.toRange()
        if (range.chapterIdx != st.chapterIdx) {
            goToChapter(range.chapterIdx, range.startBlock, range.startOffset)
        }
        _state.update {
            it.copy(
                annotationEditor = novelEditAnnotationState(range),
                hudVisible = false,
                showSettings = false,
                searchOpen = false,
                searchQuery = "",
                searchMatches = persistentListOf(),
                activeMatchIndex = -1,
            )
        }
    }

    fun dismissAnnotationEditor() {
        _state.update { it.copy(annotationEditor = null) }
    }

    /**
     * Saves the annotation editor: creates a new single-block highlight in create mode, or PATCHes
     * note/color in edit mode (the server's PATCH endpoint does not allow moving offsets).
     */
    fun saveAnnotation(draft: NovelAnnotationDraft) {
        val st = _state.value
        val editor = st.annotationEditor ?: return
        if (st.source != "local" || st.workId.isBlank() || editor.isSaving) return
        val workId = st.workId
        viewModelScope.launch {
            _state.update { current ->
                current.copy(annotationEditor = current.annotationEditor?.copy(isSaving = true, error = null))
            }
            runCatching {
                if (editor.annotationId == null) {
                    val sourceText = editor.sourceText.orEmpty()
                    val start = draft.startOffset.coerceIn(0, sourceText.length)
                    val end = draft.endOffset.coerceIn(start, sourceText.length)
                    require(end > start) { "Select some text to highlight" }
                    repository.createAnnotation(
                        workId,
                        CreateAnnotationRequest(
                            chapterIdx = editor.chapterIdx,
                            startBlock = editor.startBlock,
                            startOffset = start,
                            endBlock = editor.startBlock,
                            endOffset = end,
                            selectedText = sourceText.substring(start, end),
                            noteMd = draft.noteMd,
                            colorSlot = draft.colorSlot,
                        ),
                    )
                } else {
                    repository.updateAnnotation(
                        editor.annotationId,
                        UpdateAnnotationRequest(noteMd = draft.noteMd, colorSlot = draft.colorSlot),
                    )
                }
                val updated = repository.workAnnotations(workId)
                _state.update { current ->
                    if (current.workId != workId) {
                        current
                    } else {
                        current.copy(
                            annotations = updated.toImmutableList(),
                            annotationEditor = null,
                        )
                    }
                }
                notify(if (editor.annotationId == null) "Highlight saved" else "Highlight updated")
            }.onFailure { err ->
                val message = "Couldn't save highlight: ${repository.formatError(err)}"
                _state.update { current ->
                    current.copy(annotationEditor = current.annotationEditor?.copy(isSaving = false, error = message))
                }
                notify(message)
            }
        }
    }

    fun deleteAnnotation(annotationId: String) {
        val st = _state.value
        if (st.source != "local" || st.workId.isBlank()) return
        val workId = st.workId
        viewModelScope.launch {
            runCatching {
                repository.deleteAnnotation(annotationId)
                val updated = repository.workAnnotations(workId)
                _state.update { current ->
                    if (current.workId != workId) {
                        current
                    } else {
                        current.copy(
                            annotations = updated.toImmutableList(),
                            annotationEditor = current.annotationEditor?.takeIf { it.annotationId != annotationId },
                        )
                    }
                }
            }.onSuccess {
                notify("Highlight deleted")
            }.onFailure { err ->
                val message = "Couldn't delete highlight: ${repository.formatError(err)}"
                _state.update { current ->
                    current.copy(annotationEditor = current.annotationEditor?.copy(error = message))
                }
                notify(message)
            }
        }
    }

    // ---- HUD / prefs -----------------------------------------------------------------------

    fun toggleHud() = _state.update { it.copy(hudVisible = !it.hudVisible, showSettings = false) }
    fun setSettingsOpen(open: Boolean) = _state.update { it.copy(showSettings = open) }
    fun updatePrefs(transform: (NovelReaderPrefs) -> NovelReaderPrefs) {
        viewModelScope.launch { store.updateNovelPrefs(transform) }
    }

    /**
     * 0-based fixed-page target for the current text chapter (PDF "Fixed pages" view switch):
     * first page of the current synthetic `Pages X–Y` group; for non-PDF works returns 0.
     */
    fun targetFixedPage(): Int {
        val st = _state.value
        if (st.pageCount <= 0) return 0
        return PdfViewSupport.firstPageForChapter(st.chapterIdx, st.pageCount)
    }

    /**
     * Flushes progress when the reader leaves (explicit neighbor hand-off or `onCleared`). AO3 uses
     * the source-tagged outbox: cancel any pending debounce for this work before flushing so the
     * nested progress write cannot race the exit flush.
     */
    fun flushProgressOnExit() {
        // Idempotent: neighbor hand-off flushes explicitly before navigation, and `onCleared`
        // runs afterwards when the old back-stack entry is destroyed -> never double-write.
        if (exitFlushed) return
        val st = _state.value
        if (st.workId.isBlank()) return
        exitFlushed = true
        if (st.source == "ao3") {
            // Explicit cancel before the immediate flush (flushAo3ProgressNow also cancels the
            // debounce); failures are persisted to the source-tagged outbox for retry.
            progressSync.cancelPending(st.workId, source = "ao3")
            progressSync.flushAo3ProgressNow(
                workId = st.workId,
                chapterIdx = st.chapterIdx,
                blockIdx = st.currentBlockIdx,
                charOffset = st.currentCharOffset,
                pct = st.chapterPct,
            )
            return
        }
        val lastChapterIdx = st.chapters.maxOfOrNull { it.idx } ?: st.chapters.size.coerceAtLeast(1)
        progressSync.flushNow(
            st.workId,
            ProgressUpdateRequest(
                chapterIdx = st.chapterIdx,
                blockIdx = st.currentBlockIdx,
                charOffset = st.currentCharOffset,
                pct = st.chapterPct,
                completed = st.chapterIdx >= lastChapterIdx && st.chapterPct >= 0.98,
                updatedAt = System.currentTimeMillis(),
            ),
        )
    }

    private fun notify(message: String) {
        _messages.tryEmit(message)
    }

    override fun onCleared() {
        flushProgressOnExit()
        chapterLoadJob?.cancel()
        searchJob?.cancel()
        translateJob?.cancel()
        super.onCleared()
    }
}
