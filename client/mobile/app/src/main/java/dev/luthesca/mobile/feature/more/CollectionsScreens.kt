package dev.luthesca.mobile.feature.more

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.CollectionDetailResponse
import dev.luthesca.mobile.core.network.dto.CollectionDto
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
data class CollectionsUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val items: ImmutableList<CollectionDto> = persistentListOf(),
    val message: String? = null,
)

@HiltViewModel
class CollectionsViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    private val _state = MutableStateFlow(CollectionsUiState())
    val state: StateFlow<CollectionsUiState> = _state.asStateFlow()
    private var loadJob: Job? = null
    private var actionJob: Job? = null

    init { load() }

    fun load() {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(loading = it.items.isEmpty(), error = null) }
            try {
                val list = repository.collections()
                _state.update { it.copy(loading = false, items = list.toImmutableList()) }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(loading = false, error = repository.formatError(e)) }
            }
        }
    }

    fun create(name: String, description: String?) {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.createCollection(name.trim(), description?.trim()?.ifBlank { null })
                _state.update { it.copy(message = "Collection created") }
                load()
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(message = repository.formatError(e)) }
            }
        }
    }

    fun delete(id: String) {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.deleteCollection(id)
                _state.update { it.copy(message = "Collection deleted") }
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
fun CollectionsScreen(
    onBack: () -> Unit,
    onOpenCollection: (String) -> Unit,
    viewModel: CollectionsViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }
    var showCreate by rememberSaveable { mutableStateOf(false) }
    var name by rememberSaveable { mutableStateOf("") }
    var desc by rememberSaveable { mutableStateOf("") }
    var pendingDelete by remember { mutableStateOf<CollectionDto?>(null) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = { Text("Collections") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
        floatingActionButton = {
            FloatingActionButton(onClick = { showCreate = true }) {
                Icon(Icons.Rounded.Add, contentDescription = "New collection")
            }
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error.orEmpty(), viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(
                icon = Icons.Rounded.CollectionsBookmark,
                title = "No collections",
                subtitle = "Tap + to organize works into custom lists.",
                modifier = Modifier.padding(pad),
            )

            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(
                    items = state.items,
                    key = { it.id },
                    contentType = { "collection-row" },
                ) { col ->
                    ListItem(
                        headlineContent = { Text(col.name) },
                        supportingContent = {
                            val sub = buildString {
                                append("${col.itemCount} items")
                                if (!col.description.isNullOrBlank()) append(" • ${col.description}")
                            }
                            Text(sub)
                        },
                        trailingContent = {
                            IconButton(onClick = { pendingDelete = col }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Delete collection ${col.name}")
                            }
                        },
                        modifier = Modifier.clickable(role = Role.Button) { onOpenCollection(col.id) },
                    )
                    HorizontalDivider()
                }
            }
        }
    }

    if (showCreate) {
        AlertDialog(
            onDismissRequest = { showCreate = false },
            title = { Text("New collection") },
            text = {
                Column(
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier
                        .verticalScroll(rememberScrollState())
                        .imePadding(),
                ) {
                    OutlinedTextField(
                        value = name,
                        onValueChange = { name = it },
                        label = { Text("Name") },
                        singleLine = true,
                    )
                    OutlinedTextField(
                        value = desc,
                        onValueChange = { desc = it },
                        label = { Text("Description (optional)") },
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        if (name.isNotBlank()) {
                            viewModel.create(name, desc)
                            name = ""
                            desc = ""
                            showCreate = false
                        }
                    },
                ) { Text("Create") }
            },
            dismissButton = {
                TextButton(onClick = { showCreate = false }) { Text("Cancel") }
            },
        )
    }

    pendingDelete?.let { col ->
        AlertDialog(
            onDismissRequest = { pendingDelete = null },
            title = { Text("Delete collection?") },
            text = {
                Text("Delete \"${col.name}\"? Works stay in your library; only this custom list is removed.")
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingDelete = null
                        viewModel.delete(col.id)
                    },
                ) {
                    Text("Delete", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDelete = null }) { Text("Cancel") }
            },
        )
    }
}

@Immutable
data class CollectionDetailUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val detail: CollectionDetailResponse? = null,
    val message: String? = null,
)

@HiltViewModel
class CollectionDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    private val _state = MutableStateFlow(CollectionDetailUiState())
    val state: StateFlow<CollectionDetailUiState> = _state.asStateFlow()
    private var loadJob: Job? = null
    private var actionJob: Job? = null

    fun load(id: String) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(loading = it.detail == null, error = null) }
            try {
                val d = repository.collectionDetail(id)
                _state.update { it.copy(loading = false, detail = d) }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(loading = false, error = repository.formatError(e)) }
            }
        }
    }

    fun moveItem(collectionId: String, fromIndex: Int, toIndex: Int) {
        val current = _state.value.detail ?: return
        if (toIndex !in current.items.indices) return
        val mutable = current.items.toMutableList()
        val moved = mutable.removeAt(fromIndex)
        mutable.add(toIndex, moved)
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.updateCollection(collectionId, items = mutable.map { it.collectionItemKey })
                load(collectionId)
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(message = repository.formatError(e)) }
            }
        }
    }

    fun removeItem(collectionId: String, itemKey: String) {
        val current = _state.value.detail ?: return
        val remaining = current.items.filterNot { it.collectionItemKey == itemKey }.map { it.collectionItemKey }
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.updateCollection(collectionId, items = remaining)
                _state.update { it.copy(message = "Removed from collection") }
                load(collectionId)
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
fun CollectionDetailScreen(
    collectionId: String,
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    onOpenAo3Work: (String) -> Unit = {},
    viewModel: CollectionDetailViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }
    LaunchedEffect(collectionId) { viewModel.load(collectionId) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = { Text(state.detail?.collection?.name ?: "Collection") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(
                state.error.orEmpty(),
                { viewModel.load(collectionId) },
                Modifier.padding(pad),
            )

            state.detail != null -> {
                val items = state.detail!!.items
                if (items.isEmpty()) {
                    EmptyState(
                        icon = Icons.Rounded.CollectionsBookmark,
                        title = "Empty collection",
                        subtitle = "Add works from any Work Detail screen.",
                        modifier = Modifier.padding(pad),
                    )
                } else {
                    LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                        itemsIndexed(
                            items = items,
                            key = { _, w -> w.collectionItemKey },
                            contentType = { _, _ -> "collection-item" },
                        ) { idx, work ->
                            ListItem(
                                headlineContent = { Text(work.title) },
                                supportingContent = {
                                    Text(
                                        listOfNotNull(
                                            if (work.isAo3Item) "AO3" else null,
                                            work.author ?: work.mediaType,
                                        ).joinToString(" · "),
                                    )
                                },
                                trailingContent = {
                                    Row {
                                        IconButton(
                                            enabled = idx > 0,
                                            onClick = { viewModel.moveItem(collectionId, idx, idx - 1) },
                                        ) { Icon(Icons.Rounded.ArrowUpward, "Move up") }
                                        IconButton(
                                            enabled = idx < items.lastIndex,
                                            onClick = { viewModel.moveItem(collectionId, idx, idx + 1) },
                                        ) { Icon(Icons.Rounded.ArrowDownward, "Move down") }
                                        IconButton(
                                            onClick = { viewModel.removeItem(collectionId, work.collectionItemKey) },
                                        ) { Icon(Icons.Rounded.Delete, "Remove from collection") }
                                    }
                                },
                                modifier = Modifier.clickable(role = Role.Button) {
                                    val ao3Id = work.resolvedAo3WorkId
                                    if (work.isAo3Item && ao3Id != null) {
                                        onOpenAo3Work(ao3Id)
                                    } else {
                                        onOpenWork(work.effectiveId)
                                    }
                                },
                            )
                            HorizontalDivider()
                        }
                    }
                }
            }
        }
    }
}
