package dev.luthesca.mobile.feature.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Article
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.PictureAsPdf
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import coil3.compose.AsyncImage
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.CollectionDto
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.PdfViewSupport
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.core.network.dto.isChapterRead
import dev.luthesca.mobile.core.network.dto.isWorkRead
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpandableDescription
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.ReadableWidthBox
import dev.luthesca.mobile.ui.components.TagChipRow
import dev.luthesca.mobile.ui.components.TranslatedReadSplitButton
import dev.luthesca.mobile.ui.components.runTranslationTrigger
import dev.luthesca.mobile.ui.theme.CoverThemedContent
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

@Immutable
data class WorkDetailUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val work: WorkSummaryDto? = null,
    val liked: Boolean = false,
    val collections: ImmutableList<CollectionDto> = persistentListOf(),
    val message: String? = null,
)

@HiltViewModel
class WorkDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val translationMonitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(WorkDetailUiState())
    val state: StateFlow<WorkDetailUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow
    val baseUrl: String get() = store.cachedUrl.orEmpty()

    private var loadJob: Job? = null
    private var progressJob: Job? = null
    private var translationJob: Job? = null
    private var likeJob: Job? = null
    private var bookmarkJob: Job? = null
    private var collectionJob: Job? = null

    init {
        viewModelScope.launch {
            translationMonitor.completedWorkIds.collect { finishedId ->
                val currentId = _state.value.work?.id
                if (currentId != null && finishedId == currentId) {
                    load(currentId, forceRefresh = true)
                }
            }
        }
    }

    fun load(workId: String, forceRefresh: Boolean = true) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(isLoading = it.work == null, error = null) }
            try {
                val workDef = async { repository.workDetail(workId, forceRefresh = forceRefresh) }
                val likeDef = async { runCatching { repository.likeStatus(workId) }.getOrDefault(false) }
                val colsDef = async { runCatching { repository.collections() }.getOrDefault(emptyList()) }
                _state.update {
                    it.copy(
                        isLoading = false,
                        work = workDef.await(),
                        liked = likeDef.await(),
                        collections = colsDef.await().toImmutableList(),
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun toggleLike() {
        val work = _state.value.work ?: return
        val next = !_state.value.liked
        likeJob?.cancel()
        likeJob = viewModelScope.launch {
            try {
                val res = repository.setLiked(work.id, next)
                _state.update { it.copy(liked = res) }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun addBookmark() {
        val work = _state.value.work ?: return
        val prog = work.progress
        bookmarkJob?.cancel()
        bookmarkJob = viewModelScope.launch {
            try {
                repository.createBookmark(
                    CreateBookmarkRequest(
                        workId = work.id,
                        chapterIdx = prog?.chapterIdx ?: 1,
                        pageIdx = prog?.pageIdx ?: 0,
                        blockIdx = prog?.blockIdx ?: 0,
                        charOffset = prog?.charOffset ?: 0,
                        label = work.title.take(120),
                    ),
                )
                _state.update { it.copy(message = "Bookmark saved") }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun addToCollection(collectionId: String) {
        val work = _state.value.work ?: return
        collectionJob?.cancel()
        collectionJob = viewModelScope.launch {
            try {
                val detail = repository.collectionDetail(collectionId)
                val existingKeys = detail.items.map { it.collectionItemKey }
                if (work.id in existingKeys) {
                    _state.update { it.copy(message = "Already in collection") }
                } else {
                    val updatedIds = (existingKeys + work.id).distinct()
                    repository.updateCollection(collectionId, items = updatedIds)
                    _state.update { it.copy(message = "Added to collection") }
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun markCompleted() {
        val work = _state.value.work ?: return
        runProgressWrite("Marked completed") { repository.markWorkRead(work) }
    }

    /**
     * Bulk "mark read up to chapter": delegates to the shared repository boundary helper, which
     * marks every chapter up to and including [chapterIdx] read and completes the work only when
     * the boundary is the final chapter (matching Web's `setChapterReadBoundary`).
     */
    fun markReadUpTo(chapterIdx: Int) {
        val work = _state.value.work ?: return
        runProgressWrite("Marked read up to chapter ${chapterIdx.coerceAtLeast(1)}") {
            repository.setChapterReadBoundary(
                work = work,
                chapters = work.chapters,
                targetIdx = chapterIdx.coerceAtLeast(1),
                markRead = true,
            )
        }
    }

    fun clearProgress() {
        val work = _state.value.work ?: return
        runProgressWrite("Progress cleared") { repository.markWorkUnread(work.id) }
    }

    private fun runProgressWrite(successMessage: String, action: suspend () -> Unit) {
        val work = _state.value.work ?: return
        progressJob?.cancel()
        progressJob = viewModelScope.launch {
            try {
                action()
                load(work.id)
                _state.update { it.copy(message = successMessage) }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun startTranslation() {
        val work = _state.value.work ?: return
        translationJob?.cancel()
        translationJob = viewModelScope.launch {
            val msg = runTranslationTrigger(
                repository = repository,
                translationMonitor = translationMonitor,
                title = work.title,
            ) { repository.translateLocalWork(work.id) }
            _state.update { it.copy(message = msg) }
        }
    }

    fun consumeMessage() {
        _state.update { it.copy(message = null) }
    }
}

@Composable
fun WorkDetailScreen(
    workId: String,
    onBack: () -> Unit,
    onOpenSeries: (String) -> Unit,
    onSearchTag: (String) -> Unit,
    onOpenMangaReader: (String, Int) -> Unit,
    onOpenNovelReader: (String, Int, Boolean) -> Unit,
    viewModel: WorkDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val snackbarHostState = remember { SnackbarHostState() }
    var showCollectionSheet by remember { mutableStateOf(false) }

    LaunchedEffect(workId) {
        viewModel.load(workId)
    }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    CoverThemedContent(
        uiPrefs = uiPrefs,
        coverSeed = state.work?.seedColor(),
    ) {
        Scaffold(
            snackbarHost = { SnackbarHost(snackbarHostState) },
            topBar = {
                TopAppBar(
                    title = {
                        Text(
                            text = state.work?.title ?: "Work",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    navigationIcon = {
                        IconButton(onClick = onBack) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
                        }
                    },
                )
            },
        ) { innerPadding ->
            when {
                state.isLoading -> ExpressiveLoadingState(modifier = Modifier.padding(innerPadding))
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.load(workId) },
                    modifier = Modifier.padding(innerPadding),
                )

                state.work != null -> {
                    val work = state.work!!
                    val progress = work.progress
                    val completed = isWorkRead(work)
                    val currentChapter = progress?.chapterIdx ?: 0
                    // PDF works support both fixed pages and reflowable text (synthetic 15-page
                    // `Pages X–Y` chapters); the read actions below offer an explicit choice.
                    val isPdf = PdfViewSupport.isPdf(work)

                    ReadableWidthBox(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    ) { contentModifier ->
                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                            modifier = contentModifier,
                        ) {
                            item(key = "hero", contentType = "hero") {
                                Surface(
                                    color = MaterialTheme.colorScheme.surfaceContainerLow,
                                    shape = MaterialTheme.shapes.large,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(16.dp),
                                        modifier = Modifier.padding(12.dp),
                                    ) {
                                        AsyncImage(
                                            model = work.resolveCoverUrl(viewModel.baseUrl, full = true),
                                            contentDescription = null,
                                            contentScale = ContentScale.Crop,
                                            modifier = Modifier
                                                .width(124.dp)
                                                .aspectRatio(2f / 3f)
                                                .clip(MaterialTheme.shapes.medium),
                                        )
                                        Column(
                                            verticalArrangement = Arrangement.spacedBy(6.dp),
                                            modifier = Modifier.weight(1f),
                                        ) {
                                            val tr = work.translation
                                            val displayTitle = tr?.title?.takeIf { it.isNotBlank() } ?: work.title
                                            Text(displayTitle, style = MaterialTheme.typography.headlineSmall)
                                            if (tr?.title != null && tr.title != work.title) {
                                                Text(
                                                    text = work.title,
                                                    style = MaterialTheme.typography.labelMedium,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                            }
                                            if (tr?.hasTranslation == true) {
                                                Text(
                                                    text = "Translated (${tr.targetLang.uppercase()}) • ${tr.translatedChapters.size} ch.",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.tertiary,
                                                )
                                            }
                                            if (!work.author.isNullOrBlank()) {
                                                Text(
                                                    text = work.author,
                                                    style = MaterialTheme.typography.titleSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                            }
                                            if (!work.seriesId.isNullOrBlank() && !work.seriesTitle.isNullOrBlank()) {
                                                TextButton(
                                                    onClick = { onOpenSeries(work.seriesId) },
                                                    contentPadding = PaddingValues(0.dp),
                                                ) {
                                                    Text("Series: ${work.seriesTitle}")
                                                }
                                            }
                                            Text(
                                                text = buildString {
                                                    append(work.mediaType.uppercase())
                                                    if (work.format.isNotBlank()) append(" • ${work.format.uppercase()}")
                                                    if (work.pageCount > 0) append(" • ${work.pageCount} pages")
                                                    if (work.chapterCount > 0) append(" • ${work.chapterCount} ch.")
                                                },
                                                style = MaterialTheme.typography.labelMedium,
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                            progress?.let { prog ->
                                                Spacer(Modifier.height(4.dp))
                                                LinearProgressIndicator(
                                                    progress = { prog.displayFraction },
                                                    modifier = Modifier.fillMaxWidth(),
                                                )
                                                Text(
                                                    text = if (prog.completed) {
                                                        "Completed"
                                                    } else {
                                                        "${(prog.displayFraction * 100).toInt()}% read"
                                                    },
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                            }
                                        }
                                    }
                                }
                            }

                            item(key = "primary-actions", contentType = "actions") {
                                Column(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        if (isPdf) {
                                            // PDF read actions: fixed pages is the primary action (keeps
                                            // the current mobile default); resuming maps text-view
                                            // progress onto its `Pages X–Y` group via PdfViewSupport.
                                            Button(
                                                onClick = {
                                                    onOpenMangaReader(work.id, PdfViewSupport.initialPageFor(work))
                                                },
                                                modifier = Modifier.weight(1f),
                                            ) {
                                                Icon(Icons.Rounded.PictureAsPdf, contentDescription = null)
                                                Spacer(Modifier.width(8.dp))
                                                Text("Read pages")
                                            }
                                        } else {
                                            val tr = work.translation
                                            val isTranslated = !work.isFixedPage && tr?.hasTranslation == true
                                            TranslatedReadSplitButton(
                                                label = if (work.progress != null) "Continue" else "Start reading",
                                                isTranslated = isTranslated,
                                                targetLang = tr?.targetLang,
                                                onReadPrimary = {
                                                    if (work.isFixedPage) {
                                                        onOpenMangaReader(work.id, work.progress?.pageIdx ?: 0)
                                                    } else {
                                                        onOpenNovelReader(work.id, work.progress?.chapterIdx ?: 1, false)
                                                    }
                                                },
                                                onReadOriginal = {
                                                    onOpenNovelReader(work.id, work.progress?.chapterIdx ?: 1, true)
                                                },
                                                modifier = Modifier.weight(1f),
                                            )
                                        }
                                        FilledTonalIconButton(onClick = viewModel::toggleLike) {
                                            Icon(
                                                imageVector = if (state.liked) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder,
                                                contentDescription = if (state.liked) "Unlike" else "Like",
                                            )
                                        }
                                        FilledTonalIconButton(onClick = viewModel::addBookmark) {
                                            Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark")
                                        }
                                        FilledTonalIconButton(onClick = { showCollectionSheet = true }) {
                                            Icon(Icons.Rounded.CollectionsBookmark, contentDescription = "Add to collection")
                                        }
                                    }
                                    if (isPdf) {
                                        // Secondary tonal action: read the PDF as reflowed text
                                        // (translated when a local translation exists; the Novel
                                        // settings sheet can switch between Translated/Original).
                                        FilledTonalButton(
                                            onClick = {
                                                onOpenNovelReader(
                                                    work.id,
                                                    PdfViewSupport.initialChapterFor(work),
                                                    false,
                                                )
                                            },
                                            modifier = Modifier.fillMaxWidth(),
                                        ) {
                                            Icon(Icons.AutoMirrored.Rounded.Article, contentDescription = null)
                                            Spacer(Modifier.width(8.dp))
                                            Text("Read as text")
                                        }
                                    }
                                }
                            }

                            item(key = "read-actions", contentType = "actions") {
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    if (work.isTranslatable) {
                                        AssistChip(
                                            onClick = viewModel::startTranslation,
                                            leadingIcon = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                                            label = { Text("Translate") },
                                        )
                                    }
                                    if (!completed) {
                                        AssistChip(
                                            onClick = viewModel::markCompleted,
                                            leadingIcon = { Icon(Icons.Rounded.DoneAll, contentDescription = null) },
                                            label = { Text("Mark all read") },
                                        )
                                    }
                                    if (progress != null) {
                                        AssistChip(
                                            onClick = viewModel::clearProgress,
                                            leadingIcon = { Icon(Icons.Rounded.RestartAlt, contentDescription = null) },
                                            label = { Text(if (completed) "Mark unread" else "Clear progress") },
                                        )
                                    }
                                }
                            }

                            val displaySummary = work.translation?.plainSummary ?: work.summary
                            if (!displaySummary.isNullOrBlank()) {
                                item(key = "summary", contentType = "summary") {
                                    ExpandableDescription(text = displaySummary)
                                }
                            }

                            if (work.tags.isNotEmpty()) {
                                item(key = "tags", contentType = "tags") {
                                    TagChipRow(
                                        tags = work.tags,
                                        onTagClick = { tag ->
                                            val query = if (' ' in tag) "@\"$tag\"" else "@$tag"
                                            onSearchTag(query)
                                        },
                                    )
                                }
                            }

                            if (work.chapters.isNotEmpty()) {
                                item(key = "chapters-header", contentType = "header") {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(
                                            text = "Chapters (${work.chapters.size})",
                                            style = MaterialTheme.typography.titleLarge,
                                        )
                                        Text(
                                            text = "Tap ✓ to mark up to a chapter",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                }
                                items(
                                    items = work.chapters,
                                    key = { it.idx },
                                    contentType = { "chapter-row" },
                                ) { chapter ->
                                    val isRead = isChapterRead(progress, chapter)
                                    val isCurrent = !isRead && progress != null && chapter.idx == currentChapter
                                    val meta = when {
                                        chapter.wordCount > 0 -> "${chapter.wordCount} words"
                                        chapter.pageCount > 0 -> "${chapter.pageCount} pages"
                                        else -> "Chapter ${chapter.idx}"
                                    }
                                    ListItem(
                                        headlineContent = { Text(chapter.displayTitle) },
                                        supportingContent = {
                                            Text(
                                                when {
                                                    isRead -> "$meta • Read"
                                                    isCurrent -> "$meta • In progress"
                                                    else -> meta
                                                },
                                            )
                                        },
                                        leadingContent = when {
                                            isRead -> {
                                                {
                                                    Icon(
                                                        imageVector = Icons.Rounded.CheckCircle,
                                                        contentDescription = "Read",
                                                        tint = MaterialTheme.colorScheme.primary,
                                                    )
                                                }
                                            }

                                            isCurrent -> {
                                                {
                                                    Icon(
                                                        imageVector = Icons.Rounded.PlayArrow,
                                                        contentDescription = "In progress",
                                                        tint = MaterialTheme.colorScheme.tertiary,
                                                    )
                                                }
                                            }

                                            else -> null
                                        },
                                        trailingContent = {
                                            IconButton(
                                                enabled = !isRead,
                                                onClick = { viewModel.markReadUpTo(chapter.idx) },
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Rounded.DoneAll,
                                                    contentDescription = "Mark read up to chapter ${chapter.idx}",
                                                    tint = if (isRead) {
                                                        MaterialTheme.colorScheme.outlineVariant
                                                    } else {
                                                        MaterialTheme.colorScheme.onSurfaceVariant
                                                    },
                                                )
                                            }
                                        },
                                        modifier = Modifier.clickable(role = Role.Button) {
                                            if (isPdf) {
                                                // PDF chapters (when present) are reflowable text chapters.
                                                onOpenNovelReader(work.id, chapter.idx, false)
                                            } else if (work.isFixedPage) {
                                                onOpenMangaReader(work.id, 0)
                                            } else {
                                                onOpenNovelReader(work.id, chapter.idx, false)
                                            }
                                        },
                                    )
                                    HorizontalDivider()
                                }
                            }
                        }
                    }
                }
            }
        }

        if (showCollectionSheet) {
            ModalBottomSheet(onDismissRequest = { showCollectionSheet = false }) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .navigationBarsPadding()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Add to collection", style = MaterialTheme.typography.titleLarge)
                    if (state.collections.isEmpty()) {
                        Box(Modifier.padding(vertical = 24.dp)) {
                            Text(
                                "No collections yet. Create one in More → Collections.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    } else {
                        state.collections.forEach { col ->
                            ListItem(
                                headlineContent = { Text(col.name) },
                                supportingContent = { Text("${col.itemCount} items") },
                                modifier = Modifier.clickable(role = Role.Button) {
                                    viewModel.addToCollection(col.id)
                                    showCollectionSheet = false
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}
