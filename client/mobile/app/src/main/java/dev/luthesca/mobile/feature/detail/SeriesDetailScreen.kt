package dev.luthesca.mobile.feature.detail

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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.AssistChip
import androidx.compose.material3.OutlinedButton
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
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
import dev.luthesca.mobile.core.network.dto.SeriesDetailResponse
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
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
)

@HiltViewModel
class SeriesDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {

    private val _state = MutableStateFlow(SeriesDetailUiState())
    val state: StateFlow<SeriesDetailUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow
    val baseUrl: String get() = store.cachedUrl.orEmpty()

    fun load(seriesId: String) {
        viewModelScope.launch {
            _state.update { it.copy(isLoading = true, error = null) }
            runCatching { repository.seriesDetail(seriesId) }
                .onSuccess { res ->
                    _state.update {
                        it.copy(
                            isLoading = false,
                            detail = res,
                            items = res.effectiveItems,
                            nextCursor = res.nextCursor,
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
                    _state.update { current ->
                        val merged = (current.items + res.effectiveItems).distinctBy { it.effectiveId }
                        current.copy(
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
}

@Composable
fun SeriesDetailScreen(
    seriesId: String,
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    onResumeWork: (WorkSummaryDto) -> Unit,
    viewModel: SeriesDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())

    LaunchedEffect(seriesId) {
        viewModel.load(seriesId)
    }

    val coverSeed = if (uiPrefs.coverDerivedColor) state.detail?.series?.seedColor() else null

    LuthescaTheme(
        themeMode = uiPrefs.themeMode,
        dynamicColor = uiPrefs.dynamicColor,
        seedColor = coverSeed,
    ) {
        Scaffold(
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
                    val chunkedWorks = remember(state.items) { state.items.chunked(2) }
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    ) {
                        item {
                            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                                AsyncImage(
                                    model = series.resolveCoverUrl(viewModel.baseUrl, full = true),
                                    contentDescription = series.title,
                                    contentScale = ContentScale.Crop,
                                    modifier = Modifier
                                        .width(120.dp)
                                        .aspectRatio(2f / 3f)
                                        .clip(MaterialTheme.shapes.medium),
                                )
                                Column(
                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                    modifier = Modifier.weight(1f),
                                ) {
                                    Text(series.title, style = MaterialTheme.typography.headlineSmall)
                                    if (!series.author.isNullOrBlank()) {
                                        Text(
                                            series.author,
                                            style = MaterialTheme.typography.titleSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    Text(
                                        listOfNotNull(
                                            "${series.workCount} works",
                                            series.status?.takeIf { it.isNotBlank() },
                                            series.releaseYear?.toString(),
                                        ).joinToString(" · "),
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                    val continueTarget = detail.continueWork ?: state.items.firstOrNull()
                                    if (continueTarget != null) {
                                        Spacer(Modifier.height(6.dp))
                                        Button(onClick = { onResumeWork(continueTarget) }) {
                                            Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                                            Spacer(Modifier.width(6.dp))
                                            Text(if (detail.continueWork != null) "Continue" else "Start")
                                        }
                                    }
                                }
                            }
                        }

                        if (!series.summary.isNullOrBlank()) {
                            item(key = "summary", contentType = "summary") {
                                Text(series.summary, style = MaterialTheme.typography.bodyMedium)
                            }
                        }

                        if (series.tags.isNotEmpty()) {
                            item(key = "tags", contentType = "tags") {
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    series.tags.forEach { tag ->
                                        AssistChip(onClick = {}, label = { Text(tag) })
                                    }
                                }
                            }
                        }

                        item(key = "header", contentType = "header") {
                            Text("Volumes & Chapters", style = MaterialTheme.typography.titleLarge)
                        }

                        items(
                            items = chunkedWorks,
                            key = { pair -> pair.joinToString("-") { it.effectiveId } },
                            contentType = { "work-pair" },
                        ) { pair ->
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                pair.forEach { work ->
                                    CoverCard(
                                        title = work.title,
                                        subtitle = work.author,
                                        coverUrl = work.resolveCoverUrl(viewModel.baseUrl),
                                        badgeText = work.mediaType,
                                        progressFraction = work.progress?.displayFraction,
                                        onClick = { onOpenWork(work.effectiveId) },
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                                if (pair.size == 1) Spacer(Modifier.weight(1f))
                            }
                        }

                        if (state.nextCursor != null) {
                            item(key = "load-more", contentType = "load-more") {
                                OutlinedButton(
                                    enabled = !state.isLoadingMore,
                                    onClick = { viewModel.loadMore(seriesId) },
                                    modifier = Modifier.fillMaxWidth(),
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
