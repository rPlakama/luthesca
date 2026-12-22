package dev.luthesca.mobile.feature.reader.manga

import android.content.Context
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.NeighborWorkDto
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.core.network.dto.PdfViewSupport
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.feature.reader.manga.loader.LuthescaPageLoader
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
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
import okhttp3.Call
import java.io.File
import javax.inject.Inject
import javax.inject.Named

/**
 * Immutable UI state for the fixed-page / Manga reader. [pages] is an [ImmutableList] of stable
 * [MangaPage] handles (pages mutate only through their own [MangaPage.state] flow).
 */
@Immutable
data class MangaReaderUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val workId: String = "",
    val title: String = "",
    val coverSeed: Color? = null,
    val manifest: PageManifestDto? = null,
    /** True when the current work is a PDF (offers the reflowable-text view switch). */
    val isPdf: Boolean = false,
    /** Total pages of the current work (PDF page ↔ synthetic text-chapter mapping). */
    val pageCount: Int = 0,
    val pages: ImmutableList<MangaPage> = persistentListOf(),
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
    // Retrying Call.Factory (non-blocking 429/Retry-After handling) shared with the API client.
    @Named("image-calls") private val imageCallFactory: Call.Factory,
    private val progressSync: ProgressSyncManager,
) : ViewModel() {

    private val _state = MutableStateFlow(MangaReaderUiState())
    val state: StateFlow<MangaReaderUiState> = _state.asStateFlow()
    val prefsFlow = store.mangaPrefsFlow
    val uiPrefsFlow = store.uiPrefsFlow

    /** One-shot user-facing messages surfaced as Snackbars (bookmark failures etc.). */
    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val messages: SharedFlow<String> = _messages.asSharedFlow()

    private var loadJob: Job? = null
    private var bookmarkJob: Job? = null
    private var loader: LuthescaPageLoader? = null
    private var exitFlushed = false

    fun loadWork(workId: String, initialPage: Int) {
        loadJob?.cancel()
        bookmarkJob?.cancel()
        loader?.recycle()
        loader = null
        // Reset pages/work atomically so an exit flush mid-load can never report the previous
        // work's page index against the newly selected work.
        _state.update {
            MangaReaderUiState(
                isLoading = true,
                error = null,
                workId = workId,
            )
        }
        loadJob = viewModelScope.launch {
            runCatching {
                val workDef = async { repository.workDetail(workId) }
                val manifestDef = async { repository.pageManifest(workId) }
                val neighborsDef = async { runCatching { repository.neighbors(workId) }.getOrNull() }

                val work = workDef.await()
                val manifest = manifestDef.await()
                val neighbors = neighborsDef.await()
                val pages = manifest.pages.map(MangaPage::fromDim)
                val lastIdx = (pages.size - 1).coerceAtLeast(0)
                val startPage = if (initialPage < 0) lastIdx else initialPage.coerceIn(0, lastIdx)

                val pageCacheDir = File(appContext.cacheDir, "manga_pages")
                val pageLoader = LuthescaPageLoader(
                    workId = workId,
                    pages = pages,
                    callFactory = imageCallFactory,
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
                        isPdf = PdfViewSupport.isPdf(work),
                        pageCount = work.pageCount.coerceAtLeast(pages.size),
                        pages = pages.toImmutableList(),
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

    fun retryLoad(workId: String, initialPage: Int) = loadWork(workId, initialPage)

    fun onPageChanged(pageIndex: Int) {
        val current = _state.value
        val total = current.pages.size
        if (total <= 0 || current.isLoading || current.workId.isBlank()) return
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

    /**
     * 1-based synthetic text chapter for the current page (PDF "Reflowable text" view switch):
     * maps the page into its `Pages X–Y` group (15 pages per chapter, matching Web/server).
     */
    fun targetTextChapter(): Int {
        val st = _state.value
        if (st.pageCount <= 0) return 1
        return PdfViewSupport.chapterForPage(st.currentPageIndex, st.pageCount)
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
        if (st.workId.isBlank() || st.pages.isEmpty()) return
        bookmarkJob?.cancel()
        bookmarkJob = viewModelScope.launch {
            runCatching {
                repository.createWorkBookmark(
                    st.workId,
                    CreateBookmarkRequest(
                        chapterIdx = 1,
                        pageIdx = st.currentPageIndex,
                        label = "Page ${st.currentPageIndex + 1}",
                    ),
                )
            }.onSuccess {
                notify("Bookmark added")
            }.onFailure { err ->
                notify("Couldn't add bookmark: ${repository.formatError(err)}")
            }
        }
    }

    fun updatePrefs(transform: (MangaReaderPrefs) -> MangaReaderPrefs) {
        viewModelScope.launch { store.updateMangaPrefs(transform) }
    }

    /**
     * Flushes the current page progress. The screen calls this before handing off to a neighbor
     * work; `onCleared` covers back/exit. No duplicate `DisposableEffect` flush on the screen, so
     * configuration changes (which dispose the composable but keep the ViewModel) do not double-write.
     */
    fun flushProgressOnExit() {
        // Idempotent: neighbor hand-off flushes explicitly before navigation and `onCleared`
        // runs afterwards when the old entry is destroyed -> never double-write.
        if (exitFlushed) return
        val st = _state.value
        val total = st.pages.size
        if (st.workId.isBlank() || st.isLoading || total <= 0) return
        exitFlushed = true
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

    private fun notify(message: String) {
        _messages.tryEmit(message)
    }

    override fun onCleared() {
        flushProgressOnExit()
        loadJob?.cancel()
        bookmarkJob?.cancel()
        loader?.recycle()
        loader = null
        super.onCleared()
    }
}
