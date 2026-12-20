package dev.luthesca.mobile.feature.more

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Logout
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Bookmark
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.DeleteSweep
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FloatingActionButton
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
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentials
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import dev.luthesca.mobile.core.network.dto.CollectionDetailResponse
import dev.luthesca.mobile.core.network.dto.CollectionDto
import dev.luthesca.mobile.core.network.dto.HistoryEntryDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

@HiltViewModel
class MoreHubViewModel @Inject constructor(
    private val store: ServerCredentialsStore,
    private val syncManager: ProgressSyncManager,
) : ViewModel() {
    val credentialsFlow = store.credentialsFlow
    val pendingSyncCount = syncManager.pendingCountFlow

    fun drainNow() {
        viewModelScope.launch { syncManager.drainOutbox() }
    }
}

@Composable
fun MoreScreen(
    onOpenLikes: () -> Unit,
    onOpenBookmarks: () -> Unit,
    onOpenCollections: () -> Unit,
    onOpenHistory: () -> Unit,
    onOpenTranslations: () -> Unit = {},
    onOpenSettings: () -> Unit,
    viewModel: MoreHubViewModel = hiltViewModel(),
) {
    val creds by viewModel.credentialsFlow.collectAsState(initial = null)
    val pendingCount by viewModel.pendingSyncCount.collectAsState(initial = 0)

    Scaffold(topBar = { TopAppBar(title = { Text("More") }) }) { innerPadding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            item {
                AccountSummaryCard(creds = creds, pendingCount = pendingCount, onSync = viewModel::drainNow)
            }
            item {
                ListItem(
                    headlineContent = { Text("Likes") },
                    supportingContent = { Text("Your favorited works") },
                    leadingContent = { Icon(Icons.Rounded.Favorite, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenLikes),
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("Bookmarks") },
                    supportingContent = { Text("Saved reading positions") },
                    leadingContent = { Icon(Icons.Rounded.Bookmark, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenBookmarks),
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("Collections") },
                    supportingContent = { Text("Custom reading lists") },
                    leadingContent = { Icon(Icons.Rounded.CollectionsBookmark, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenCollections),
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("History") },
                    supportingContent = { Text("Recent reading sessions") },
                    leadingContent = { Icon(Icons.Rounded.History, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenHistory),
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("Translations") },
                    supportingContent = { Text("Language settings, active jobs & translation history") },
                    leadingContent = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenTranslations),
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("Settings") },
                    supportingContent = { Text("Theme, dynamic color, server connection") },
                    leadingContent = { Icon(Icons.Rounded.Settings, contentDescription = null) },
                    modifier = Modifier.clickable(onClick = onOpenSettings),
                )
            }
        }
    }
}

@Composable
private fun AccountSummaryCard(
    creds: ServerCredentials?,
    pendingCount: Int,
    onSync: () -> Unit,
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
        modifier = Modifier
            .fillMaxWidth()
            .padding(16.dp),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = creds?.clientMe?.account?.label ?: "Connected",
                style = MaterialTheme.typography.titleLarge,
            )
            Text(
                text = creds?.serverUrl.orEmpty(),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            creds?.clientMe?.version?.let { ver ->
                Text(
                    text = "Server v$ver • ${creds.scopes.size} scopes",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            if (pendingCount > 0) {
                Row(
                    horizontalArrangement = Arrangement.SpaceBetween,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 8.dp),
                ) {
                    Text(
                        "$pendingCount progress update(s) queued offline",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.tertiary,
                    )
                    TextButton(onClick = onSync) {
                        Icon(Icons.Rounded.Sync, contentDescription = null)
                        Text("Sync")
                    }
                }
            }
        }
    }
}

// ── Likes ───────────────────────────────────────────────────────────────────────────────────────

@HiltViewModel
class LikesViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {
    data class UiState(val loading: Boolean = true, val error: String? = null, val works: List<WorkSummaryDto> = emptyList())

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()
    val baseUrl: String get() = store.cachedUrl.orEmpty()

    init { load() }

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = true, error = null) }
            runCatching { repository.likes() }
                .onSuccess { list -> _state.update { it.copy(loading = false, works = list) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = repository.formatError(e)) } }
        }
    }
}

@Composable
fun LikesScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: LikesViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Likes") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error!!, viewModel::load, Modifier.padding(pad))
            state.works.isEmpty() -> EmptyState(Icons.Rounded.Favorite, "No likes yet", "Tap the heart on any work to save it here.", Modifier.padding(pad))
            else -> LazyVerticalGrid(
                columns = GridCells.Adaptive(132.dp),
                contentPadding = PaddingValues(16.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.fillMaxSize().padding(pad),
            ) {
                items(state.works, key = { it.id }) { work ->
                    CoverCard(
                        title = work.title,
                        subtitle = work.author,
                        coverUrl = work.resolveCoverUrl(viewModel.baseUrl),
                        badgeText = work.mediaType,
                        progressFraction = work.progress?.displayFraction,
                        onClick = { onOpenWork(work.id) },
                    )
                }
            }
        }
    }
}

// ── Bookmarks ───────────────────────────────────────────────────────────────────────────────────

@HiltViewModel
class BookmarksViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    data class UiState(val loading: Boolean = true, val error: String? = null, val items: List<BookmarkDto> = emptyList())

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    init { load() }

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = true, error = null) }
            runCatching { repository.bookmarks() }
                .onSuccess { list -> _state.update { it.copy(loading = false, items = list) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = repository.formatError(e)) } }
        }
    }

    fun delete(id: String) {
        viewModelScope.launch {
            runCatching { repository.deleteBookmark(id) }.onSuccess { load() }
        }
    }
}

@Composable
fun BookmarksScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: BookmarksViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    Scaffold(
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
            state.error != null -> ErrorRetryState(state.error!!, viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(Icons.Rounded.Bookmark, "No bookmarks", "Save bookmarks from a work detail page or inside the reader.", Modifier.padding(pad))
            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(state.items, key = { it.id }) { bm ->
                    ListItem(
                        headlineContent = { Text(bm.label?.ifBlank { null } ?: bm.workTitle ?: bm.workId) },
                        supportingContent = { Text("Chapter ${bm.chapterIdx} • Page ${bm.pageIdx + 1}") },
                        trailingContent = {
                            IconButton(onClick = { viewModel.delete(bm.id) }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Delete")
                            }
                        },
                        modifier = Modifier.clickable { onOpenWork(bm.workId) },
                    )
                    HorizontalDivider()
                }
            }
        }
    }
}

// ── Collections ─────────────────────────────────────────────────────────────────────────────────

@HiltViewModel
class CollectionsViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    data class UiState(val loading: Boolean = true, val error: String? = null, val items: List<CollectionDto> = emptyList())

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    init { load() }

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = true, error = null) }
            runCatching { repository.collections() }
                .onSuccess { list -> _state.update { it.copy(loading = false, items = list) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = repository.formatError(e)) } }
        }
    }

    fun create(name: String, description: String?) {
        viewModelScope.launch {
            runCatching { repository.createCollection(name.trim(), description?.trim()?.ifBlank { null }) }
                .onSuccess { load() }
        }
    }

    fun delete(id: String) {
        viewModelScope.launch {
            runCatching { repository.deleteCollection(id) }.onSuccess { load() }
        }
    }
}

@Composable
fun CollectionsScreen(
    onBack: () -> Unit,
    onOpenCollection: (String) -> Unit,
    viewModel: CollectionsViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    var showCreate by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    var desc by remember { mutableStateOf("") }

    Scaffold(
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
            state.error != null -> ErrorRetryState(state.error!!, viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(Icons.Rounded.CollectionsBookmark, "No collections", "Tap + to organize works into custom lists.", Modifier.padding(pad))
            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(state.items, key = { it.id }) { col ->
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
                            IconButton(onClick = { viewModel.delete(col.id) }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Delete")
                            }
                        },
                        modifier = Modifier.clickable { onOpenCollection(col.id) },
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
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text("Name") }, singleLine = true)
                    OutlinedTextField(value = desc, onValueChange = { desc = it }, label = { Text("Description (optional)") })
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
}

@HiltViewModel
class CollectionDetailViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    data class UiState(val loading: Boolean = true, val error: String? = null, val detail: CollectionDetailResponse? = null)

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    fun load(id: String) {
        viewModelScope.launch {
            _state.update { it.copy(loading = true, error = null) }
            runCatching { repository.collectionDetail(id) }
                .onSuccess { d -> _state.update { it.copy(loading = false, detail = d) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = repository.formatError(e)) } }
        }
    }

    fun moveItem(collectionId: String, fromIndex: Int, toIndex: Int) {
        val current = _state.value.detail ?: return
        if (toIndex !in current.items.indices) return
        val mutable = current.items.toMutableList()
        val moved = mutable.removeAt(fromIndex)
        mutable.add(toIndex, moved)
        viewModelScope.launch {
            runCatching { repository.updateCollection(collectionId, items = mutable.map { it.collectionItemKey }) }
                .onSuccess { load(collectionId) }
        }
    }

    fun removeItem(collectionId: String, itemKey: String) {
        val current = _state.value.detail ?: return
        val remaining = current.items.filterNot { it.collectionItemKey == itemKey }.map { it.collectionItemKey }
        viewModelScope.launch {
            runCatching { repository.updateCollection(collectionId, items = remaining) }
                .onSuccess { load(collectionId) }
        }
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
    val state by viewModel.state.collectAsState()
    LaunchedEffect(collectionId) { viewModel.load(collectionId) }

    Scaffold(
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
            state.error != null -> ErrorRetryState(state.error!!, { viewModel.load(collectionId) }, Modifier.padding(pad))
            state.detail != null -> {
                val items = state.detail!!.items
                if (items.isEmpty()) {
                    EmptyState(Icons.Rounded.CollectionsBookmark, "Empty collection", "Add works from any Work Detail screen.", Modifier.padding(pad))
                } else {
                    LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                        itemsIndexed(items, key = { _, w -> w.collectionItemKey }) { idx, work ->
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
                                        IconButton(onClick = { viewModel.removeItem(collectionId, work.collectionItemKey) }) {
                                            Icon(Icons.Rounded.Delete, "Remove")
                                        }
                                    }
                                },
                                modifier = Modifier.clickable {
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

// ── History ─────────────────────────────────────────────────────────────────────────────────────

@HiltViewModel
class HistoryViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    data class UiState(val loading: Boolean = true, val error: String? = null, val items: List<HistoryEntryDto> = emptyList())

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    init { load() }

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = true, error = null) }
            runCatching { repository.history() }
                .onSuccess { list -> _state.update { it.copy(loading = false, items = list) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = repository.formatError(e)) } }
        }
    }

    fun deleteEntry(workId: String) {
        viewModelScope.launch {
            runCatching { repository.deleteHistoryEntry(workId) }.onSuccess { load() }
        }
    }

    fun clearAll() {
        viewModelScope.launch {
            runCatching { repository.clearHistory() }.onSuccess { load() }
        }
    }
}

@Composable
fun HistoryScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: HistoryViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsState()
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("History") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
                actions = {
                    if (state.items.isNotEmpty()) {
                        IconButton(onClick = viewModel::clearAll) {
                            Icon(Icons.Rounded.DeleteSweep, contentDescription = "Clear all history")
                        }
                    }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error!!, viewModel::load, Modifier.padding(pad))
            state.items.isEmpty() -> EmptyState(Icons.Rounded.History, "No reading history", "Works you open will appear here.", Modifier.padding(pad))
            else -> LazyColumn(modifier = Modifier.fillMaxSize().padding(pad)) {
                items(state.items, key = { it.effectiveWorkId + (it.updatedAt ?: 0L) }) { entry ->
                    val pct = (((entry.totalPct ?: entry.pct) ?: 0.0) * 100).toInt()
                    ListItem(
                        headlineContent = { Text(entry.effectiveTitle) },
                        supportingContent = { Text("Chapter ${entry.chapterIdx} • $pct%") },
                        trailingContent = {
                            IconButton(onClick = { viewModel.deleteEntry(entry.effectiveWorkId) }) {
                                Icon(Icons.Rounded.Delete, contentDescription = "Remove")
                            }
                        },
                        modifier = Modifier.clickable { onOpenWork(entry.effectiveWorkId) },
                    )
                    HorizontalDivider()
                }
            }
        }
    }
}

// ── Settings ────────────────────────────────────────────────────────────────────────────────────

@HiltViewModel
class SettingsViewModel @Inject constructor(
    private val store: ServerCredentialsStore,
    private val repository: LuthescaRepository,
) : ViewModel() {
    val uiPrefsFlow = store.uiPrefsFlow
    val credentialsFlow = store.credentialsFlow
    val isRustActive: Boolean get() = repository.isRustBackendActive

    private val _cacheStats = MutableStateFlow(dev.luthesca.mobile.core.rust.RustCacheStatsDto())
    val cacheStats: StateFlow<dev.luthesca.mobile.core.rust.RustCacheStatsDto> = _cacheStats.asStateFlow()

    init {
        refreshCacheStats()
    }

    fun refreshCacheStats() {
        viewModelScope.launch {
            _cacheStats.value = repository.cacheStats()
        }
    }

    fun clearCache(category: String = "all") {
        viewModelScope.launch {
            repository.clearCache(category)
            refreshCacheStats()
        }
    }

    fun setThemeMode(mode: AppThemeMode) {
        viewModelScope.launch { store.updateUiPrefs { it.copy(themeMode = mode) } }
    }

    fun setAmoledDark(enabled: Boolean) {
        viewModelScope.launch { store.updateUiPrefs { it.copy(amoledDark = enabled) } }
    }

    fun setDynamicColor(enabled: Boolean) {
        viewModelScope.launch { store.updateUiPrefs { it.copy(dynamicColor = enabled) } }
    }

    fun setCoverDerivedColor(enabled: Boolean) {
        viewModelScope.launch { store.updateUiPrefs { it.copy(coverDerivedColor = enabled) } }
    }

    fun setCustomSeedColor(argb: Long?) {
        viewModelScope.launch { store.updateUiPrefs { it.copy(customSeedColorArgb = argb) } }
    }

    fun setDownloadStorage(mode: String, treeUri: String?, label: String) {
        viewModelScope.launch {
            store.updateUiPrefs {
                it.copy(
                    downloadStorageMode = mode,
                    downloadTreeUri = treeUri,
                    downloadStorageLabel = label,
                )
            }
        }
    }

    fun disconnect(onDisconnected: () -> Unit) {
        viewModelScope.launch {
            repository.clearCache("all")
            store.clearCredentials()
            onDisconnected()
        }
    }
}

@Composable
fun SettingsScreen(
    onBack: () -> Unit,
    onDisconnected: () -> Unit,
    viewModel: SettingsViewModel = hiltViewModel(),
) {
    val uiPrefs by viewModel.uiPrefsFlow.collectAsState(initial = AppUiPrefs())
    val creds by viewModel.credentialsFlow.collectAsState(initial = null)
    val cacheStats by viewModel.cacheStats.collectAsState()
    val context = androidx.compose.ui.platform.LocalContext.current
    val folderPicker = androidx.activity.compose.rememberLauncherForActivityResult(
        contract = androidx.activity.result.contract.ActivityResultContracts.OpenDocumentTree(),
    ) { uri ->
        if (uri != null) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                )
            }
            val label = uri.lastPathSegment?.substringAfter(':')?.ifBlank { null } ?: "Custom folder"
            viewModel.setDownloadStorage("CUSTOM", uri.toString(), label)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Settings") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(pad),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            item {
                Text("Appearance", style = MaterialTheme.typography.titleMedium)
                SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) {
                    AppThemeMode.entries.forEachIndexed { idx, mode ->
                        SegmentedButton(
                            selected = uiPrefs.themeMode == mode,
                            onClick = { viewModel.setThemeMode(mode) },
                            shape = SegmentedButtonDefaults.itemShape(idx, AppThemeMode.entries.size),
                        ) { Text(mode.name.lowercase().replaceFirstChar { it.uppercase() }) }
                    }
                }
            }
            item {
                Text("Theme Color", style = MaterialTheme.typography.titleMedium)
                Text(
                    text = "Pick a preset or custom hex/HSV seed color for your Material 3 palette",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 2.dp, bottom = 10.dp),
                )
                dev.luthesca.mobile.ui.components.ThemeColorSwatchPicker(
                    selectedArgb = uiPrefs.customSeedColorArgb,
                    onSelect = viewModel::setCustomSeedColor,
                )
            }
            item {
                ListItem(
                    headlineContent = { Text("OLED Pure Black") },
                    supportingContent = { Text("Use pure #000000 black surfaces in dark mode") },
                    trailingContent = {
                        Switch(checked = uiPrefs.amoledDark, onCheckedChange = viewModel::setAmoledDark)
                    },
                )
                ListItem(
                    headlineContent = { Text("Material You Dynamic Color") },
                    supportingContent = { Text("Adapt app palette to your wallpaper (Android 12+)") },
                    trailingContent = {
                        Switch(checked = uiPrefs.dynamicColor, onCheckedChange = viewModel::setDynamicColor)
                    },
                )
                ListItem(
                    headlineContent = { Text("Per-Series Dynamic Theme") },
                    supportingContent = { Text("Adapt Series, Work, and Reader colors to each cover") },
                    trailingContent = {
                        Switch(checked = uiPrefs.coverDerivedColor, onCheckedChange = viewModel::setCoverDerivedColor)
                    },
                )
            }
            item {
                HorizontalDivider()
                Text("Storage & Downloads", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
                ListItem(
                    headlineContent = { Text("Download location") },
                    supportingContent = { Text(uiPrefs.downloadStorageLabel) },
                    trailingContent = {
                        TextButton(onClick = { folderPicker.launch(null) }) {
                            Text("Choose folder")
                        }
                    },
                )
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) {
                    TextButton(onClick = { viewModel.setDownloadStorage("EXTERNAL", null, "App external storage") }) {
                        Text("Use external")
                    }
                    TextButton(onClick = { viewModel.setDownloadStorage("INTERNAL", null, "App internal storage") }) {
                        Text("Use internal")
                    }
                }
                val kb = cacheStats.totalBytes / 1024.0
                val sizeLabel = if (kb >= 1024.0) String.format("%.2f MB", kb / 1024.0) else String.format("%.1f KB", kb)
                ListItem(
                    headlineContent = {
                        Text(if (viewModel.isRustActive) "Rust Native Engine Active" else "JVM Fallback Engine")
                    },
                    supportingContent = {
                        Text("${cacheStats.httpEntries} cached API entries • ${cacheStats.chapterEntries} cached chapters • $sizeLabel")
                    },
                )
                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                ) {
                    TextButton(onClick = { viewModel.clearCache("chapters") }) {
                        Text("Clear chapter cache")
                    }
                    TextButton(onClick = { viewModel.clearCache("all") }) {
                        Text("Clear all cache")
                    }
                }
            }
            item {
                HorizontalDivider()
                Text("Server Connection", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
                val currentCreds = creds
                ListItem(
                    headlineContent = { Text(currentCreds?.serverUrl ?: "Not connected") },
                    supportingContent = {
                        val me = currentCreds?.clientMe
                        val keyPrefix = me?.auth?.key?.prefix
                        Text(if (keyPrefix != null) "Key $keyPrefix • ${me.account.username}" else "Bearer API key")
                    },
                )
                ListItem(
                    headlineContent = { Text("Disconnect & switch server", color = MaterialTheme.colorScheme.error) },
                    leadingContent = {
                        Icon(Icons.AutoMirrored.Rounded.Logout, contentDescription = null, tint = MaterialTheme.colorScheme.error)
                    },
                    modifier = Modifier.clickable { viewModel.disconnect(onDisconnected) },
                )
            }
        }
    }
}
