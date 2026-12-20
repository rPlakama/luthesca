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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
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
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.core.network.dto.CollectionDto
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpandableDescription
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.TagChipRow
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

data class WorkDetailUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val work: WorkSummaryDto? = null,
    val liked: Boolean = false,
    val collections: List<CollectionDto> = emptyList(),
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
        viewModelScope.launch {
            _state.update { it.copy(isLoading = it.work == null, error = null) }
            runCatching {
                val workDef = async { repository.workDetail(workId, forceRefresh = forceRefresh) }
                val likeDef = async { runCatching { repository.likeStatus(workId) }.getOrDefault(false) }
                val colsDef = async { runCatching { repository.collections() }.getOrDefault(emptyList()) }
                _state.update {
                    it.copy(
                        isLoading = false,
                        work = workDef.await(),
                        liked = likeDef.await(),
                        collections = colsDef.await(),
                    )
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun toggleLike() {
        val work = _state.value.work ?: return
        val next = !_state.value.liked
        viewModelScope.launch {
            runCatching { repository.setLiked(work.id, next) }
                .onSuccess { res -> _state.update { it.copy(liked = res) } }
                .onFailure { err -> _state.update { it.copy(message = repository.formatError(err)) } }
        }
    }

    fun addBookmark() {
        val work = _state.value.work ?: return
        val prog = work.progress
        viewModelScope.launch {
            runCatching {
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
            }.onSuccess {
                _state.update { it.copy(message = "Bookmark saved") }
            }.onFailure { err ->
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun addToCollection(collectionId: String) {
        val work = _state.value.work ?: return
        viewModelScope.launch {
            runCatching {
                val detail = repository.collectionDetail(collectionId)
                val existingKeys = detail.items.map { it.collectionItemKey }
                if (work.id in existingKeys) {
                    return@runCatching false
                }
                val updatedIds = (existingKeys + work.id).distinct()
                repository.updateCollection(collectionId, items = updatedIds)
                true
            }.onSuccess { added ->
                _state.update {
                    it.copy(message = if (added) "Added to collection" else "Already in collection")
                }
            }.onFailure { err ->
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun markCompleted() {
        val work = _state.value.work ?: return
        viewModelScope.launch {
            runCatching {
                repository.upsertProgress(
                    work.id,
                    ProgressUpdateRequest(
                        chapterIdx = work.chapterCount.coerceAtLeast(1),
                        pageIdx = (work.pageCount - 1).coerceAtLeast(0),
                        pct = 1.0,
                        completed = true,
                        updatedAt = System.currentTimeMillis(),
                    ),
                )
            }.onSuccess {
                load(work.id)
                _state.update { it.copy(message = "Marked completed") }
            }.onFailure { err ->
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun clearProgress() {
        val work = _state.value.work ?: return
        viewModelScope.launch {
            runCatching { repository.clearProgress(work.id) }
                .onSuccess {
                    load(work.id)
                    _state.update { it.copy(message = "Progress cleared") }
                }
                .onFailure { err ->
                    _state.update { it.copy(message = repository.formatError(err)) }
                }
        }
    }

    fun startTranslation() {
        val work = _state.value.work ?: return
        viewModelScope.launch {
            runCatching { repository.translateLocalWork(work.id) }
                .onSuccess {
                    translationMonitor.trackStarted(work.title)
                    _state.update { it.copy(message = "Translation started") }
                }
                .onFailure { err -> _state.update { it.copy(message = repository.formatError(err)) } }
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

    val coverSeed = uiPrefs.effectiveSeedColor(state.work?.seedColor())

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        amoledDark = uiPrefs.amoledDark,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = coverSeed,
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
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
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
                                        contentDescription = work.title,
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
                                        work.progress?.let { prog ->
                                            Spacer(Modifier.height(4.dp))
                                            LinearProgressIndicator(
                                                progress = { prog.displayFraction },
                                                modifier = Modifier.fillMaxWidth(),
                                            )
                                            Text(
                                                text = if (prog.completed) "Completed" else "${(prog.displayFraction * 100).toInt()}% read",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        item {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                val tr = work.translation
                                val isTranslated = !work.isFixedPage && tr?.hasTranslation == true
                                dev.luthesca.mobile.ui.components.TranslatedReadSplitButton(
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
                                FilledTonalIconButton(onClick = viewModel::toggleLike) {
                                    Icon(
                                        imageVector = if (state.liked) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder,
                                        contentDescription = "Like",
                                    )
                                }
                                FilledTonalIconButton(onClick = viewModel::addBookmark) {
                                    Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark")
                                }
                                FilledTonalIconButton(onClick = { showCollectionSheet = true }) {
                                    Icon(Icons.Rounded.CollectionsBookmark, contentDescription = "Add to collection")
                                }
                            }
                        }

                        item(key = "read-actions", contentType = "actions") {
                            val isCompleted = work.progress?.completed == true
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
                                if (!isCompleted) {
                                    AssistChip(
                                        onClick = viewModel::markCompleted,
                                        leadingIcon = { Icon(Icons.Rounded.DoneAll, contentDescription = null) },
                                        label = { Text("Mark read") },
                                    )
                                }
                                if (work.progress != null) {
                                    AssistChip(
                                        onClick = viewModel::clearProgress,
                                        leadingIcon = { Icon(Icons.Rounded.RestartAlt, contentDescription = null) },
                                        label = { Text(if (isCompleted) "Mark unread" else "Clear progress") },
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
                            item {
                                Text(
                                    text = "Chapters (${work.chapters.size})",
                                    style = MaterialTheme.typography.titleLarge,
                                )
                            }
                            items(work.chapters, key = { it.idx }) { chapter ->
                                ListItem(
                                    headlineContent = { Text(chapter.displayTitle) },
                                    supportingContent = {
                                        val meta = when {
                                            chapter.wordCount > 0 -> "${chapter.wordCount} words"
                                            chapter.pageCount > 0 -> "${chapter.pageCount} pages"
                                            else -> "Chapter ${chapter.idx}"
                                        }
                                        Text(meta)
                                    },
                                    modifier = Modifier.clickable {
                                        if (work.isFixedPage) {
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

        if (showCollectionSheet) {
            ModalBottomSheet(onDismissRequest = { showCollectionSheet = false }) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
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
                                modifier = Modifier.clickable {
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
