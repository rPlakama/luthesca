package dev.luthesca.mobile.feature.ao3

import androidx.compose.runtime.Immutable
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkDto
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkRequest
import dev.luthesca.mobile.core.network.dto.Ao3CommentRequest
import dev.luthesca.mobile.core.network.dto.Ao3ProgressDto
import dev.luthesca.mobile.core.network.dto.Ao3WorkDetailDto
import dev.luthesca.mobile.core.network.dto.WorkTranslationDto
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.ui.components.runTranslationTrigger
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import javax.inject.Inject

/** Plain-text comment row rendered in the AO3 work detail comment list. */
@Immutable
data class Ao3CommentUi(
    val commentId: String,
    val parentId: String?,
    val depth: Int,
    val author: String,
    val authorLogin: String?,
    val postedAt: String?,
    val bodyText: String,
)

@Immutable
data class Ao3WorkDetailUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val work: Ao3WorkDetailDto? = null,
    val progress: Ao3ProgressDto? = null,
    val translation: WorkTranslationDto? = null,
    val summaryText: String? = null,
    val kudosed: Boolean = false,
    val subscribed: Boolean = false,
    val markedForLater: Boolean = false,
    val bookmarkId: Long? = null,
    val bookmark: Ao3BookmarkDto? = null,
    val comments: ImmutableList<Ao3CommentUi> = persistentListOf(),
    val commentsLoaded: Boolean = false,
    val commentsLoading: Boolean = false,
    val commentsError: String? = null,
    val commentsTotal: Long? = null,
    val commentsHasMore: Boolean = false,
    val commentPosting: Boolean = false,
    val commentPostedVersion: Int = 0,
    val bookmarkSaving: Boolean = false,
    val bookmarkError: String? = null,
    val bookmarkSavedVersion: Int = 0,
    val message: String? = null,
)

@HiltViewModel
class Ao3WorkDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val translationMonitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(Ao3WorkDetailUiState())
    val state: StateFlow<Ao3WorkDetailUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow

    private var loadJob: Job? = null
    private var kudosJob: Job? = null
    private var subscribeJob: Job? = null
    private var markJob: Job? = null
    private var bookmarkJob: Job? = null
    private var commentsJob: Job? = null
    private var commentPostJob: Job? = null
    private var commentDeleteJob: Job? = null
    private var translationJob: Job? = null

    init {
        viewModelScope.launch {
            translationMonitor.completedWorkIds.collect { finishedId ->
                val currentId = _state.value.work?.ao3Id
                if (currentId != null && finishedId == currentId) {
                    load(currentId, refresh = true)
                }
            }
        }
    }

    fun load(workId: String, refresh: Boolean = true) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(isLoading = it.work == null, error = null) }
            try {
                val resp = repository.ao3WorkDetail(workId, forceRefresh = refresh)
                // Parse the AO3 summary HTML off the main thread (Jsoup is CPU-bound) and cache the
                // plain text in state so recomposition never re-parses HTML on the UI thread.
                val rawSummary = resp.translation?.summaryHtml?.takeIf { it.isNotBlank() } ?: resp.work.summary
                val summaryText = withContext(Dispatchers.Default) { parseAo3SummaryText(rawSummary) }
                val userState = resp.userState
                val sameWork = _state.value.work?.ao3Id == resp.work.ao3Id
                _state.update {
                    it.copy(
                        isLoading = false,
                        work = resp.work,
                        progress = resp.progress,
                        translation = resp.translation,
                        summaryText = summaryText,
                        kudosed = userState?.kudosed == true,
                        subscribed = userState?.subscribed == true,
                        markedForLater = userState?.markedForLater == true,
                        bookmarkId = userState?.bookmarkId,
                        bookmark = userState?.bookmark,
                        comments = if (sameWork) it.comments else persistentListOf(),
                        commentsLoaded = if (sameWork) it.commentsLoaded else false,
                        commentsError = if (sameWork) it.commentsError else null,
                        commentsTotal = if (sameWork) it.commentsTotal else null,
                        commentsHasMore = if (sameWork) it.commentsHasMore else false,
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun leaveKudos() {
        val id = _state.value.work?.ao3Id ?: return
        if (_state.value.kudosed) return
        kudosJob?.cancel()
        kudosJob = viewModelScope.launch {
            try {
                repository.ao3Kudos(id)
                _state.update { it.copy(kudosed = true, message = "Kudos left!") }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun toggleSubscribe() {
        val work = _state.value.work ?: return
        val id = work.ao3Id.ifBlank { return }
        val next = !_state.value.subscribed
        subscribeJob?.cancel()
        subscribeJob = viewModelScope.launch {
            try {
                if (next) {
                    val resp = repository.ao3Subscribe(id, kind = "Work", title = work.title)
                    val already = resp.outcome?.already == true
                    _state.update {
                        it.copy(
                            subscribed = true,
                            message = if (already) "Already subscribed to updates" else "Subscribed to updates",
                        )
                    }
                } else {
                    repository.ao3Unsubscribe(id)
                    _state.update { it.copy(subscribed = false, message = "Unsubscribed from updates") }
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun toggleMarkForLater() {
        val id = _state.value.work?.ao3Id ?: return
        val next = !_state.value.markedForLater
        markJob?.cancel()
        markJob = viewModelScope.launch {
            try {
                val resp = if (next) {
                    repository.ao3MarkForLater(id)
                } else {
                    repository.ao3ClearMarkForLater(id)
                }
                _state.update {
                    it.copy(
                        markedForLater = resp.markedForLater ?: next,
                        message = if (next) "Marked for later" else "Removed from Mark for Later",
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun markAsRead() {
        val id = _state.value.work?.ao3Id ?: return
        markJob?.cancel()
        markJob = viewModelScope.launch {
            try {
                val resp = repository.ao3MarkAsRead(id)
                _state.update {
                    it.copy(
                        markedForLater = resp.markedForLater ?: false,
                        message = "Marked as read",
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun saveBookmark(notes: String, tags: List<String>, isPrivate: Boolean, rec: Boolean) {
        val id = _state.value.work?.ao3Id ?: return
        val existingId = _state.value.bookmarkId
        bookmarkJob?.cancel()
        bookmarkJob = viewModelScope.launch {
            _state.update { it.copy(bookmarkSaving = true, bookmarkError = null) }
            try {
                val request = Ao3BookmarkRequest(
                    notes = notes.trim(),
                    tags = tags,
                    isPrivate = isPrivate,
                    rec = rec,
                )
                val resp = if (existingId != null) {
                    repository.ao3UpdateBookmark(existingId, request)
                } else {
                    repository.ao3CreateBookmark(id, request)
                }
                _state.update {
                    it.copy(
                        bookmarkSaving = false,
                        bookmarkError = null,
                        bookmarkId = resp.bookmarkId ?: existingId,
                        bookmark = resp.bookmark,
                        bookmarkSavedVersion = it.bookmarkSavedVersion + 1,
                        message = if (existingId != null) "Bookmark updated" else "Bookmark saved",
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(bookmarkSaving = false, bookmarkError = repository.formatError(err))
                }
            }
        }
    }

    fun deleteBookmark() {
        val bookmarkId = _state.value.bookmarkId ?: return
        bookmarkJob?.cancel()
        bookmarkJob = viewModelScope.launch {
            _state.update { it.copy(bookmarkSaving = true, bookmarkError = null) }
            try {
                repository.ao3DeleteBookmark(bookmarkId)
                _state.update {
                    it.copy(
                        bookmarkSaving = false,
                        bookmarkId = null,
                        bookmark = null,
                        message = "Bookmark removed",
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(bookmarkSaving = false, bookmarkError = repository.formatError(err))
                }
            }
        }
    }

    fun clearBookmarkError() = _state.update { it.copy(bookmarkError = null) }

    fun loadComments(refresh: Boolean = false) {
        val id = _state.value.work?.ao3Id ?: return
        val chapterIdx = _state.value.progress?.chapterIdx ?: 1
        commentsJob?.cancel()
        commentsJob = viewModelScope.launch {
            _state.update { it.copy(commentsLoading = true, commentsError = null) }
            try {
                val resp = repository.ao3Comments(id, chapterIdx = chapterIdx, refresh = refresh)
                val parsed = withContext(Dispatchers.Default) {
                    resp.comments.map { c ->
                        Ao3CommentUi(
                            commentId = c.commentId,
                            parentId = c.parentId,
                            depth = c.depth,
                            author = c.author?.takeIf { it.isNotBlank() }
                                ?: c.authorLogin?.takeIf { it.isNotBlank() }
                                ?: "Anonymous",
                            authorLogin = c.authorLogin,
                            postedAt = c.postedAt,
                            bodyText = parseAo3SummaryText(c.bodyHtml).orEmpty(),
                        )
                    }
                }
                _state.update {
                    it.copy(
                        commentsLoading = false,
                        comments = parsed.toImmutableList(),
                        commentsLoaded = true,
                        commentsError = null,
                        commentsTotal = resp.total,
                        commentsHasMore = resp.hasMore,
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(commentsLoading = false, commentsError = repository.formatError(err))
                }
            }
        }
    }

    fun postComment(body: String, parentId: String? = null) {
        val id = _state.value.work?.ao3Id ?: return
        val text = body.trim()
        if (text.isEmpty()) return
        commentPostJob?.cancel()
        commentPostJob = viewModelScope.launch {
            _state.update { it.copy(commentPosting = true) }
            try {
                repository.ao3PostComment(id, Ao3CommentRequest(body = text, parentId = parentId))
                _state.update {
                    it.copy(
                        commentPosting = false,
                        commentPostedVersion = it.commentPostedVersion + 1,
                        message = if (parentId != null) "Reply posted" else "Comment posted",
                    )
                }
                loadComments(refresh = true)
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(commentPosting = false, message = repository.formatError(err))
                }
            }
        }
    }

    fun deleteComment(comment: Ao3CommentUi) {
        commentDeleteJob?.cancel()
        commentDeleteJob = viewModelScope.launch {
            try {
                repository.ao3DeleteComment(comment.commentId, comment.authorLogin)
                _state.update { it.copy(message = "Comment deleted") }
                loadComments(refresh = true)
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun startTranslation() {
        val work = _state.value.work ?: return
        val id = work.ao3Id
        translationJob?.cancel()
        translationJob = viewModelScope.launch {
            val msg = runTranslationTrigger(
                repository = repository,
                translationMonitor = translationMonitor,
                title = work.title,
            ) { repository.translateAo3Work(id) }
            _state.update { it.copy(message = msg) }
        }
    }

    fun consumeMessage() = _state.update { it.copy(message = null) }
}
