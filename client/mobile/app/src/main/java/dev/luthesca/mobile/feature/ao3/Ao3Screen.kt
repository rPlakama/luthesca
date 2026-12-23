package dev.luthesca.mobile.feature.ao3

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.Ao3AutocompleteHitDto
import dev.luthesca.mobile.core.network.dto.Ao3ContinueItemDto
import dev.luthesca.mobile.core.network.dto.Ao3KnownTagDto
import dev.luthesca.mobile.core.network.dto.Ao3SearchFilters
import dev.luthesca.mobile.core.network.dto.Ao3WorkSummaryDto
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.TagChipRow
import java.util.Locale
import javax.inject.Inject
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


enum class Ao3Tab { CACHED, SEARCH }

@Immutable
data class Ao3UiState(
    val tab: Ao3Tab = Ao3Tab.CACHED,
    val isLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val error: String? = null,
    val query: String = "",
    val filters: Ao3SearchFilters = Ao3SearchFilters(),
    val filtersExpanded: Boolean = false,
    val tagSuggestions: ImmutableList<Ao3AutocompleteHitDto> = persistentListOf(),
    val tagSuggestionsSource: String? = null,
    val isLoadingTagSuggestions: Boolean = false,
    val knownTags: ImmutableList<Ao3KnownTagDto> = persistentListOf(),
    val continueItems: ImmutableList<Ao3ContinueItemDto> = persistentListOf(),
    val cachedWorks: ImmutableList<Ao3WorkSummaryDto> = persistentListOf(),
    val searchWorks: ImmutableList<Ao3WorkSummaryDto> = persistentListOf(),
    val searchSummary: String = "",
)

@HiltViewModel
class Ao3ViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {

    private val _state = MutableStateFlow(Ao3UiState())
    val state: StateFlow<Ao3UiState> = _state.asStateFlow()

    private var cachedJob: Job? = null
    private var searchJob: Job? = null
    private var autocompleteJob: Job? = null
    private var knownTagsJob: Job? = null

    init {
        loadCached(initial = true)
    }

    fun selectTab(tab: Ao3Tab) {
        searchJob?.cancel()
        _state.update { it.copy(tab = tab, error = null) }
    }

    fun updateQuery(q: String) {
        _state.update { it.copy(query = q) }
    }

    fun toggleFiltersExpanded() {
        val nextExpanded = !_state.value.filtersExpanded
        _state.update { it.copy(filtersExpanded = nextExpanded) }
        if (nextExpanded && _state.value.knownTags.isEmpty()) {
            refreshKnownTags()
        }
    }

    fun refreshKnownTags() {
        knownTagsJob?.cancel()
        knownTagsJob = viewModelScope.launch {
            try {
                val resp = repository.ao3KnownTags(limit = 40)
                _state.update { it.copy(knownTags = resp.tags.toImmutableList()) }
            } catch (c: CancellationException) {
                throw c
            } catch (_: Exception) {
                // Known tags are best-effort local suggestions.
            }
        }
    }

    fun updateFilters(transform: (Ao3SearchFilters) -> Ao3SearchFilters) {
        _state.update { it.copy(filters = transform(it.filters)) }
    }

    fun resetFilters() {
        autocompleteJob?.cancel()
        _state.update {
            it.copy(
                filters = Ao3SearchFilters(),
                tagSuggestions = persistentListOf(),
                tagSuggestionsSource = null,
                isLoadingTagSuggestions = false,
            )
        }
    }

    fun requestTagAutocomplete(term: String, live: Boolean = false) {
        autocompleteJob?.cancel()
        if (term.trim().length < 2) {
            _state.update {
                it.copy(
                    tagSuggestions = persistentListOf(),
                    tagSuggestionsSource = null,
                    isLoadingTagSuggestions = false,
                )
            }
            return
        }
        autocompleteJob = viewModelScope.launch {
            _state.update { it.copy(isLoadingTagSuggestions = true) }
            try {
                val resp = repository.ao3Autocomplete(kind = "tag", term = term, live = live)
                _state.update {
                    it.copy(
                        tagSuggestions = resp.items.toImmutableList(),
                        tagSuggestionsSource = resp.source,
                        isLoadingTagSuggestions = false,
                    )
                }
                if (live && resp.items.isNotEmpty()) {
                    refreshKnownTags()
                }
            } catch (c: CancellationException) {
                throw c
            } catch (_: Exception) {
                // Autocomplete is best-effort; keep the field usable and clear stale suggestions.
                _state.update {
                    it.copy(
                        tagSuggestions = persistentListOf(),
                        tagSuggestionsSource = null,
                        isLoadingTagSuggestions = false,
                    )
                }
            }
        }
    }

    fun applyFiltersAndSearch() {
        _state.update { it.copy(tab = Ao3Tab.SEARCH, filtersExpanded = false) }
        runSearch()
    }

    fun browseTag(tag: String) {
        val clean = tag.trim()
        if (clean.isEmpty()) return
        _state.update {
            it.copy(
                tab = Ao3Tab.SEARCH,
                query = "",
                filters = Ao3SearchFilters(tag = clean),
                filtersExpanded = false,
                error = null,
            )
        }
        runSearch()
    }

    fun loadCached(initial: Boolean = false) {
        cachedJob?.cancel()
        cachedJob = viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = initial && it.cachedWorks.isEmpty(),
                    isRefreshing = !initial,
                    error = null,
                )
            }
            try {
                val contDef = async {
                    runCatching { repository.ao3Continue(forceRefresh = !initial) }.getOrDefault(emptyList())
                }
                val cachedDef = async { repository.ao3Cached(query = _state.value.query, forceRefresh = !initial) }
                val cont = contDef.await()
                val cached = cachedDef.await()
                _state.update {
                    it.copy(
                        isLoading = false,
                        isRefreshing = false,
                        continueItems = cont.toImmutableList(),
                        cachedWorks = cached.works.toImmutableList(),
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update {
                    it.copy(
                        isLoading = false,
                        isRefreshing = false,
                        error = repository.formatError(err),
                    )
                }
            }
        }
    }

    fun runSearch() {
        val current = _state.value
        val q = current.query.trim()
        if (current.tab == Ao3Tab.CACHED) {
            loadCached(initial = false)
            return
        }
        searchJob?.cancel()
        searchJob = viewModelScope.launch {
            _state.update { it.copy(isLoading = true, error = null, filtersExpanded = false) }
            try {
                val resp = repository.ao3Search(query = q, filters = current.filters)
                val resolvedTag = resp.canonicalTag?.takeIf { it.isNotBlank() } ?: current.filters.tag
                _state.update {
                    it.copy(
                        isLoading = false,
                        filters = it.filters.copy(tag = resolvedTag),
                        searchWorks = resp.works.toImmutableList(),
                        searchSummary = resp.summary,
                    )
                }
                if (resp.works.isNotEmpty()) {
                    refreshKnownTags()
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }
}

@Composable
fun Ao3Screen(
    onOpenAo3Work: (String) -> Unit,
    onResumeAo3Work: (String, Int) -> Unit,
    initialTag: String? = null,
    onConsumeInitialTag: () -> Unit = {},
    viewModel: Ao3ViewModel = hiltViewModel(),
    sessionViewModel: Ao3SessionViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()

    LaunchedEffect(initialTag) {
        val tag = initialTag?.trim()
        if (!tag.isNullOrEmpty()) {
            viewModel.browseTag(tag)
            onConsumeInitialTag()
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("AO3") },
            )
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .imePadding(),
        ) {
            SingleChoiceSegmentedButtonRow(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 8.dp),
            ) {
                SegmentedButton(
                    selected = state.tab == Ao3Tab.CACHED,
                    onClick = { viewModel.selectTab(Ao3Tab.CACHED) },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Cached") }
                SegmentedButton(
                    selected = state.tab == Ao3Tab.SEARCH,
                    onClick = { viewModel.selectTab(Ao3Tab.SEARCH) },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Live Search") }
            }

            OutlinedTextField(
                value = state.query,
                onValueChange = viewModel::updateQuery,
                placeholder = {
                    Text(if (state.tab == Ao3Tab.CACHED) "Filter cached AO3 works…" else "Search Archive of Our Own…")
                },
                singleLine = true,
                trailingIcon = {
                    IconButton(onClick = viewModel::runSearch) {
                        Icon(Icons.Rounded.Search, contentDescription = "Search")
                    }
                },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { viewModel.runSearch() }),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 4.dp),
            )

            if (state.tab == Ao3Tab.SEARCH) {
                Ao3RetractableFilterMenu(
                    filters = state.filters,
                    expanded = state.filtersExpanded,
                    tagSuggestions = state.tagSuggestions,
                    tagSuggestionsSource = state.tagSuggestionsSource,
                    isLoadingTagSuggestions = state.isLoadingTagSuggestions,
                    knownTags = state.knownTags,
                    onToggleExpanded = viewModel::toggleFiltersExpanded,
                    onUpdateFilters = viewModel::updateFilters,
                    onResetFilters = viewModel::resetFilters,
                    onRequestTagAutocomplete = viewModel::requestTagAutocomplete,
                    onApplyAndSearch = viewModel::applyFiltersAndSearch,
                )
            }

            Ao3SessionCard(
                viewModel = sessionViewModel,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )

            when {
                state.isLoading -> ExpressiveLoadingState(label = "Loading AO3…")
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = {
                        if (state.tab == Ao3Tab.CACHED) viewModel.loadCached(initial = true) else viewModel.runSearch()
                    },
                )

                state.tab == Ao3Tab.CACHED -> {
                    PullToRefreshBox(
                        isRefreshing = state.isRefreshing,
                        onRefresh = { viewModel.loadCached(initial = false) },
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        if (state.cachedWorks.isEmpty() && state.continueItems.isEmpty()) {
                            EmptyState(
                                icon = Icons.Rounded.Archive,
                                title = "No cached AO3 works",
                                subtitle = "Switch to Live Search to find and open AO3 works through your Luthesca server.",
                            )
                        } else {
                            LazyColumn(
                                contentPadding = PaddingValues(16.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                                modifier = Modifier.fillMaxSize(),
                            ) {
                                if (state.continueItems.isNotEmpty()) {
                                    item(key = "ao3_continue_header", contentType = "header") {
                                        Text("Continue reading", style = MaterialTheme.typography.titleLarge)
                                    }
                                    item(key = "ao3_continue_row", contentType = "row") {
                                        LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                            items(
                                                items = state.continueItems,
                                                key = { it.progress.workId },
                                                contentType = { "continue-card" },
                                            ) { item ->
                                                Card(
                                                    colors = CardDefaults.cardColors(
                                                        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                                                    ),
                                                    modifier = Modifier
                                                        .width(220.dp)
                                                        .clickable(role = Role.Button) {
                                                            onResumeAo3Work(item.progress.workId, item.progress.chapterIdx)
                                                        },
                                                ) {
                                                    Column(
                                                        modifier = Modifier.padding(12.dp),
                                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                                    ) {
                                                        Text(
                                                            item.title,
                                                            style = MaterialTheme.typography.titleSmall,
                                                            maxLines = 2,
                                                            overflow = TextOverflow.Ellipsis,
                                                        )
                                                        Text(
                                                            item.authors.joinToString(", ").ifBlank { "Anonymous" },
                                                            style = MaterialTheme.typography.bodySmall,
                                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                            maxLines = 1,
                                                            overflow = TextOverflow.Ellipsis,
                                                        )
                                                        Text(
                                                            "Ch. ${item.progress.chapterIdx}/${item.chapterCount.coerceAtLeast(1)} • ${(item.progress.pct * 100).toInt()}%",
                                                            style = MaterialTheme.typography.labelSmall,
                                                            color = MaterialTheme.colorScheme.primary,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                items(
                                    items = state.cachedWorks,
                                    key = { it.effectiveId },
                                    contentType = { "work" },
                                ) { work ->
                                    Ao3WorkCard(
                                        work = work,
                                        onClick = { onOpenAo3Work(work.effectiveId) },
                                        onTagClick = viewModel::browseTag,
                                    )
                                }
                            }
                        }
                    }
                }

                else -> {
                    if (state.searchWorks.isEmpty()) {
                        EmptyState(
                            icon = Icons.Rounded.Search,
                            title = "Search AO3",
                            subtitle = state.searchSummary.ifBlank {
                                "Enter a fandom, tag, title, or author and press Search."
                            },
                        )
                    } else {
                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            if (state.searchSummary.isNotBlank()) {
                                item(key = "ao3_search_summary", contentType = "summary") {
                                    Text(
                                        text = state.searchSummary,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            items(
                                items = state.searchWorks,
                                key = { it.effectiveId },
                                contentType = { "work" },
                            ) { work ->
                                Ao3WorkCard(
                                    work = work,
                                    onClick = { onOpenAo3Work(work.effectiveId) },
                                    onTagClick = viewModel::browseTag,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Ao3WorkCard(
    work: Ao3WorkSummaryDto,
    onClick: () -> Unit,
    onTagClick: (String) -> Unit = {},
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.Top,
            ) {
                Text(
                    text = work.title,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (!work.rating.isNullOrBlank()) {
                    Spacer(Modifier.width(8.dp))
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer,
                        shape = RoundedCornerShape(8.dp),
                    ) {
                        Text(
                            text = work.rating,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
            }

            Text(
                text = work.authorLabel,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )

            val cardTags = remember(work.fandoms, work.relationships, work.characters, work.additionalTags) {
                (work.fandoms + work.relationships + work.characters + work.additionalTags).distinct().take(8)
            }
            if (cardTags.isNotEmpty()) {
                TagChipRow(
                    tags = cardTags,
                    onTagClick = onTagClick,
                )
            }

            if (!work.summary.isNullOrBlank()) {
                Text(
                    text = work.summary,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            val meta = buildList {
                work.wordCount?.let { add("${String.format(Locale.ROOT, "%,d", it)} words") }
                add("${work.chapterCount.coerceAtLeast(1)} ch.")
                if (work.complete == true) add("Complete") else if (work.complete == false) add("WIP")
                work.kudos?.let { add("$it kudos") }
            }.joinToString(" • ")

            Text(
                text = meta,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
