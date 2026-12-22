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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Bookmark
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentials
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import javax.inject.Inject

@HiltViewModel
class MoreHubViewModel @Inject constructor(
    private val store: ServerCredentialsStore,
    private val syncManager: ProgressSyncManager,
) : ViewModel() {
    val credentialsFlow = store.credentialsFlow
    val pendingSyncCount = syncManager.pendingCountFlow

    private val _message = MutableStateFlow<String?>(null)
    val message: StateFlow<String?> = _message.asStateFlow()

    fun drainNow() {
        viewModelScope.launch {
            runCatching {
                syncManager.drainOutbox()
                syncManager.pendingCountFlow.first()
            }.onSuccess { remaining ->
                _message.value = if (remaining == 0) {
                    "Progress sync complete"
                } else {
                    "$remaining progress update(s) still queued — will retry when online"
                }
            }.onFailure { err ->
                _message.value = err.localizedMessage ?: "Progress sync failed"
            }
        }
    }

    fun consumeMessage() {
        _message.value = null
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
    val creds by viewModel.credentialsFlow.collectAsStateWithLifecycle(initialValue = null)
    val pendingCount by viewModel.pendingSyncCount.collectAsStateWithLifecycle(initialValue = 0)
    val message by viewModel.message.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(message) {
        val msg = message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        topBar = { TopAppBar(title = { Text("More") }) },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { innerPadding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            item(key = "account", contentType = "account") {
                AccountSummaryCard(
                    creds = creds,
                    pendingCount = pendingCount,
                    onSync = viewModel::drainNow,
                )
            }
            val entries = listOf(
                MoreEntry("likes", "Likes", "Your favorited works", Icons.Rounded.Favorite, onOpenLikes),
                MoreEntry("bookmarks", "Bookmarks", "Saved reading positions", Icons.Rounded.Bookmark, onOpenBookmarks),
                MoreEntry("collections", "Collections", "Custom reading lists", Icons.Rounded.CollectionsBookmark, onOpenCollections),
                MoreEntry("history", "History", "Recent reading sessions", Icons.Rounded.History, onOpenHistory),
                MoreEntry("translations", "Translations", "Language settings, active jobs & translation history", Icons.Rounded.Translate, onOpenTranslations),
                MoreEntry("settings", "Settings", "Theme, dynamic color, server connection", Icons.Rounded.Settings, onOpenSettings),
            )
            entries.forEach { entry ->
                item(key = entry.key, contentType = "more-nav") {
                    ListItem(
                        headlineContent = { Text(entry.title) },
                        supportingContent = { Text(entry.subtitle) },
                        leadingContent = { Icon(entry.icon, contentDescription = null) },
                        modifier = Modifier.clickable(role = Role.Button, onClick = entry.onClick),
                    )
                    HorizontalDivider()
                }
            }
        }
    }
}

private data class MoreEntry(
    val key: String,
    val title: String,
    val subtitle: String,
    val icon: androidx.compose.ui.graphics.vector.ImageVector,
    val onClick: () -> Unit,
)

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
