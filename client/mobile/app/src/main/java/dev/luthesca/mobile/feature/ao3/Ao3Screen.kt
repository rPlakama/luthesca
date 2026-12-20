package dev.luthesca.mobile.feature.ao3

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.core.network.dto.Ao3AutocompleteHitDto
import dev.luthesca.mobile.core.network.dto.Ao3ContinueItemDto
import dev.luthesca.mobile.core.network.dto.Ao3ProgressDto
import dev.luthesca.mobile.core.network.dto.Ao3SearchFilters
import dev.luthesca.mobile.core.network.dto.Ao3WorkDetailDto
import dev.luthesca.mobile.core.network.dto.Ao3WorkSummaryDto
import dev.luthesca.mobile.core.network.dto.WorkTranslationDto
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

enum class Ao3Tab { CACHED, SEARCH }

data class Ao3UiState(
    val tab: Ao3Tab = Ao3Tab.CACHED,
    val isLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val error: String? = null,
    val query: String = "",
    val filters: Ao3SearchFilters = Ao3SearchFilters(),
    val filtersExpanded: Boolean = false,
    val tagSuggestions: List<Ao3AutocompleteHitDto> = emptyList(),
    val continueItems: List<Ao3ContinueItemDto> = emptyList(),
    val cachedWorks: List<Ao3WorkSummaryDto> = emptyList(),
    val searchWorks: List<Ao3WorkSummaryDto> = emptyList(),
    val searchSummary: String = "",
)

@HiltViewModel
class Ao3ViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {

    private val _state = MutableStateFlow(Ao3UiState())
    val state: StateFlow<Ao3UiState> = _state.asStateFlow()

    init {
        loadCached(initial = true)
    }

    fun selectTab(tab: Ao3Tab) {
        _state.update { it.copy(tab = tab, error = null) }
    }

    fun updateQuery(q: String) {
        _state.update { it.copy(query = q) }
    }

    fun toggleFiltersExpanded() {
        _state.update { it.copy(filtersExpanded = !it.filtersExpanded) }
    }

    fun updateFilters(transform: (Ao3SearchFilters) -> Ao3SearchFilters) {
        _state.update { it.copy(filters = transform(it.filters)) }
    }

    fun resetFilters() {
        _state.update { it.copy(filters = Ao3SearchFilters(), tagSuggestions = emptyList()) }
    }

    fun requestTagAutocomplete(term: String) {
        if (term.trim().length < 2) {
            _state.update { it.copy(tagSuggestions = emptyList()) }
            return
        }
        viewModelScope.launch {
            val hits = repository.ao3Autocomplete(kind = "tag", term = term)
            _state.update { it.copy(tagSuggestions = hits) }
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
        viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = initial && it.cachedWorks.isEmpty(),
                    isRefreshing = !initial,
                    error = null,
                )
            }
            runCatching {
                val contDef = async { runCatching { repository.ao3Continue(forceRefresh = !initial) }.getOrDefault(emptyList()) }
                val cachedDef = async { repository.ao3Cached(query = _state.value.query, forceRefresh = !initial) }
                val cont = contDef.await()
                val cached = cachedDef.await()
                _state.update {
                    it.copy(
                        isLoading = false,
                        isRefreshing = false,
                        continueItems = cont,
                        cachedWorks = cached.works,
                    )
                }
            }.onFailure { err ->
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
        viewModelScope.launch {
            _state.update { it.copy(isLoading = true, error = null, filtersExpanded = false) }
            runCatching {
                val resp = repository.ao3Search(query = q, filters = current.filters)
                val resolvedTag = resp.canonicalTag?.takeIf { it.isNotBlank() } ?: current.filters.tag
                _state.update {
                    it.copy(
                        isLoading = false,
                        filters = it.filters.copy(tag = resolvedTag),
                        searchWorks = resp.works,
                        searchSummary = resp.summary,
                    )
                }
            }.onFailure { err ->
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
) {
    val state by viewModel.state.collectAsState()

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
                .padding(innerPadding),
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
                    onToggleExpanded = viewModel::toggleFiltersExpanded,
                    onUpdateFilters = viewModel::updateFilters,
                    onResetFilters = viewModel::resetFilters,
                    onRequestTagAutocomplete = viewModel::requestTagAutocomplete,
                    onApplyAndSearch = viewModel::applyFiltersAndSearch,
                )
            }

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
                                            items(state.continueItems, key = { it.progress.workId }) { item ->
                                                Card(
                                                    colors = CardDefaults.cardColors(
                                                        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                                                    ),
                                                    modifier = Modifier
                                                        .width(220.dp)
                                                        .clickable { onResumeAo3Work(item.progress.workId, item.progress.chapterIdx) },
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
                                items(state.cachedWorks, key = { it.effectiveId }, contentType = { "work" }) { work ->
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
                            subtitle = state.searchSummary.ifBlank { "Enter a fandom, tag, title, or author and press Search." },
                        )
                    } else {
                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            if (state.searchSummary.isNotBlank()) {
                                item(key = "ao3_search_summary") {
                                    Text(
                                        text = state.searchSummary,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            items(state.searchWorks, key = { it.effectiveId }, contentType = { "work" }) { work ->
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
            .clickable(onClick = onClick),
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
                dev.luthesca.mobile.ui.components.TagChipRow(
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
                work.wordCount?.let { add("${"%,d".format(it)} words") }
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

// ── AO3 Work Detail ───────────────────────────────────────────────────────────

data class Ao3WorkDetailUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val work: Ao3WorkDetailDto? = null,
    val progress: Ao3ProgressDto? = null,
    val translation: WorkTranslationDto? = null,
    val kudosed: Boolean = false,
    val message: String? = null,
)

@HiltViewModel
class Ao3WorkDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val translationMonitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(Ao3WorkDetailUiState())
    val state: StateFlow<Ao3WorkDetailUiState> = _state.asStateFlow()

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
        viewModelScope.launch {
            _state.update { it.copy(isLoading = it.work == null, error = null) }
            runCatching {
                val resp = repository.ao3WorkDetail(workId, forceRefresh = refresh)
                _state.update {
                    it.copy(
                        isLoading = false,
                        work = resp.work,
                        progress = resp.progress,
                        translation = resp.translation,
                        kudosed = resp.userState?.kudosed == true,
                    )
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun leaveKudos() {
        val id = _state.value.work?.ao3Id ?: return
        if (_state.value.kudosed) return
        viewModelScope.launch {
            runCatching { repository.ao3Kudos(id) }
                .onSuccess { _state.update { it.copy(kudosed = true, message = "Kudos left!") } }
                .onFailure { err -> _state.update { it.copy(message = repository.formatError(err)) } }
        }
    }

    fun startTranslation() {
        val work = _state.value.work ?: return
        val id = work.ao3Id
        viewModelScope.launch {
            runCatching { repository.translateAo3Work(id) }
                .onSuccess {
                    translationMonitor.trackStarted(work.title)
                    _state.update { it.copy(message = "Translation started") }
                }
                .onFailure { err -> _state.update { it.copy(message = repository.formatError(err)) } }
        }
    }

    fun consumeMessage() = _state.update { it.copy(message = null) }
}

@Composable
fun Ao3WorkDetailScreen(
    workId: String,
    onBack: () -> Unit,
    onOpenAo3Reader: (String, Int, Boolean) -> Unit,
    onBrowseAo3Tag: (String) -> Unit = {},
    viewModel: Ao3WorkDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(workId) { viewModel.load(workId) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        state.work?.title ?: "AO3 Work",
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
                val totalChapters = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                val allTags = remember(work) {
                    (work.fandoms + work.relationships + work.characters + work.additionalTags).distinct()
                }
                val chapters = remember(work.chapters, totalChapters) {
                    if (work.chapters.isNotEmpty()) {
                        work.chapters
                    } else {
                        (1..totalChapters).map { dev.luthesca.mobile.core.network.dto.Ao3ChapterSummaryDto(index = it) }
                    }
                }
                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(innerPadding),
                ) {
                    item(key = "ao3_header") {
                        val tr = state.translation
                        val displayTitle = tr?.title?.takeIf { it.isNotBlank() } ?: work.title
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                            Text(
                                work.authorLabel,
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            val stats = buildList {
                                work.rating?.let { add(it) }
                                work.wordCount?.let { add("${"%,d".format(it)} words") }
                                add("$totalChapters ch.")
                                work.kudos?.let { add("$it kudos") }
                            }.joinToString(" • ")
                            Text(stats, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                        }
                    }

                    item(key = "ao3_actions") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                val tr = state.translation
                                val targetId = work.ao3Id.ifBlank { workId }
                                val targetCh = state.progress?.chapterIdx ?: 1
                                dev.luthesca.mobile.ui.components.TranslatedReadSplitButton(
                                    label = if (state.progress != null) "Continue (Ch. $targetCh)" else "Start reading",
                                    isTranslated = tr?.hasTranslation == true,
                                    targetLang = tr?.targetLang,
                                    onReadPrimary = { onOpenAo3Reader(targetId, targetCh, false) },
                                    onReadOriginal = { onOpenAo3Reader(targetId, targetCh, true) },
                                    modifier = Modifier.weight(1f),
                                )
                                FilledTonalIconButton(onClick = viewModel::leaveKudos) {
                                    Icon(
                                        imageVector = if (state.kudosed) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder,
                                        contentDescription = "Kudos",
                                    )
                                }
                            }
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                AssistChip(
                                    onClick = viewModel::startTranslation,
                                    leadingIcon = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                                    label = { Text("Translate") },
                                )
                            }
                        }
                    }

                    val displaySummaryHtml = state.translation?.summaryHtml?.takeIf { it.isNotBlank() } ?: work.summary
                    if (!displaySummaryHtml.isNullOrBlank()) {
                        item(key = "ao3_summary", contentType = "summary") {
                            val cleanSummary = remember(displaySummaryHtml) {
                                org.jsoup.Jsoup.parseBodyFragment(displaySummaryHtml).text()
                            }
                            dev.luthesca.mobile.ui.components.ExpandableDescription(text = cleanSummary)
                        }
                    }

                    if (allTags.isNotEmpty()) {
                        item(key = "ao3_tags", contentType = "tags") {
                            dev.luthesca.mobile.ui.components.TagChipRow(
                                tags = allTags.take(24),
                                onTagClick = onBrowseAo3Tag,
                            )
                        }
                    }

                    item(key = "ao3_ch_header", contentType = "header") {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Chapters ($totalChapters)", style = MaterialTheme.typography.titleLarge)
                            TextButton(onClick = { viewModel.load(workId, refresh = true) }) {
                                Text("Refresh")
                            }
                        }
                    }

                    items(chapters, key = { it.index }) { ch ->
                        ListItem(
                            headlineContent = { Text(ch.displayTitle) },
                            modifier = Modifier.clickable {
                                onOpenAo3Reader(work.ao3Id.ifBlank { workId }, ch.index, false)
                            },
                        )
                        HorizontalDivider()
                    }
                }
            }
        }
    }
}
