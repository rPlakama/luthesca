package dev.luthesca.mobile.feature.home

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
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.AssistChip
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.luthesca.mobile.core.network.dto.Ao3ContinueItemDto
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.LibraryDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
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

data class HomeUiState(
    val isLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val error: String? = null,
    val baseUrl: String = "",
    val accountName: String = "",
    val libraries: List<LibraryDto> = emptyList(),
    val continueReading: List<WorkSummaryDto> = emptyList(),
    val ao3Continue: List<Ao3ContinueItemDto> = emptyList(),
    val recentlyAdded: List<WorkSummaryDto> = emptyList(),
)

@HiltViewModel
class HomeViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {

    private val _state = MutableStateFlow(HomeUiState(baseUrl = store.cachedUrl.orEmpty()))
    val state: StateFlow<HomeUiState> = _state.asStateFlow()

    init {
        load(initial = true)
    }

    fun load(initial: Boolean = false) {
        viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = initial && it.continueReading.isEmpty() && it.recentlyAdded.isEmpty(),
                    isRefreshing = !initial,
                    error = null,
                    baseUrl = store.cachedUrl.orEmpty(),
                )
            }
            runCatching {
                val force = !initial
                val meDeferred = async { runCatching { repository.clientMe(forceRefresh = force) }.getOrNull() }
                val libsDeferred = async { runCatching { repository.libraries(forceRefresh = force) }.getOrDefault(emptyList()) }
                val contDeferred = async { runCatching { repository.continueReading(forceRefresh = force) }.getOrDefault(emptyList()) }
                val recentDeferred = async { repository.works(sort = "added", limit = 20, forceRefresh = force).items }

                val me = meDeferred.await()
                val ao3Cont = if (me?.features?.ao3Enabled == true) {
                    runCatching { repository.ao3Continue(forceRefresh = force) }.getOrDefault(emptyList())
                } else {
                    emptyList()
                }
                val libs = libsDeferred.await().ifEmpty { me?.libraries.orEmpty() }
                val cont = contDeferred.await()
                val recent = recentDeferred.await()
                _state.update {
                    it.copy(
                        isLoading = false,
                        isRefreshing = false,
                        accountName = me?.account?.label.orEmpty(),
                        libraries = libs,
                        continueReading = cont,
                        ao3Continue = ao3Cont,
                        recentlyAdded = recent,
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
}

@Composable
fun HomeScreen(
    onOpenWork: (String) -> Unit,
    onResumeWork: (WorkSummaryDto) -> Unit,
    onSelectLibrary: (String) -> Unit,
    onOpenAo3Work: (String) -> Unit = {},
    onResumeAo3Work: (String, Int) -> Unit = { _, _ -> },
    viewModel: HomeViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

    Scaffold(
        modifier = Modifier.nestedScroll(scrollBehavior.nestedScrollConnection),
        topBar = {
            LargeTopAppBar(
                title = {
                    Column {
                        Text(
                            text = if (state.accountName.isNotBlank()) "Hi, ${state.accountName}" else "Luthesca",
                            style = MaterialTheme.typography.headlineMedium,
                        )
                    }
                },
                scrollBehavior = scrollBehavior,
            )
        },
    ) { innerPadding ->
        when {
            state.isLoading -> ExpressiveLoadingState(
                modifier = Modifier.padding(innerPadding),
                label = "Loading your shelves…",
            )

            state.error != null && state.continueReading.isEmpty() && state.recentlyAdded.isEmpty() -> {
                ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.load(initial = true) },
                    modifier = Modifier.padding(innerPadding),
                )
            }

            else -> {
                PullToRefreshBox(
                    isRefreshing = state.isRefreshing,
                    onRefresh = { viewModel.load(initial = false) },
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(innerPadding),
                ) {
                    val groupedContinue = remember(state.continueReading, state.libraries) {
                        val libNames = state.libraries.associate { it.id to it.name }
                        if (state.libraries.size <= 1) {
                            listOf("Continue reading" to state.continueReading)
                        } else {
                            state.continueReading.groupBy { it.libraryId }.entries.map { (libId, works) ->
                                val label = libNames[libId]?.let { "Continue reading ($it)" } ?: "Continue reading"
                                label to works
                            }
                        }
                    }
                    LazyColumn(
                        contentPadding = PaddingValues(bottom = 32.dp),
                        verticalArrangement = Arrangement.spacedBy(24.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        if (state.libraries.isNotEmpty()) {
                            item {
                                LazyRow(
                                    contentPadding = PaddingValues(horizontal = 16.dp),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    items(state.libraries, key = { it.id }) { lib ->
                                        AssistChip(
                                            onClick = { onSelectLibrary(lib.id) },
                                            label = {
                                                val count = lib.workCount?.let { " ($it)" }.orEmpty()
                                                Text("${lib.name}$count")
                                            },
                                        )
                                    }
                                }
                            }
                        }

                        if (state.continueReading.isNotEmpty()) {
                            groupedContinue.forEach { (shelfTitle, shelfWorks) ->
                                item(key = "continue-$shelfTitle", contentType = "continue-shelf") {
                                    SectionHeader(title = shelfTitle)
                                    LazyRow(
                                        contentPadding = PaddingValues(horizontal = 16.dp),
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        items(shelfWorks, key = { it.id }, contentType = { "continue-card" }) { work ->
                                            Column(
                                                modifier = Modifier.width(152.dp),
                                                verticalArrangement = Arrangement.spacedBy(6.dp),
                                            ) {
                                                CoverCard(
                                                    title = work.title,
                                                    subtitle = work.seriesTitle ?: work.author,
                                                    coverUrl = work.resolveCoverUrl(state.baseUrl),
                                                    badgeText = work.mediaType,
                                                    progressFraction = work.progress?.displayFraction,
                                                    onClick = { onOpenWork(work.id) },
                                                )
                                                Row(
                                                    modifier = Modifier.fillMaxWidth(),
                                                    horizontalArrangement = Arrangement.SpaceBetween,
                                                    verticalAlignment = Alignment.CenterVertically,
                                                ) {
                                                    val pct = ((work.progress?.displayFraction ?: 0f) * 100).toInt()
                                                    Text(
                                                        text = if (pct > 0) "$pct% read" else "Resume",
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    )
                                                    FilledTonalIconButton(
                                                        onClick = { onResumeWork(work) },
                                                    ) {
                                                        Icon(Icons.Rounded.PlayArrow, contentDescription = "Resume")
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if (state.ao3Continue.isNotEmpty()) {
                            item(key = "continue-ao3", contentType = "continue-shelf") {
                                SectionHeader(title = "Continue reading (AO3)")
                                LazyRow(
                                    contentPadding = PaddingValues(horizontal = 16.dp),
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    items(state.ao3Continue, key = { "ao3-${it.progress.workId}" }, contentType = { "ao3-continue" }) { item ->
                                        Column(
                                            modifier = Modifier.width(152.dp),
                                            verticalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            CoverCard(
                                                title = item.title,
                                                subtitle = item.authors.joinToString(", ").ifBlank { null },
                                                coverUrl = null,
                                                badgeText = "AO3",
                                                progressFraction = item.progress.pct.toFloat().coerceIn(0f, 1f),
                                                onClick = { onOpenAo3Work(item.progress.workId) },
                                            )
                                            Row(
                                                modifier = Modifier.fillMaxWidth(),
                                                horizontalArrangement = Arrangement.SpaceBetween,
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                Text(
                                                    text = "Ch. ${item.progress.chapterIdx}",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                                FilledTonalIconButton(
                                                    onClick = { onResumeAo3Work(item.progress.workId, item.progress.chapterIdx) },
                                                ) {
                                                    Icon(Icons.Rounded.PlayArrow, contentDescription = "Resume AO3")
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if (state.recentlyAdded.isNotEmpty()) {
                            item {
                                SectionHeader(title = "Recently added")
                                LazyRow(
                                    contentPadding = PaddingValues(horizontal = 16.dp),
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    items(state.recentlyAdded, key = { it.id }) { work ->
                                        CoverCard(
                                            title = work.title,
                                            subtitle = work.author ?: work.seriesTitle,
                                            coverUrl = work.resolveCoverUrl(state.baseUrl),
                                            badgeText = work.mediaType,
                                            progressFraction = work.progress?.displayFraction,
                                            onClick = { onOpenWork(work.id) },
                                            modifier = Modifier.width(140.dp),
                                        )
                                    }
                                }
                            }
                        }

                        if (state.continueReading.isEmpty() && state.recentlyAdded.isEmpty()) {
                            item {
                                EmptyState(
                                    icon = Icons.Rounded.AutoStories,
                                    title = "Your library is empty",
                                    subtitle = "Add works on your Luthesca server and run a library scan.",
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
private fun SectionHeader(title: String) {
    Text(
        text = title,
        style = MaterialTheme.typography.titleLarge,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
    )
}
