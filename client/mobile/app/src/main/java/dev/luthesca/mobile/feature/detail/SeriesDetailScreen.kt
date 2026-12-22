package dev.luthesca.mobile.feature.detail

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.DownloadDone
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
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
import dev.luthesca.mobile.core.download.WorkDownloadManager
import dev.luthesca.mobile.core.download.WorkDownloadState
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.SeriesDetailResponse
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.core.network.dto.isWorkRead
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpandableDescription
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.ReadableWidthBox
import dev.luthesca.mobile.ui.components.TagChipRow
import dev.luthesca.mobile.ui.components.runTranslationTrigger
import dev.luthesca.mobile.ui.theme.CoverThemedContent
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

@Immutable
data class SeriesDetailUiState(
    val isLoading: Boolean = true,
    val isLoadingMore: Boolean = false,
    val error: String? = null,
    val detail: SeriesDetailResponse? = null,
    val items: ImmutableList<WorkSummaryDto> = persistentListOf(),
    val nextCursor: String? = null,
    val message: String? = null,
)

@HiltViewModel
class SeriesDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val downloadManager: WorkDownloadManager,
    private val translationMonitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(SeriesDetailUiState())
    val state: StateFlow<SeriesDetailUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow
    val downloadsFlow = downloadManager.downloads
    val baseUrl: String get() = store.cachedUrl.orEmpty()

    private var loadJob: Job? = null
    private var loadMoreJob: Job? = null
    private var bulkJob: Job? = null
    private var translationJob: Job? = null

    fun load(seriesId: String, forceRefresh: Boolean = false, announceRefresh: Boolean = false) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(isLoading = !forceRefresh || it.detail == null, error = null) }
            try {
                val res = repository.seriesDetail(seriesId, forceRefresh = forceRefresh)
                val items = res.effectiveItems
                downloadManager.refreshDownloadedState(items.map { it.effectiveId })
                _state.update {
                    it.copy(
                        isLoading = false,
                        detail = res,
                        items = items.toImmutableList(),
                        nextCursor = res.nextCursor,
                        message = if (announceRefresh) "Refreshed" else it.message,
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun refresh(seriesId: String) = load(seriesId, forceRefresh = true, announceRefresh = true)

    fun loadMore(seriesId: String) {
        val cursor = _state.value.nextCursor ?: return
        if (_state.value.isLoadingMore) return
        loadMoreJob?.cancel()
        loadMoreJob = viewModelScope.launch {
            _state.update { it.copy(isLoadingMore = true) }
            try {
                val res = repository.seriesDetail(seriesId, cursor = cursor)
                val merged = (_state.value.items + res.effectiveItems).distinctBy { it.effectiveId }
                downloadManager.refreshDownloadedState(res.effectiveItems.map { it.effectiveId })
                _state.update {
                    it.copy(
                        isLoadingMore = false,
                        items = merged.toImmutableList(),
                        nextCursor = res.nextCursor,
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(isLoadingMore = false, message = repository.formatError(err))
                }
            }
        }
    }

    fun onDownloadWorkClick(work: WorkSummaryDto) {
        val workId = work.effectiveId
        when (downloadManager.downloads.value[workId]) {
            is WorkDownloadState.Queued, is WorkDownloadState.Downloading -> {
                downloadManager.cancelDownload(workId)
                _state.update { it.copy(message = "Cancelled download") }
            }

            is WorkDownloadState.Downloaded -> {
                downloadManager.deleteDownload(workId)
                _state.update { it.copy(message = "Removed offline copy") }
            }

            else -> {
                downloadManager.downloadWork(work)
                _state.update { it.copy(message = "Downloading ${work.title}") }
            }
        }
    }

    fun downloadAll() {
        val items = _state.value.items
        if (items.isEmpty()) return
        downloadManager.downloadSeriesWorks(items)
        _state.update { it.copy(message = "Queued ${items.size} entries for download") }
    }

    fun translateWork(work: WorkSummaryDto) {
        translationJob?.cancel()
        translationJob = viewModelScope.launch {
            val msg = runTranslationTrigger(
                repository = repository,
                translationMonitor = translationMonitor,
                title = work.title,
                successMessage = "Translation started for ${work.title}",
            ) { repository.translateLocalWork(work.effectiveId) }
            _state.update { it.copy(message = msg) }
        }
    }

    /**
     * Bulk "mark up to here": marks every entry up to and including [target] as completed.
     * Local works get a completed progress write at their final chapter/page; AO3-backed entries
     * use the AO3 progress endpoint (pct = 1.0). Entries that are already completed are skipped.
     */
    fun markReadUpTo(seriesId: String, target: WorkSummaryDto) {
        val items = _state.value.items
        val targetIndex = items.indexOfFirst { it.effectiveId == target.effectiveId }
        if (targetIndex < 0) return
        val pending = items.take(targetIndex + 1).filterNot { isWorkRead(it) }
        if (pending.isEmpty()) {
            _state.update { it.copy(message = "Entries up to ${target.title} are already read") }
            return
        }
        bulkJob?.cancel()
        bulkJob = viewModelScope.launch {
            try {
                var marked = 0
                for (work in pending) {
                    val ao3Id = work.resolvedAo3WorkId
                    if (work.isAo3Item && ao3Id != null) {
                        val totalChapters = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                        repository.ao3UpsertProgress(
                            ao3Id,
                            Ao3ProgressUpdateRequest(
                                chapterIdx = totalChapters,
                                pct = 1.0,
                            ),
                        )
                    } else {
                        // Shared read-marker helper handles fixed-page vs text completion payloads.
                        repository.markWorkRead(work)
                    }
                    marked++
                }
                _state.update { it.copy(message = "Marked $marked ${if (marked == 1) "entry" else "entries"} read") }
                load(seriesId, forceRefresh = true)
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(message = repository.formatError(err)) }
            }
        }
    }

    fun consumeMessage() = _state.update { it.copy(message = null) }
}

@Composable
fun SeriesDetailScreen(
    seriesId: String,
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    onResumeWork: (WorkSummaryDto) -> Unit,
    onSearchTag: (String) -> Unit = {},
    viewModel: SeriesDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val downloads by viewModel.downloadsFlow.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(seriesId) {
        viewModel.load(seriesId)
    }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    CoverThemedContent(
        uiPrefs = uiPrefs,
        coverSeed = state.detail?.series?.seedColor(),
    ) {
        Scaffold(
            snackbarHost = { SnackbarHost(snackbarHostState) },
            topBar = {
                TopAppBar(
                    title = {
                        Text(
                            text = state.detail?.series?.title ?: "Series",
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
                        IconButton(onClick = { viewModel.downloadAll() }) {
                            Icon(Icons.Rounded.Download, contentDescription = "Download all entries")
                        }
                        IconButton(onClick = { viewModel.refresh(seriesId) }) {
                            Icon(Icons.Rounded.Refresh, contentDescription = "Refresh")
                        }
                    },
                )
            },
        ) { innerPadding ->
            when {
                state.isLoading -> ExpressiveLoadingState(modifier = Modifier.padding(innerPadding))
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.load(seriesId) },
                    modifier = Modifier.padding(innerPadding),
                )

                state.detail != null -> {
                    val detail = state.detail!!
                    val series = detail.series
                    val downloadedCount = remember(state.items, downloads) {
                        state.items.count { downloads[it.effectiveId] is WorkDownloadState.Downloaded }
                    }

                    ReadableWidthBox(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    ) { contentModifier ->
                        LazyColumn(
                            contentPadding = PaddingValues(bottom = 32.dp),
                            modifier = contentModifier,
                        ) {
                            // Mihon-inspired Series Info Header
                            item(key = "hero", contentType = "hero") {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                                    verticalAlignment = Alignment.Top,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp, vertical = 12.dp),
                                ) {
                                    AsyncImage(
                                        model = series.resolveCoverUrl(viewModel.baseUrl, full = true),
                                        contentDescription = null,
                                        contentScale = ContentScale.Crop,
                                        modifier = Modifier
                                            .width(108.dp)
                                            .aspectRatio(2f / 3f)
                                            .clip(MaterialTheme.shapes.medium),
                                    )
                                    Column(
                                        verticalArrangement = Arrangement.spacedBy(6.dp),
                                        modifier = Modifier.weight(1f),
                                    ) {
                                        Text(
                                            text = series.title,
                                            style = MaterialTheme.typography.titleLarge,
                                            maxLines = 3,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (!series.author.isNullOrBlank()) {
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Rounded.Person,
                                                    contentDescription = null,
                                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    modifier = Modifier.size(16.dp),
                                                )
                                                Text(
                                                    text = series.author,
                                                    style = MaterialTheme.typography.bodyMedium,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    maxLines = 2,
                                                    overflow = TextOverflow.Ellipsis,
                                                )
                                            }
                                        }
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.Schedule,
                                                contentDescription = null,
                                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                                modifier = Modifier.size(15.dp),
                                            )
                                            Text(
                                                text = listOfNotNull(
                                                    series.status?.takeIf { it.isNotBlank() },
                                                    series.releaseYear?.toString(),
                                                    "${series.workCount} entries",
                                                ).joinToString(" • "),
                                                style = MaterialTheme.typography.labelMedium,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        if (series.mediaTypes.isNotEmpty()) {
                                            Text(
                                                text = series.mediaTypes.joinToString(" • ").uppercase(),
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                        }
                                    }
                                }
                            }

                            // Primary Action Bar (Continue / Start + Download All + Translate chip)
                            item(key = "actions", contentType = "actions") {
                                val continueTarget = detail.continueWork ?: state.items.firstOrNull()
                                Column(
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp, vertical = 8.dp),
                                ) {
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        if (continueTarget != null) {
                                            Button(
                                                onClick = { onResumeWork(continueTarget) },
                                                modifier = Modifier
                                                    .weight(1f)
                                                    .height(48.dp),
                                            ) {
                                                Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                                                Spacer(Modifier.width(6.dp))
                                                Text(if (detail.continueWork != null) "Continue" else "Start reading")
                                            }
                                        }
                                        FilledTonalIconButton(
                                            onClick = viewModel::downloadAll,
                                            modifier = Modifier.size(48.dp),
                                        ) {
                                            Icon(
                                                imageVector = if (downloadedCount == state.items.size && state.items.isNotEmpty()) {
                                                    Icons.Rounded.DownloadDone
                                                } else {
                                                    Icons.Rounded.Download
                                                },
                                                contentDescription = "Download all entries",
                                            )
                                        }
                                    }
                                    if (continueTarget != null && continueTarget.isTranslatable) {
                                        AssistChip(
                                            onClick = { viewModel.translateWork(continueTarget) },
                                            leadingIcon = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                                            label = { Text("Translate") },
                                        )
                                    }
                                }
                            }

                            // Expandable Summary + Material 3 Tag Chips
                            if (!series.summary.isNullOrBlank() || series.tags.isNotEmpty()) {
                                item(key = "description-tags", contentType = "description-tags") {
                                    Column(
                                        verticalArrangement = Arrangement.spacedBy(12.dp),
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .animateContentSize()
                                            .padding(horizontal = 16.dp, vertical = 8.dp),
                                    ) {
                                        if (!series.summary.isNullOrBlank()) {
                                            ExpandableDescription(text = series.summary)
                                        }

                                        if (series.tags.isNotEmpty()) {
                                            TagChipRow(
                                                tags = series.tags,
                                                onTagClick = { tag ->
                                                    val query = if (' ' in tag) "@\"$tag\"" else "@$tag"
                                                    onSearchTag(query)
                                                },
                                            )
                                        }
                                    }
                                }
                            }

                            // Chapter / Entry List Header
                            item(key = "entries-header", contentType = "header") {
                                Row(
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp, vertical = 12.dp),
                                ) {
                                    Text(
                                        text = "${series.workCount.coerceAtLeast(state.items.size)} entries",
                                        style = MaterialTheme.typography.titleMedium,
                                    )
                                    if (downloadedCount > 0) {
                                        Text(
                                            text = "$downloadedCount downloaded",
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.primary,
                                        )
                                    }
                                }
                                HorizontalDivider()
                            }

                            // Series Entry Rows with read indicators, bulk mark-up-to-here, and download button
                            items(
                                items = state.items,
                                key = { it.effectiveId },
                                contentType = { "series-entry" },
                            ) { work ->
                                val isCompleted = isWorkRead(work)
                                val isInProgress = work.progress != null && !isCompleted
                                val dlState = downloads[work.effectiveId] ?: WorkDownloadState.Idle
                                val textColor = if (isCompleted) {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                } else {
                                    MaterialTheme.colorScheme.onSurface
                                }
                                val subColor = if (isCompleted) {
                                    MaterialTheme.colorScheme.outline
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                }

                                ListItem(
                                    headlineContent = {
                                        Text(
                                            text = work.title,
                                            color = textColor,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    },
                                    supportingContent = {
                                        val progressLabel = when {
                                            isCompleted -> "Read"
                                            work.progress != null -> {
                                                val pct = (work.progress.displayFraction * 100).toInt()
                                                if (pct > 0) "$pct% read" else "In progress"
                                            }

                                            else -> null
                                        }
                                        val chapterLabel = if (work.chapterCount > 1 && isInProgress) {
                                            "Ch. ${work.progress.chapterIdx}/${work.chapterCount}"
                                        } else {
                                            null
                                        }
                                        val meta = listOfNotNull(
                                            work.format.takeIf { it.isNotBlank() }?.uppercase(),
                                            if (work.pageCount > 0) "${work.pageCount}p" else null,
                                            if (work.chapterCount > 0) "${work.chapterCount} ch" else null,
                                            chapterLabel,
                                            progressLabel,
                                        ).joinToString(" • ")
                                        if (meta.isNotBlank()) {
                                            Text(
                                                text = meta,
                                                color = subColor,
                                                style = MaterialTheme.typography.bodySmall,
                                            )
                                        }
                                    },
                                    leadingContent = when {
                                        isCompleted -> {
                                            {
                                                Icon(
                                                    imageVector = Icons.Rounded.CheckCircle,
                                                    contentDescription = "Read",
                                                    tint = MaterialTheme.colorScheme.primary,
                                                )
                                            }
                                        }

                                        isInProgress -> {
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
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            IconButton(
                                                enabled = !isCompleted,
                                                onClick = { viewModel.markReadUpTo(seriesId, work) },
                                                modifier = Modifier.size(48.dp),
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Rounded.DoneAll,
                                                    contentDescription = "Mark read up to ${work.title}",
                                                    tint = if (isCompleted) {
                                                        MaterialTheme.colorScheme.outlineVariant
                                                    } else {
                                                        MaterialTheme.colorScheme.onSurfaceVariant
                                                    },
                                                )
                                            }
                                            IconButton(
                                                onClick = { viewModel.onDownloadWorkClick(work) },
                                                modifier = Modifier.size(48.dp),
                                            ) {
                                                when (dlState) {
                                                    is WorkDownloadState.Queued -> {
                                                        CircularProgressIndicator(
                                                            strokeWidth = 2.dp,
                                                            modifier = Modifier.size(22.dp),
                                                        )
                                                    }

                                                    is WorkDownloadState.Downloading -> {
                                                        CircularProgressIndicator(
                                                            progress = { dlState.fraction },
                                                            strokeWidth = 2.5.dp,
                                                            modifier = Modifier.size(22.dp),
                                                        )
                                                    }

                                                    is WorkDownloadState.Downloaded -> {
                                                        Icon(
                                                            imageVector = Icons.Rounded.CheckCircle,
                                                            contentDescription = "Downloaded (tap to remove)",
                                                            tint = MaterialTheme.colorScheme.primary,
                                                        )
                                                    }

                                                    is WorkDownloadState.Error -> {
                                                        Icon(
                                                            imageVector = Icons.Rounded.ErrorOutline,
                                                            contentDescription = "Download failed (tap to retry)",
                                                            tint = MaterialTheme.colorScheme.error,
                                                        )
                                                    }

                                                    is WorkDownloadState.Idle -> {
                                                        Icon(
                                                            imageVector = Icons.Rounded.Download,
                                                            contentDescription = "Download entry",
                                                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    colors = ListItemDefaults.colors(
                                        containerColor = MaterialTheme.colorScheme.surface,
                                    ),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(role = Role.Button) { onOpenWork(work.effectiveId) },
                                )
                                HorizontalDivider()
                            }

                            if (state.nextCursor != null) {
                                item(key = "load-more", contentType = "load-more") {
                                    OutlinedButton(
                                        enabled = !state.isLoadingMore,
                                        onClick = { viewModel.loadMore(seriesId) },
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(16.dp),
                                    ) {
                                        Text(if (state.isLoadingMore) "Loading…" else "Load more")
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
