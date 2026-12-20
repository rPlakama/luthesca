package dev.luthesca.mobile.feature.library

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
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
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

enum class LibraryTab { SERIES, WORKS }

data class LibraryFilter(
    val tab: LibraryTab = LibraryTab.SERIES,
    val libraryId: String? = null,
    val mediaType: String? = null,
    val status: String? = null,
    val sort: String = "updated",
)

private val MEDIA_TYPE_OPTIONS = listOf(null to "All", "manga" to "Manga", "novel" to "Novel", "book" to "Book")
private val STATUS_OPTIONS = listOf(null to "All", "unread" to "Unread", "reading" to "Reading", "completed" to "Done")
private val WORKS_SORT_OPTIONS = listOf("updated" to "Updated", "title" to "Title", "added" to "Added", "series" to "Series")
private val SERIES_SORT_OPTIONS = listOf("updated" to "Updated", "title" to "Title")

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

    private val _libraries = MutableStateFlow<List<LibraryDto>>(emptyList())
    val libraries: StateFlow<List<LibraryDto>> = _libraries.asStateFlow()

    val baseUrl: String get() = store.cachedUrl.orEmpty()

    val worksPaging: Flow<PagingData<WorkSummaryDto>> = _filter
        .flatMapLatest { f ->
            Pager(PagingConfig(pageSize = 40, initialLoadSize = 40)) {
                WorksCursorPagingSource(repository, f)
            }.flow
        }
        .cachedIn(viewModelScope)

    val seriesPaging: Flow<PagingData<SeriesSummaryDto>> = _filter
        .flatMapLatest { f ->
            Pager(PagingConfig(pageSize = 40, initialLoadSize = 40)) {
                SeriesCursorPagingSource(repository, f)
            }.flow
        }
        .cachedIn(viewModelScope)

    init {
        viewModelScope.launch {
            runCatching { repository.libraries() }.onSuccess { _libraries.value = it }
        }
    }

    fun updateFilter(transform: (LibraryFilter) -> LibraryFilter) {
        _filter.update(transform)
    }

    fun selectLibrary(libraryId: String?) {
        _filter.update { it.copy(libraryId = libraryId) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(
    initialLibraryId: String? = null,
    onOpenWork: (String) -> Unit,
    onOpenSeries: (String) -> Unit,
    viewModel: LibraryViewModel = hiltViewModel(),
) {
    val filter by viewModel.filter.collectAsStateWithLifecycle()
    val libraries by viewModel.libraries.collectAsStateWithLifecycle()
    val works = viewModel.worksPaging.collectAsLazyPagingItems()
    val series = viewModel.seriesPaging.collectAsLazyPagingItems()
    var showFilterSheet by remember { mutableStateOf(false) }

    androidx.compose.runtime.LaunchedEffect(initialLibraryId) {
        if (initialLibraryId != null) {
            viewModel.selectLibrary(initialLibraryId)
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
                    onClick = { viewModel.updateFilter { it.copy(tab = LibraryTab.SERIES) } },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Series") }
                SegmentedButton(
                    selected = filter.tab == LibraryTab.WORKS,
                    onClick = { viewModel.updateFilter { it.copy(tab = LibraryTab.WORKS) } },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Works") }
            }

            if (filter.tab == LibraryTab.WORKS) {
                when (val refresh = works.loadState.refresh) {
                    is LoadState.Loading -> ExpressiveLoadingState()
                    is LoadState.Error -> ErrorRetryState(
                        message = refresh.error.localizedMessage ?: "Failed to load works",
                        onRetry = { works.retry() },
                    )

                    else -> if (works.itemCount == 0) {
                        EmptyState(
                            icon = Icons.Rounded.AutoStories,
                            title = "No matching works",
                            subtitle = "Try clearing your active library or status filters.",
                        )
                    } else {
                        LazyVerticalGrid(
                            columns = GridCells.Adaptive(minSize = 132.dp),
                            contentPadding = PaddingValues(16.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            items(
                                count = works.itemCount,
                                key = works.itemKey { it.id },
                                contentType = works.itemContentType { "work" },
                            ) { idx ->
                                val item = works[idx] ?: return@items
                                CoverCard(
                                    title = item.title,
                                    subtitle = item.author ?: item.seriesTitle,
                                    coverUrl = item.resolveCoverUrl(viewModel.baseUrl),
                                    badgeText = item.mediaType,
                                    progressFraction = item.progress?.displayFraction,
                                    onClick = { onOpenWork(item.id) },
                                )
                            }
                        }
                    }
                }
            } else {
                when (val refresh = series.loadState.refresh) {
                    is LoadState.Loading -> ExpressiveLoadingState()
                    is LoadState.Error -> ErrorRetryState(
                        message = refresh.error.localizedMessage ?: "Failed to load series",
                        onRetry = { series.retry() },
                    )

                    else -> if (series.itemCount == 0) {
                        EmptyState(
                            icon = Icons.Rounded.AutoStories,
                            title = "No series yet",
                            subtitle = "Grouped series appear here automatically after scanning.",
                        )
                    } else {
                        LazyVerticalGrid(
                            columns = GridCells.Adaptive(minSize = 132.dp),
                            contentPadding = PaddingValues(16.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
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
                            selected = filter.sort == value || (filter.tab == LibraryTab.SERIES && value == "updated" && filter.sort != "title"),
                            onClick = { viewModel.updateFilter { it.copy(sort = value) } },
                            label = { Text(label) },
                        )
                    }
                }
            }
        }
    }
}
