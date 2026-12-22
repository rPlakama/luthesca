package dev.luthesca.mobile.feature.library

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.paging.LoadState
import androidx.paging.Pager
import androidx.paging.PagingConfig
import androidx.paging.PagingData
import androidx.paging.PagingSource
import androidx.paging.PagingState
import androidx.paging.cachedIn
import androidx.paging.compose.collectAsLazyPagingItems
import androidx.paging.compose.itemContentType
import androidx.paging.compose.itemKey
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.LibraryDto
import dev.luthesca.mobile.core.network.dto.SeriesSummaryDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.InlineErrorRow
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

enum class LibraryTab { SERIES, WORKS }

@Immutable
data class LibraryFilter(
    val tab: LibraryTab = LibraryTab.SERIES,
    val libraryId: String? = null,
    val mediaType: String? = null,
    val status: String? = null,
    val sort: String = "updated",
)

private val MEDIA_TYPE_OPTIONS = listOf(null to "All", "manga" to "Manga", "novel" to "Novel", "book" to "Book")
private val STATUS_OPTIONS = listOf(null to "All", "unread" to "Unread", "reading" to "Reading", "completed" to "Done")
internal val WORKS_SORT_OPTIONS = listOf("updated" to "Updated", "title" to "Title", "added" to "Added", "series" to "Series")
internal val SERIES_SORT_OPTIONS = listOf("updated" to "Updated", "title" to "Title")

/**
 * Normalizes the library filter whenever the Works/Series tab changes:
 * - Series only supports `updated`/`title` sorts, so a Works-only sort (`added`, `series`) resets to `updated`.
 * - The `status` filter is Works-only and is cleared when switching to Series so it can never be
 *   silently active while hidden in the filter sheet.
 */
internal fun normalizeFilterForTab(filter: LibraryFilter, tab: LibraryTab): LibraryFilter {
    val validSorts = (if (tab == LibraryTab.SERIES) SERIES_SORT_OPTIONS else WORKS_SORT_OPTIONS)
        .mapTo(mutableSetOf()) { it.first }
    return filter.copy(
        tab = tab,
        sort = filter.sort.takeIf { it in validSorts } ?: "updated",
        status = if (tab == LibraryTab.WORKS) filter.status else null,
    )
}

class WorksCursorPagingSource(
    private val repository: LuthescaRepository,
    private val filter: LibraryFilter,
) : PagingSource<String, WorkSummaryDto>() {

    override fun getRefreshKey(state: PagingState<String, WorkSummaryDto>): String? = null

    override suspend fun load(params: LoadParams<String>): LoadResult<String, WorkSummaryDto> =
        runCatching {
            val page = repository.works(
                libraryId = filter.libraryId,
                mediaType = filter.mediaType,
                status = filter.status,
                sort = filter.sort,
                cursor = params.key,
                limit = params.loadSize.coerceIn(20, 100),
            )
            LoadResult.Page(
                data = page.items,
                prevKey = null,
                nextKey = page.nextCursor,
            )
        }.getOrElse { LoadResult.Error(it) }
}

class SeriesCursorPagingSource(
    private val repository: LuthescaRepository,
    private val filter: LibraryFilter,
) : PagingSource<String, SeriesSummaryDto>() {

    override fun getRefreshKey(state: PagingState<String, SeriesSummaryDto>): String? = null

    override suspend fun load(params: LoadParams<String>): LoadResult<String, SeriesSummaryDto> =
        runCatching {
            val page = repository.series(
                libraryId = filter.libraryId,
                mediaType = filter.mediaType,
                sort = filter.sort,
                cursor = params.key,
                limit = params.loadSize.coerceIn(20, 100),
            )
            LoadResult.Page(
                data = page.items,
                prevKey = null,
                nextKey = page.nextCursor,
            )
        }.getOrElse { LoadResult.Error(it) }
}

@HiltViewModel
class LibraryViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {

    private val _filter = MutableStateFlow(LibraryFilter())
    val filter: StateFlow<LibraryFilter> = _filter.asStateFlow()

    private val _libraries = MutableStateFlow<ImmutableList<LibraryDto>>(persistentListOf())
    val libraries: StateFlow<ImmutableList<LibraryDto>> = _libraries.asStateFlow()

    val baseUrl: String get() = store.cachedUrl.orEmpty()

    val worksPaging: Flow<PagingData<WorkSummaryDto>> = _filter
        .flatMapLatest { f ->
            Pager(
                PagingConfig(
                    pageSize = 40,
                    initialLoadSize = 40,
                    enablePlaceholders = false,
                    prefetchDistance = 8,
                ),
            ) {
                WorksCursorPagingSource(repository, f)
            }.flow
        }
        .cachedIn(viewModelScope)

    val seriesPaging: Flow<PagingData<SeriesSummaryDto>> = _filter
        .flatMapLatest { f ->
            Pager(
                PagingConfig(
                    pageSize = 40,
                    initialLoadSize = 40,
                    enablePlaceholders = false,
                    prefetchDistance = 8,
                ),
            ) {
                SeriesCursorPagingSource(repository, f)
            }.flow
        }
        .cachedIn(viewModelScope)

    init {
        viewModelScope.launch {
            runCatching { repository.libraries() }.onSuccess { _libraries.value = it.toImmutableList() }
        }
    }

    fun updateFilter(transform: (LibraryFilter) -> LibraryFilter) {
        _filter.update { current ->
            val next = transform(current)
            normalizeFilterForTab(next, next.tab)
        }
    }

    fun selectTab(tab: LibraryTab) {
        _filter.update { normalizeFilterForTab(it, tab) }
    }

    fun selectLibrary(libraryId: String?) {
        _filter.update { it.copy(libraryId = libraryId) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(
    initialLibraryId: String? = null,
    onConsumeInitialLibraryId: () -> Unit = {},
    onOpenWork: (String) -> Unit,
    onOpenSeries: (String) -> Unit,
    viewModel: LibraryViewModel = hiltViewModel(),
) {
    val filter by viewModel.filter.collectAsStateWithLifecycle()
    val libraries by viewModel.libraries.collectAsStateWithLifecycle()
    var showFilterSheet by remember { mutableStateOf(false) }

    // Apply a library chosen on Home once, then consume it so returning to the Library tab
    // does not keep resetting the user's manual library filter.
    LaunchedEffect(initialLibraryId) {
        if (initialLibraryId != null) {
            viewModel.selectLibrary(initialLibraryId)
            onConsumeInitialLibraryId()
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Library") },
                actions = {
                    IconButton(onClick = { showFilterSheet = true }) {
                        Icon(Icons.Rounded.FilterList, contentDescription = "Filter & sort")
                    }
                },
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
                    selected = filter.tab == LibraryTab.SERIES,
                    onClick = { viewModel.selectTab(LibraryTab.SERIES) },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Series") }
                SegmentedButton(
                    selected = filter.tab == LibraryTab.WORKS,
                    onClick = { viewModel.selectTab(LibraryTab.WORKS) },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Works") }
            }

            if (filter.tab == LibraryTab.WORKS) {
                // Collect only the active tab's pager so the inactive tab does not fetch pages.
                val works = viewModel.worksPaging.collectAsLazyPagingItems()
                val refresh = works.loadState.refresh
                when {
                    works.itemCount == 0 && refresh is LoadState.Loading -> ExpressiveLoadingState()
                    works.itemCount == 0 && refresh is LoadState.Error -> ErrorRetryState(
                        message = refresh.error.localizedMessage ?: "Failed to load works",
                        onRetry = { works.retry() },
                    )

                    works.itemCount == 0 -> EmptyState(
                        icon = Icons.Rounded.AutoStories,
                        title = "No matching works",
                        subtitle = "Try clearing your active library or status filters.",
                    )

                    else -> PullToRefreshBox(
                        isRefreshing = refresh is LoadState.Loading,
                        onRefresh = { works.refresh() },
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        LazyVerticalGrid(
                            columns = GridCells.Adaptive(minSize = 132.dp),
                            contentPadding = PaddingValues(16.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            if (refresh is LoadState.Error) {
                                item(
                                    key = "works-refresh-error",
                                    span = { GridItemSpan(maxLineSpan) },
                                    contentType = "refresh-error",
                                ) {
                                    InlineErrorRow(
                                        message = refresh.error.localizedMessage ?: "Failed to refresh works",
                                        onRetry = { works.retry() },
                                    )
                                }
                            }
                            items(
                                count = works.itemCount,
                                key = works.itemKey { it.effectiveId },
                                contentType = works.itemContentType { "work" },
                            ) { idx ->
                                val item = works[idx] ?: return@items
                                CoverCard(
                                    title = item.title,
                                    subtitle = item.author ?: item.seriesTitle,
                                    coverUrl = item.resolveCoverUrl(viewModel.baseUrl),
                                    badgeText = item.mediaType,
                                    progressFraction = item.progress?.displayFraction,
                                    onClick = { onOpenWork(item.effectiveId) },
                                )
                            }
                            pagingAppendFooter(
                                loadState = works.loadState.append,
                                onRetry = { works.retry() },
                            )
                        }
                    }
                }
            } else {
                val series = viewModel.seriesPaging.collectAsLazyPagingItems()
                val refresh = series.loadState.refresh
                when {
                    series.itemCount == 0 && refresh is LoadState.Loading -> ExpressiveLoadingState()
                    series.itemCount == 0 && refresh is LoadState.Error -> ErrorRetryState(
                        message = refresh.error.localizedMessage ?: "Failed to load series",
                        onRetry = { series.retry() },
                    )

                    series.itemCount == 0 -> EmptyState(
                        icon = Icons.Rounded.AutoStories,
                        title = "No series yet",
                        subtitle = "Grouped series appear here automatically after scanning.",
                    )

                    else -> PullToRefreshBox(
                        isRefreshing = refresh is LoadState.Loading,
                        onRefresh = { series.refresh() },
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        LazyVerticalGrid(
                            columns = GridCells.Adaptive(minSize = 132.dp),
                            contentPadding = PaddingValues(16.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            if (refresh is LoadState.Error) {
                                item(
                                    key = "series-refresh-error",
                                    span = { GridItemSpan(maxLineSpan) },
                                    contentType = "refresh-error",
                                ) {
                                    InlineErrorRow(
                                        message = refresh.error.localizedMessage ?: "Failed to refresh series",
                                        onRetry = { series.retry() },
                                    )
                                }
                            }
                            items(
                                count = series.itemCount,
                                key = series.itemKey { it.id },
                                contentType = series.itemContentType { "series" },
                            ) { idx ->
                                val item = series[idx] ?: return@items
                                CoverCard(
                                    title = item.title,
                                    subtitle = "${item.workCount} works",
                                    coverUrl = item.resolveCoverUrl(viewModel.baseUrl),
                                    badgeText = item.mediaTypes.firstOrNull(),
                                    progressFraction = null,
                                    onClick = { onOpenSeries(item.id) },
                                )
                            }
                            pagingAppendFooter(
                                loadState = series.loadState.append,
                                onRetry = { series.retry() },
                            )
                        }
                    }
                }
            }
        }
    }

    if (showFilterSheet) {
        ModalBottomSheet(onDismissRequest = { showFilterSheet = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Text("Filter & Sort", style = MaterialTheme.typography.titleLarge)

                if (libraries.isNotEmpty()) {
                    Text("Library", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        FilterChip(
                            selected = filter.libraryId == null,
                            onClick = { viewModel.updateFilter { it.copy(libraryId = null) } },
                            label = { Text("All") },
                        )
                        libraries.forEach { lib ->
                            FilterChip(
                                selected = filter.libraryId == lib.id,
                                onClick = { viewModel.updateFilter { it.copy(libraryId = lib.id) } },
                                label = { Text(lib.name) },
                            )
                        }
                    }
                }

                Text("Media Type", style = MaterialTheme.typography.labelLarge)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    MEDIA_TYPE_OPTIONS.forEach { (value, label) ->
                        FilterChip(
                            selected = filter.mediaType == value,
                            onClick = { viewModel.updateFilter { it.copy(mediaType = value) } },
                            label = { Text(label) },
                        )
                    }
                }

                if (filter.tab == LibraryTab.WORKS) {
                    Text("Status", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        STATUS_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filter.status == value,
                                onClick = { viewModel.updateFilter { it.copy(status = value) } },
                                label = { Text(label) },
                            )
                        }
                    }
                }

                Text("Sort", style = MaterialTheme.typography.labelLarge)
                val sortOptions = if (filter.tab == LibraryTab.SERIES) SERIES_SORT_OPTIONS else WORKS_SORT_OPTIONS
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    sortOptions.forEach { (value, label) ->
                        FilterChip(
                            selected = filter.sort == value,
                            onClick = { viewModel.updateFilter { it.copy(sort = value) } },
                            label = { Text(label) },
                        )
                    }
                }
            }
        }
    }
}

/**
 * Full-span Paging 3 append footer: shows an expressive loading indicator while the next page is
 * fetched and an inline retry row when appending fails, so the already-loaded grid stays visible.
 */
private fun LazyGridScope.pagingAppendFooter(
    loadState: LoadState,
    onRetry: () -> Unit,
) {
    when (loadState) {
        is LoadState.Loading -> item(
            key = "paging-append-loading",
            span = { GridItemSpan(maxLineSpan) },
            contentType = "append-loading",
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 16.dp),
                contentAlignment = Alignment.Center,
            ) {
                LoadingIndicator(modifier = Modifier.size(32.dp))
            }
        }

        is LoadState.Error -> item(
            key = "paging-append-error",
            span = { GridItemSpan(maxLineSpan) },
            contentType = "append-error",
        ) {
            InlineErrorRow(
                message = loadState.error.localizedMessage ?: "Failed to load more",
                onRetry = onRetry,
                modifier = Modifier.padding(vertical = 8.dp),
            )
        }

        is LoadState.NotLoading -> Unit
    }
}
