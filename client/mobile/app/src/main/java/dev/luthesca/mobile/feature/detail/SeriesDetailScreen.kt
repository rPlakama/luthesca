package dev.luthesca.mobile.feature.detail

import androidx.compose.animation.animateContentSize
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.DownloadDone
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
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
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Text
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
import dev.luthesca.mobile.core.download.WorkDownloadManager
import dev.luthesca.mobile.core.download.WorkDownloadState
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.core.network.dto.SeriesDetailResponse
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpandableDescription
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.TagChipRow
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

data class SeriesDetailUiState(
    val isLoading: Boolean = true,
    val isLoadingMore: Boolean = false,
    val error: String? = null,
    val detail: SeriesDetailResponse? = null,
    val items: List<WorkSummaryDto> = emptyList(),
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

    fun load(seriesId: String, forceRefresh: Boolean = false) {
        viewModelScope.launch {
            _state.update { it.copy(isLoading = !forceRefresh || it.detail == null, error = null) }
            runCatching { repository.seriesDetail(seriesId, forceRefresh = forceRefresh) }
                .onSuccess { res ->
                    val items = res.effectiveItems
                    downloadManager.refreshDownloadedState(items.map { it.effectiveId })
                    _state.update {
                        it.copy(
                            isLoading = false,
                            detail = res,
                            items = items,
                            nextCursor = res.nextCursor,
                            message = if (forceRefresh) "Refreshed" else it.message,
                        )
                    }
                }
                .onFailure { err ->
                    _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
                }
        }
    }

    fun loadMore(seriesId: String) {
        val cursor = _state.value.nextCursor ?: return
        if (_state.value.isLoadingMore) return
        viewModelScope.launch {
            _state.update { it.copy(isLoadingMore = true) }
            runCatching { repository.seriesDetail(seriesId, cursor = cursor) }
                .onSuccess { res ->
                    val merged = (_state.value.items + res.effectiveItems).distinctBy { it.effectiveId }
                    downloadManager.refreshDownloadedState(res.effectiveItems.map { it.effectiveId })
                    _state.update {
                        it.copy(
                            isLoadingMore = false,
                            items = merged,
                            nextCursor = res.nextCursor,
                        )
                    }
                }
                .onFailure {
                    _state.update { it.copy(isLoadingMore = false) }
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
        viewModelScope.launch {
            runCatching { repository.translateLocalWork(work.effectiveId) }
                .onSuccess {
                    translationMonitor.trackStarted(work.title)
                    _state.update { it.copy(message = "Translation started for ${work.title}") }
                }
                .onFailure { err -> _state.update { it.copy(message = repository.formatError(err)) } }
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

    val coverSeed = uiPrefs.effectiveSeedColor(state.detail?.series?.seedColor())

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
                        IconButton(onClick = { viewModel.load(seriesId, forceRefresh = true) }) {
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

                    LazyColumn(
                        contentPadding = PaddingValues(bottom = 32.dp),
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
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
                                    contentDescription = series.title,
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

                        // Primary Action Bar (Continue / Start + Download All + Translate chip for text/book/novel)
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

                        // Expandable Summary + Material 3 Tag Chips (8dp H & 8dp V spacing)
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

                        // Mihon-style Series Entry Rows with Per-Entry Download Button
                        items(
                            items = state.items,
                            key = { it.effectiveId },
                            contentType = { "series-entry" },
                        ) { work ->
                            val isCompleted = work.progress?.completed == true
                            val dlState = downloads[work.effectiveId] ?: WorkDownloadState.Idle
                            val textColor = if (isCompleted) {
                                MaterialTheme.colorScheme.onSurface.copy(alpha = 0.45f)
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            }
                            val subColor = if (isCompleted) {
                                MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f)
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
                                    val meta = listOfNotNull(
                                        work.format.takeIf { it.isNotBlank() }?.uppercase(),
                                        if (work.pageCount > 0) "${work.pageCount}p" else null,
                                        if (work.chapterCount > 0) "${work.chapterCount} ch" else null,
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
                                trailingContent = {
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
                                },
                                colors = ListItemDefaults.colors(
                                    containerColor = MaterialTheme.colorScheme.surface,
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onOpenWork(work.effectiveId) },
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
