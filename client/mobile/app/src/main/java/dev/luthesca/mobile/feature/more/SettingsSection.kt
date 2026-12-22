package dev.luthesca.mobile.feature.more

import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Logout
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Palette
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.rust.RustCacheStatsDto
import dev.luthesca.mobile.ui.components.ThemeColorSwatchPicker
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.Locale
import javax.inject.Inject

// ── Shared Theme & Storage settings sections (reused by ConnectScreen) ───────────────────────

internal fun AppThemeMode.displayLabel(): String = when (this) {
    AppThemeMode.SYSTEM -> "System"
    AppThemeMode.LIGHT -> "Light"
    AppThemeMode.DARK -> "Dark"
}

/**
 * Shared Material 3 theme section: theme mode, HCT seed color picker, and dynamic-color toggles.
 * Used by both the Settings screen and the Connect onboarding screen so the controls stay 1:1.
 */
@Composable
fun ThemeSettingsSection(
    uiPrefs: AppUiPrefs,
    onThemeModeChange: (AppThemeMode) -> Unit,
    onSeedColorChange: (Long?) -> Unit,
    onAmoledDarkChange: (Boolean) -> Unit,
    onDynamicColorChange: (Boolean) -> Unit,
    onCoverDerivedColorChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.large,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Palette,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                )
                Text("Theme", style = MaterialTheme.typography.titleMedium)
            }
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                AppThemeMode.entries.forEachIndexed { idx, mode ->
                    SegmentedButton(
                        selected = uiPrefs.themeMode == mode,
                        onClick = { onThemeModeChange(mode) },
                        shape = SegmentedButtonDefaults.itemShape(idx, AppThemeMode.entries.size),
                    ) {
                        Text(mode.displayLabel())
                    }
                }
            }
            Text(
                text = "Theme Color",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ThemeColorSwatchPicker(
                selectedArgb = uiPrefs.customSeedColorArgb,
                onSelect = onSeedColorChange,
            )
            ToggleListItem(
                title = "OLED pure black",
                subtitle = "Pure #000000 surfaces in dark mode",
                checked = uiPrefs.amoledDark,
                onCheckedChange = onAmoledDarkChange,
            )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                ToggleListItem(
                    title = "Material You wallpaper color",
                    subtitle = "Adapt app palette to your wallpaper (Android 12+)",
                    checked = uiPrefs.dynamicColor,
                    onCheckedChange = onDynamicColorChange,
                )
            }
            ToggleListItem(
                title = "Per-series dynamic theme",
                subtitle = "Adapt series, work & reader colors to each cover",
                checked = uiPrefs.coverDerivedColor,
                onCheckedChange = onCoverDerivedColorChange,
            )
        }
    }
}

/**
 * Shared Material 3 storage section: download location mode + SAF custom folder picker.
 * Used by both the Settings screen and the Connect onboarding screen.
 */
@Composable
fun StorageSettingsSection(
    uiPrefs: AppUiPrefs,
    onStorageSelected: (mode: String, treeUri: String?, label: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val folderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree(),
    ) { uri: Uri? ->
        if (uri != null) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                )
            }
            val label = uri.lastPathSegment?.substringAfter(':')?.ifBlank { null } ?: "Custom folder"
            onStorageSelected("CUSTOM", uri.toString(), label)
        }
    }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.large,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Storage,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                )
                Text("Storage & Downloads", style = MaterialTheme.typography.titleMedium)
            }
            Text(
                text = "Current location: ${uiPrefs.downloadStorageLabel}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FilterChip(
                    selected = uiPrefs.downloadStorageMode == "EXTERNAL",
                    onClick = { onStorageSelected("EXTERNAL", null, "App external storage") },
                    label = { Text("App external") },
                )
                FilterChip(
                    selected = uiPrefs.downloadStorageMode == "INTERNAL",
                    onClick = { onStorageSelected("INTERNAL", null, "App internal storage") },
                    label = { Text("App internal") },
                )
            }
            OutlinedButton(
                onClick = { folderPicker.launch(null) },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Rounded.FolderOpen, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(
                    if (uiPrefs.downloadStorageMode == "CUSTOM") {
                        "Change custom folder"
                    } else {
                        "Choose custom folder…"
                    },
                )
            }
        }
    }
}

@Composable
private fun ToggleListItem(
    title: String,
    subtitle: String?,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = subtitle?.let { text -> { Text(text) } },
        trailingContent = { Switch(checked = checked, onCheckedChange = null) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = modifier.toggleable(
            value = checked,
            role = Role.Switch,
            onValueChange = onCheckedChange,
        ),
    )
}

// ── Settings screen ───────────────────────────────────────────────────────────────────────────

@Immutable
data class SettingsUiState(
    val cacheStats: RustCacheStatsDto = RustCacheStatsDto(),
    val rustActive: Boolean = false,
)

@HiltViewModel
class SettingsViewModel @Inject constructor(
    private val store: ServerCredentialsStore,
    private val repository: LuthescaRepository,
) : ViewModel() {
    val uiPrefsFlow = store.uiPrefsFlow
    val credentialsFlow = store.credentialsFlow

    private val _state = MutableStateFlow(SettingsUiState(rustActive = repository.isRustBackendActive))
    val state: StateFlow<SettingsUiState> = _state.asStateFlow()

    private val _message = MutableStateFlow<String?>(null)
    val message: StateFlow<String?> = _message.asStateFlow()

    private var statsJob: Job? = null
    private var actionJob: Job? = null
    // Serializes read-modify-write preference updates so rapid toggles cannot lose a change.
    private val prefsMutex = Mutex()

    init {
        refreshCacheStats()
    }

    fun refreshCacheStats() {
        statsJob?.cancel()
        statsJob = viewModelScope.launch {
            try {
                val stats = repository.cacheStats()
                _state.update {
                    it.copy(cacheStats = stats, rustActive = repository.isRustBackendActive)
                }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _message.value = repository.formatError(e)
            }
        }
    }

    fun clearCache(category: String = "all") {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            try {
                repository.clearCache(category)
                _message.value = if (category == "chapters") "Chapter cache cleared" else "Cache cleared"
                refreshCacheStats()
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _message.value = repository.formatError(e)
            }
        }
    }

    private fun updateUiPrefs(transform: (AppUiPrefs) -> AppUiPrefs) {
        viewModelScope.launch {
            prefsMutex.withLock {
                try {
                    store.updateUiPrefs(transform)
                } catch (c: CancellationException) {
                    throw c
                } catch (e: Exception) {
                    _message.value = e.localizedMessage ?: "Could not save preference"
                }
            }
        }
    }

    fun setThemeMode(mode: AppThemeMode) = updateUiPrefs { it.copy(themeMode = mode) }

    fun setAmoledDark(enabled: Boolean) = updateUiPrefs { it.copy(amoledDark = enabled) }

    fun setDynamicColor(enabled: Boolean) = updateUiPrefs { it.copy(dynamicColor = enabled) }

    fun setCoverDerivedColor(enabled: Boolean) = updateUiPrefs { it.copy(coverDerivedColor = enabled) }

    fun setCustomSeedColor(argb: Long?) = updateUiPrefs { it.copy(customSeedColorArgb = argb) }

    fun setDownloadStorage(mode: String, treeUri: String?, label: String) = updateUiPrefs {
        it.copy(
            downloadStorageMode = mode,
            downloadTreeUri = treeUri,
            downloadStorageLabel = label,
        )
    }

    fun disconnect(onDisconnected: () -> Unit) {
        actionJob?.cancel()
        actionJob = viewModelScope.launch {
            runCatching { repository.clearCache("all") }
            try {
                store.clearCredentials()
                onDisconnected()
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _message.value = e.localizedMessage ?: "Could not disconnect"
            }
        }
    }

    fun consumeMessage() {
        _message.value = null
    }
}

@Composable
fun SettingsScreen(
    onBack: () -> Unit,
    onDisconnected: () -> Unit,
    viewModel: SettingsViewModel = hiltViewModel(),
) {
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val creds by viewModel.credentialsFlow.collectAsStateWithLifecycle(initialValue = null)
    val state by viewModel.state.collectAsStateWithLifecycle()
    val message by viewModel.message.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }
    var showDisconnectConfirm by remember { mutableStateOf(false) }

    LaunchedEffect(message) {
        val msg = message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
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
            item(key = "theme", contentType = "settings-theme") {
                ThemeSettingsSection(
                    uiPrefs = uiPrefs,
                    onThemeModeChange = viewModel::setThemeMode,
                    onSeedColorChange = viewModel::setCustomSeedColor,
                    onAmoledDarkChange = viewModel::setAmoledDark,
                    onDynamicColorChange = viewModel::setDynamicColor,
                    onCoverDerivedColorChange = viewModel::setCoverDerivedColor,
                )
            }
            item(key = "storage", contentType = "settings-storage") {
                StorageSettingsSection(
                    uiPrefs = uiPrefs,
                    onStorageSelected = viewModel::setDownloadStorage,
                )
            }
            item(key = "cache", contentType = "settings-cache") {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerLow,
                    shape = MaterialTheme.shapes.large,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Cache", style = MaterialTheme.typography.titleMedium)
                        val kb = state.cacheStats.totalBytes / 1024.0
                        val sizeLabel = if (kb >= 1024.0) {
                            String.format(Locale.ROOT, "%.2f MB", kb / 1024.0)
                        } else {
                            String.format(Locale.ROOT, "%.1f KB", kb)
                        }
                        ListItem(
                            headlineContent = {
                                Text(if (state.rustActive) "Rust Native Engine Active" else "JVM Fallback Engine")
                            },
                            supportingContent = {
                                Text(
                                    "${state.cacheStats.httpEntries} cached API entries • " +
                                        "${state.cacheStats.chapterEntries} cached chapters • $sizeLabel",
                                )
                            },
                            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        )
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            TextButton(onClick = { viewModel.clearCache("chapters") }) {
                                Text("Clear chapter cache")
                            }
                            TextButton(onClick = { viewModel.clearCache("all") }) {
                                Text("Clear all cache")
                            }
                        }
                    }
                }
            }
            item(key = "server", contentType = "settings-server") {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerLow,
                    shape = MaterialTheme.shapes.large,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Server Connection", style = MaterialTheme.typography.titleMedium)
                        val currentCreds = creds
                        ListItem(
                            headlineContent = { Text(currentCreds?.serverUrl ?: "Not connected") },
                            supportingContent = {
                                val me = currentCreds?.clientMe
                                val keyPrefix = me?.auth?.key?.prefix
                                Text(
                                    if (keyPrefix != null) {
                                        "Key $keyPrefix • ${me.account.username}"
                                    } else {
                                        "Bearer API key"
                                    },
                                )
                            },
                            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        )
                        ListItem(
                            headlineContent = {
                                Text("Disconnect & switch server", color = MaterialTheme.colorScheme.error)
                            },
                            leadingContent = {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Rounded.Logout,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.error,
                                )
                            },
                            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                            modifier = Modifier.clickable(role = Role.Button) {
                                showDisconnectConfirm = true
                            },
                        )
                    }
                }
            }
        }
    }

    if (showDisconnectConfirm) {
        AlertDialog(
            onDismissRequest = { showDisconnectConfirm = false },
            title = { Text("Disconnect from server?") },
            text = {
                Text(
                    "This removes the saved server URL and encrypted API key from this device and clears cached data.",
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showDisconnectConfirm = false
                        viewModel.disconnect(onDisconnected)
                    },
                ) {
                    Text("Disconnect", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { showDisconnectConfirm = false }) { Text("Cancel") }
            },
        )
    }
}
