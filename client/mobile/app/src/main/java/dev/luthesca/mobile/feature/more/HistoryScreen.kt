package dev.luthesca.mobile.feature.more

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.DeleteSweep
import androidx.compose.material.icons.rounded.History
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.HistoryEntryDto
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
data class HistoryUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val items: ImmutableList<HistoryEntryDto> = persistentListOf(),
    val message: String? = null,
)

@HiltViewModel
class HistoryViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    private val _state = MutableStateFlow(HistoryUiState())
    val state: StateFlow<HistoryUiState> = _state.asStateFlow()
    private var loadJob: Job? = null
    private var actionJob: Job? = null

    init { load() }

    fun load() {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(loading = it.items.isEmpty(), error = null) }
            try {
                val list = repository.history()
                _state.update { it.copy(loading = false, items = list.toImmutableList()) }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(loading = false, error = repository.formatError(e)) }
            }
        }
    }

    fun deleteEntry(workId: String) {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.deleteHistoryEntry(workId)
                _state.update { it.copy(message = "History entry removed") }
                load()
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(message = repository.formatError(e)) }
            }
        }
    }

    fun clearAll() {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.clearHistory()
                _state.update { it.copy(message = "Reading history cleared") }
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
fun HistoryScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: HistoryViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }
    var showClearConfirm by remember { mutableStateOf(false) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = { Text("History") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
                actions = {
                    if (state.items.isNotEmpty()) {
                        IconButton(onClick = { showClearConfirm = true }) {
                            Icon(Icons.Rounded.DeleteSweep, contentDescription = "Clear all history")
                        }
                    }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error.orEmpty(), viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(
                icon = Icons.Rounded.History,
                title = "No reading history",
                subtitle = "Works you open will appear here.",
                modifier = Modifier.padding(pad),
            )

            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(
                    items = state.items,
                    key = { it.effectiveWorkId + (it.updatedAt ?: 0L) },
                    contentType = { "history-row" },
                ) { entry ->
                    val fraction = ((entry.totalPct ?: entry.pct) ?: 0.0).coerceIn(0.0, 1.0)
                    val pct = (fraction * 100).toInt()
                    val completed = fraction >= 0.995
                    ListItem(
                        headlineContent = { Text(entry.effectiveTitle) },
                        supportingContent = {
                            Text(
                                if (completed) {
                                    "Completed • Chapter ${entry.chapterIdx}"
                                } else {
                                    "Chapter ${entry.chapterIdx} • $pct%"
                                },
                            )
                        },
                        leadingContent = if (completed) {
                            {
                                Icon(
                                    imageVector = Icons.Rounded.CheckCircle,
                                    contentDescription = "Completed",
                                    tint = MaterialTheme.colorScheme.primary,
                                )
                            }
                        } else {
                            null
                        },
                        trailingContent = {
                            IconButton(onClick = { viewModel.deleteEntry(entry.effectiveWorkId) }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Remove from history")
                            }
                        },
                        modifier = Modifier.clickable(role = Role.Button) {
                            onOpenWork(entry.effectiveWorkId)
                        },
                    )
                    HorizontalDivider()
                }
            }
        }
    }

    if (showClearConfirm) {
        AlertDialog(
            onDismissRequest = { showClearConfirm = false },
            title = { Text("Clear reading history?") },
            text = {
                Text("This removes every history entry. Reading progress and bookmarks are kept.")
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showClearConfirm = false
                        viewModel.clearAll()
                    },
                ) {
                    Text("Clear history", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { showClearConfirm = false }) { Text("Cancel") }
            },
        )
    }
}
