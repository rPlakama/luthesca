package dev.luthesca.mobile.feature.search

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Clear
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.SeriesSummaryDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

data class SearchUiState(
    val query: String = "",
    val isLoading: Boolean = false,
    val error: String? = null,
    val works: List<WorkSummaryDto> = emptyList(),
    val series: List<SeriesSummaryDto> = emptyList(),
)

@HiltViewModel
class SearchViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {

    private val _state = MutableStateFlow(SearchUiState())
    val state: StateFlow<SearchUiState> = _state.asStateFlow()
    private var searchJob: Job? = null

    val baseUrl: String get() = store.cachedUrl.orEmpty()

    fun setQuery(q: String) {
        _state.update { it.copy(query = q, error = null) }
        searchJob?.cancel()
        if (q.trim().isEmpty()) {
            _state.update { it.copy(works = emptyList(), series = emptyList(), isLoading = false) }
            return
        }
        searchJob = viewModelScope.launch {
            delay(280)
            executeSearch(q.trim())
        }
    }

    fun retry() {
        val q = _state.value.query.trim()
        if (q.isNotEmpty()) {
            viewModelScope.launch { executeSearch(q) }
        }
    }

    private suspend fun executeSearch(q: String) {
        _state.update { it.copy(isLoading = true, error = null) }
        runCatching { repository.search(q) }
            .onSuccess { res ->
                _state.update {
                    it.copy(
                        isLoading = false,
                        works = res.effectiveWorks,
                        series = res.series,
                    )
                }
            }
            .onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
    }
}

@Composable
fun SearchScreen(
    initialQuery: String? = null,
    onOpenWork: (String) -> Unit,
    onOpenSeries: (String) -> Unit,
    viewModel: SearchViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()

    LaunchedEffect(initialQuery) {
        if (!initialQuery.isNullOrBlank() && state.query != initialQuery) {
            viewModel.setQuery(initialQuery)
        }
    }

    Scaffold { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(top = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = state.query,
                onValueChange = viewModel::setQuery,
                placeholder = { Text("Search titles, authors, @tag, !@exclude…") },
                leadingIcon = { Icon(Icons.Rounded.Search, contentDescription = null) },
                trailingIcon = {
                    if (state.query.isNotEmpty()) {
                        IconButton(onClick = { viewModel.setQuery("") }) {
                            Icon(Icons.Rounded.Clear, contentDescription = "Clear")
                        }
                    }
                },
                singleLine = true,
                shape = MaterialTheme.shapes.extraLarge,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp),
            )

            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(horizontal = 16.dp),
            ) {
                AssistChip(
                    onClick = { viewModel.setQuery((state.query + " @").trimStart()) },
                    label = { Text("+ @tag") },
                )
                AssistChip(
                    onClick = { viewModel.setQuery((state.query + " !@").trimStart()) },
                    label = { Text("Exclude !@tag") },
                )
            }

            when {
                state.isLoading -> ExpressiveLoadingState(label = "Searching catalog…")
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = viewModel::retry,
                )

                state.query.isBlank() -> EmptyState(
                    icon = Icons.Rounded.Search,
                    title = "Hybrid Search",
                    subtitle = "Fuzzy + full-text search across works and series. Use @tag to filter or !@tag to exclude.",
                )

                state.works.isEmpty() && state.series.isEmpty() -> EmptyState(
                    icon = Icons.Rounded.Search,
                    title = "No results",
                    subtitle = "Nothing matched \"${state.query}\".",
                )

                else -> {
                    LazyColumn(
                        contentPadding = PaddingValues(bottom = 24.dp),
                        verticalArrangement = Arrangement.spacedBy(20.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        if (state.series.isNotEmpty()) {
                            item {
                                Text(
                                    text = "Series (${state.series.size})",
                                    style = MaterialTheme.typography.titleMedium,
                                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                                )
                                LazyRow(
                                    contentPadding = PaddingValues(horizontal = 16.dp),
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    items(state.series, key = { it.id }) { s ->
                                        CoverCard(
                                            title = s.title,
                                            subtitle = "${s.workCount} works",
                                            coverUrl = s.resolveCoverUrl(viewModel.baseUrl),
                                            badgeText = s.mediaTypes.firstOrNull(),
                                            progressFraction = null,
                                            onClick = { onOpenSeries(s.id) },
                                            modifier = Modifier.width(136.dp),
                                        )
                                    }
                                }
                            }
                        }

                        if (state.works.isNotEmpty()) {
                            item {
                                Text(
                                    text = "Works (${state.works.size})",
                                    style = MaterialTheme.typography.titleMedium,
                                    modifier = Modifier.padding(horizontal = 16.dp),
                                )
                            }
                            items(state.works.chunked(2)) { pair ->
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp),
                                ) {
                                    pair.forEach { work ->
                                        CoverCard(
                                            title = work.title,
                                            subtitle = work.author ?: work.seriesTitle,
                                            coverUrl = work.resolveCoverUrl(viewModel.baseUrl),
                                            badgeText = work.mediaType,
                                            progressFraction = work.progress?.displayFraction,
                                            onClick = { onOpenWork(work.id) },
                                            modifier = Modifier.weight(1f),
                                        )
                                    }
                                    if (pair.size == 1) {
                                        androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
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
