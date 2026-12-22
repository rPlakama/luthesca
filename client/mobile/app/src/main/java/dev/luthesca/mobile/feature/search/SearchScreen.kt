package dev.luthesca.mobile.feature.search

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Clear
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.AssistChip
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.SearchHitDto
import dev.luthesca.mobile.core.network.dto.SeriesSummaryDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

@Immutable
data class SearchUiState(
    val query: String = "",
    val includeSeries: Boolean = true,
    val includeWorks: Boolean = true,
    val includeAo3: Boolean = false,
    val isLoading: Boolean = false,
    val error: String? = null,
    val works: ImmutableList<WorkSummaryDto> = persistentListOf(),
    val series: ImmutableList<SeriesSummaryDto> = persistentListOf(),
    val ao3Hits: ImmutableList<SearchHitDto> = persistentListOf(),
    val engine: String? = null,
) {
    fun scopeParam(ao3Enabled: Boolean): String = buildList {
        if (includeSeries) add("series")
        if (includeWorks) add("works")
        if (ao3Enabled && includeAo3) add("ao3")
    }.ifEmpty { listOf("series", "works") }.joinToString(",")
}

@HiltViewModel
class SearchViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {

    private val _state = MutableStateFlow(SearchUiState())
    val state: StateFlow<SearchUiState> = _state.asStateFlow()
    private var searchJob: Job? = null
    private var ao3Enabled: Boolean = false

    val baseUrl: String get() = store.cachedUrl.orEmpty()

    fun setAo3Enabled(enabled: Boolean) {
        ao3Enabled = enabled
    }

    fun toggleScope(series: Boolean? = null, works: Boolean? = null, ao3: Boolean? = null) {
        _state.update {
            val next = it.copy(
                includeSeries = series ?: it.includeSeries,
                includeWorks = works ?: it.includeWorks,
                includeAo3 = ao3 ?: it.includeAo3,
            )
            // Keep at least one scope active.
            if (!next.includeSeries && !next.includeWorks && !(ao3Enabled && next.includeAo3)) {
                it
            } else {
                next
            }
        }
        val q = _state.value.query.trim()
        if (q.isNotEmpty()) {
            launchSearch(q)
        }
    }

    fun setQuery(q: String) {
        _state.update { it.copy(query = q, error = null) }
        searchJob?.cancel()
        if (q.trim().isEmpty()) {
            _state.update {
                it.copy(
                    works = persistentListOf(),
                    series = persistentListOf(),
                    ao3Hits = persistentListOf(),
                    engine = null,
                    isLoading = false,
                )
            }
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
            launchSearch(q)
        }
    }

    /** Cancels any in-flight search so stale responses can never overwrite newer results. */
    private fun launchSearch(q: String) {
        searchJob?.cancel()
        searchJob = viewModelScope.launch { executeSearch(q) }
    }

    private suspend fun executeSearch(q: String) {
        val scope = _state.value.scopeParam(ao3Enabled)
        _state.update { it.copy(isLoading = true, error = null) }
        try {
            val res = repository.search(q, scope = scope)
            _state.update {
                it.copy(
                    isLoading = false,
                    works = res.effectiveWorks.toImmutableList(),
                    series = res.effectiveSeries.toImmutableList(),
                    ao3Hits = res.effectiveAo3.toImmutableList(),
                    engine = res.engine,
                )
            }
        } catch (c: CancellationException) {
            throw c
        } catch (err: Exception) {
            _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
        }
    }
}

@Composable
fun SearchScreen(
    initialQuery: String? = null,
    ao3Enabled: Boolean = false,
    onConsumeInitialQuery: () -> Unit = {},
    onOpenWork: (String) -> Unit,
    onOpenSeries: (String) -> Unit,
    onOpenAo3Work: (String) -> Unit = {},
    viewModel: SearchViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()

    LaunchedEffect(ao3Enabled) {
        viewModel.setAo3Enabled(ao3Enabled)
    }

    LaunchedEffect(initialQuery) {
        if (!initialQuery.isNullOrBlank() && state.query != initialQuery) {
            viewModel.setQuery(initialQuery)
            onConsumeInitialQuery()
        }
    }

    Scaffold { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .imePadding()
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
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { viewModel.retry() }),
                shape = MaterialTheme.shapes.extraLarge,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp),
            )

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.padding(horizontal = 16.dp),
            ) {
                FilterChip(
                    selected = state.includeSeries,
                    onClick = { viewModel.toggleScope(series = !state.includeSeries) },
                    label = { Text("Series") },
                )
                FilterChip(
                    selected = state.includeWorks,
                    onClick = { viewModel.toggleScope(works = !state.includeWorks) },
                    label = { Text("Works") },
                )
                if (ao3Enabled) {
                    FilterChip(
                        selected = state.includeAo3,
                        onClick = { viewModel.toggleScope(ao3 = !state.includeAo3) },
                        label = { Text("AO3") },
                    )
                }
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
                    subtitle = "Fuzzy + full-text search across series, works, and cached AO3. Use @tag to filter or !@tag to exclude.",
                )

                state.works.isEmpty() && state.series.isEmpty() && state.ao3Hits.isEmpty() -> EmptyState(
                    icon = Icons.Rounded.Search,
                    title = "No results",
                    subtitle = "Nothing matched \"${state.query}\".",
                )

                else -> {
                    val totalCount = state.series.size + state.works.size + state.ao3Hits.size
                    // Keyed adaptive grid replaces the old unkeyed `chunked(2)` rows so Compose can
                    // reuse/reorder work cards by stable id and tablets get more columns.
                    LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 150.dp),
                        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        item(
                            key = "status",
                            span = { GridItemSpan(maxLineSpan) },
                            contentType = "status",
                        ) {
                            Text(
                                text = buildString {
                                    append("$totalCount result")
                                    if (totalCount != 1) append("s")
                                    state.engine?.takeIf { it.isNotBlank() }?.let { append(" · $it") }
                                },
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (state.ao3Hits.isNotEmpty()) {
                            item(
                                key = "ao3-header",
                                span = { GridItemSpan(maxLineSpan) },
                                contentType = "header",
                            ) {
                                Text(
                                    text = "AO3 (${state.ao3Hits.size})",
                                    style = MaterialTheme.typography.titleMedium,
                                )
                            }
                            items(
                                items = state.ao3Hits,
                                key = { "ao3-${it.ao3WorkId ?: it.workId}" },
                                span = { GridItemSpan(maxLineSpan) },
                                contentType = { "ao3-hit" },
                            ) { hit ->
                                val ao3Id = hit.ao3WorkId ?: hit.workId.removePrefix("ao3:")
                                ListItem(
                                    headlineContent = { Text(hit.title) },
                                    supportingContent = {
                                        Text(
                                            listOfNotNull(
                                                hit.author,
                                                hit.fandoms.firstOrNull(),
                                                hit.wordCount?.let { "$it words" },
                                            ).joinToString(" · "),
                                        )
                                    },
                                    trailingContent = {
                                        Text(
                                            text = "AO3",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.primary,
                                        )
                                    },
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(role = Role.Button) { onOpenAo3Work(ao3Id) },
                                )
                            }
                        }
                        if (state.series.isNotEmpty()) {
                            item(
                                key = "series-section",
                                span = { GridItemSpan(maxLineSpan) },
                                contentType = "series-section",
                            ) {
                                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Text(
                                        text = "Series (${state.series.size})",
                                        style = MaterialTheme.typography.titleMedium,
                                    )
                                    LazyRow(
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        items(
                                            items = state.series,
                                            key = { it.id },
                                            contentType = { "series-card" },
                                        ) { s ->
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
                        }

                        if (state.works.isNotEmpty()) {
                            item(
                                key = "works-header",
                                span = { GridItemSpan(maxLineSpan) },
                                contentType = "header",
                            ) {
                                Text(
                                    text = "Works (${state.works.size})",
                                    style = MaterialTheme.typography.titleMedium,
                                )
                            }
                            items(
                                items = state.works,
                                key = { it.effectiveId },
                                contentType = { "work-card" },
                            ) { work ->
                                CoverCard(
                                    title = work.title,
                                    subtitle = work.author ?: work.seriesTitle,
                                    coverUrl = work.resolveCoverUrl(viewModel.baseUrl),
                                    badgeText = work.mediaType,
                                    progressFraction = work.progress?.displayFraction,
                                    onClick = { onOpenWork(work.effectiveId) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
