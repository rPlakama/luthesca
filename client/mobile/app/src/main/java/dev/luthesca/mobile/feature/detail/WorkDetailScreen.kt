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
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import coil3.compose.AsyncImage
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.CollectionDto
import dev.luthesca.mobile.core.network.dto.CreateBookmarkRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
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
) : ViewModel() {

    private val _state = MutableStateFlow(WorkDetailUiState())
    val state: StateFlow<WorkDetailUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow
    val baseUrl: String get() = store.cachedUrl.orEmpty()

    fun load(workId: String) {
        viewModelScope.launch {
            _state.update { it.copy(isLoading = true, error = null) }
            runCatching {
                val workDef = async { repository.workDetail(workId) }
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
                val updatedIds = (detail.items.map { it.id } + work.id).distinct()
                repository.updateCollection(collectionId, items = updatedIds)
            }.onSuccess {
                _state.update { it.copy(message = "Added to collection") }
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
    onOpenNovelReader: (String, Int) -> Unit,
    viewModel: WorkDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsState(initial = AppUiPrefs())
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

    val coverSeed = if (uiPrefs.coverDerivedColor) state.work?.seedColor() else null

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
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
                            val bgColor = MaterialTheme.colorScheme.background
                            Box(modifier = Modifier.fillMaxWidth()) {
                                // Mihon-inspired blurred cover atmospheric backdrop
                                AsyncImage(
                                    model = work.resolveCoverUrl(viewModel.baseUrl, full = false),
                                    contentDescription = null,
                                    contentScale = ContentScale.Crop,
                                    modifier = Modifier
                                        .matchParentSize()
                                        .clip(MaterialTheme.shapes.large)
                                        .blur(18.dp)
                                        .alpha(0.22f),
                                )
                                Box(
                                    modifier = Modifier
                                        .matchParentSize()
                                        .drawWithCache {
                                            val fade = Brush.verticalGradient(
                                                colors = listOf(Color.Transparent, bgColor),
                                            )
                                            onDrawBehind { drawRect(fade) }
                                        },
                                )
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
                                        Text(work.title, style = MaterialTheme.typography.headlineSmall)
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
                                Button(
                                    onClick = {
                                        if (work.isFixedPage) {
                                            onOpenMangaReader(work.id, work.progress?.pageIdx ?: 0)
                                        } else {
                                            onOpenNovelReader(work.id, work.progress?.chapterIdx ?: 1)
                                        }
                                    },
                                    modifier = Modifier
                                        .weight(1f)
                                        .height(50.dp),
                                ) {
                                    Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                                    Spacer(Modifier.width(6.dp))
                                    Text(if (work.progress != null) "Continue" else "Start reading")
                                }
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

                        item {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                AssistChip(
                                    onClick = viewModel::markCompleted,
                                    leadingIcon = { Icon(Icons.Rounded.DoneAll, contentDescription = null) },
                                    label = { Text("Mark read") },
                                )
                                if (work.progress != null) {
                                    AssistChip(
                                        onClick = viewModel::clearProgress,
                                        leadingIcon = { Icon(Icons.Rounded.RestartAlt, contentDescription = null) },
                                        label = { Text("Mark unread") },
                                    )
                                }
                            }
                        }

                        if (!work.summary.isNullOrBlank()) {
                            item {
                                Card(
                                    colors = CardDefaults.cardColors(
                                        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                                    ),
                                ) {
                                    Text(
                                        text = work.summary,
                                        style = MaterialTheme.typography.bodyMedium,
                                        modifier = Modifier.padding(14.dp),
                                    )
                                }
                            }
                        }

                        if (work.tags.isNotEmpty()) {
                            item {
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    work.tags.forEach { tag ->
                                        AssistChip(
                                            onClick = {
                                                val query = if (' ' in tag) "@\"$tag\"" else "@$tag"
                                                onSearchTag(query)
                                            },
                                            label = { Text(tag) },
                                        )
                                    }
                                }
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
                                            onOpenNovelReader(work.id, chapter.idx)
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
