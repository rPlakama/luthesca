package dev.luthesca.mobile.feature.more

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Bookmark
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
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
data class BookmarksUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val items: ImmutableList<BookmarkDto> = persistentListOf(),
    val message: String? = null,
)

@HiltViewModel
class BookmarksViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    private val _state = MutableStateFlow(BookmarksUiState())
    val state: StateFlow<BookmarksUiState> = _state.asStateFlow()
    private var loadJob: Job? = null
    private var deleteJob: Job? = null

    init { load() }

    fun load() {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(loading = it.items.isEmpty(), error = null) }
            try {
                val list = repository.bookmarks()
                _state.update { it.copy(loading = false, items = list.toImmutableList()) }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(loading = false, error = repository.formatError(e)) }
            }
        }
    }

    fun delete(id: String) {
        deleteJob?.cancel()
        deleteJob = viewModelScope.launch {
            try {
                repository.deleteBookmark(id)
                _state.update { it.copy(message = "Bookmark removed") }
                load()
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(message = repository.formatError(e)) }
            }
        }
    }

    fun consumeMessage() {
        _state.update { it.copy(message = null) }
    }
}

@Composable
fun BookmarksScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: BookmarksViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = { Text("Bookmarks") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error.orEmpty(), viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(
                icon = Icons.Rounded.Bookmark,
                title = "No bookmarks",
                subtitle = "Save bookmarks from a work detail page or inside the reader.",
                modifier = Modifier.padding(pad),
            )

            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(
                    items = state.items,
                    key = { it.id },
                    contentType = { "bookmark-row" },
                ) { bm ->
                    ListItem(
                        headlineContent = { Text(bm.label?.ifBlank { null } ?: bm.workTitle ?: bm.workId) },
                        supportingContent = { Text("Chapter ${bm.chapterIdx} • Page ${bm.pageIdx + 1}") },
                        trailingContent = {
                            IconButton(onClick = { viewModel.delete(bm.id) }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Delete bookmark")
                            }
                        },
                        modifier = Modifier.clickable(role = Role.Button) { onOpenWork(bm.workId) },
                    )
                    HorizontalDivider()
                }
            }
        }
    }
}
