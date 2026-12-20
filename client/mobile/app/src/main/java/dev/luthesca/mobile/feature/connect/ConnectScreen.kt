package dev.luthesca.mobile.feature.connect

import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.Palette
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

data class ConnectUiState(
    val serverUrl: String = "",
    val apiKey: String = "",
    val isConnecting: Boolean = false,
    val error: String? = null,
) {
    val isCleartextHttp: Boolean
        get() = serverUrl.trim().lowercase().startsWith("http://")
}

@HiltViewModel
class ConnectViewModel @Inject constructor(
    private val store: ServerCredentialsStore,
    private val repository: LuthescaRepository,
) : ViewModel() {

    private val _state = MutableStateFlow(
        ConnectUiState(
            serverUrl = store.cachedUrl.orEmpty(),
        ),
    )
    val state: StateFlow<ConnectUiState> = _state.asStateFlow()
    val uiPrefsFlow = store.uiPrefsFlow

    fun onUrlChanged(value: String) {
        _state.update { it.copy(serverUrl = value, error = null) }
    }

    fun onApiKeyChanged(value: String) {
        _state.update { it.copy(apiKey = value, error = null) }
    }

    fun updateUiPrefs(transform: (AppUiPrefs) -> AppUiPrefs) {
        viewModelScope.launch { store.updateUiPrefs(transform) }
    }

    fun connect(onConnected: () -> Unit) {
        val current = _state.value
        val url = current.serverUrl.trim()
        val key = current.apiKey.trim()
        if (url.isBlank() || key.isBlank()) {
            _state.update { it.copy(error = "Enter both your Luthesca server URL and Bearer API key.") }
            return
        }
        viewModelScope.launch {
            _state.update { it.copy(isConnecting = true, error = null) }
            store.setTransientAuth(url, key)
            runCatching {
                repository.clientMe()
            }.onSuccess { me ->
                store.saveCredentials(url, key, me)
                _state.update { it.copy(isConnecting = false) }
                onConnected()
            }.onFailure { err ->
                _state.update {
                    it.copy(
                        isConnecting = false,
                        error = repository.formatError(err),
                    )
                }
            }
        }
    }
}

@Composable
fun ConnectScreen(
    onConnected: () -> Unit,
    viewModel: ConnectViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    var showKey by rememberSaveable { mutableStateOf(false) }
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
            viewModel.updateUiPrefs {
                it.copy(
                    downloadStorageMode = "CUSTOM",
                    downloadTreeUri = uri.toString(),
                    downloadStorageLabel = label,
                )
            }
        }
    }

    Scaffold { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 28.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Spacer(Modifier.height(8.dp))

            Surface(
                shape = MaterialTheme.shapes.extraLarge,
                color = MaterialTheme.colorScheme.primaryContainer,
                modifier = Modifier.size(64.dp),
            ) {
                Column(
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.AutoStories,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onPrimaryContainer,
                        modifier = Modifier.size(32.dp),
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = "Set up Luthesca",
                    style = MaterialTheme.typography.headlineLarge,
                )
                Text(
                    text = "Choose your theme and download storage, then connect with a Bearer API key from Settings → API access.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            // 1. Appearance / Theme
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = MaterialTheme.shapes.large,
                modifier = Modifier.fillMaxWidth(),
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
                                onClick = { viewModel.updateUiPrefs { it.copy(themeMode = mode) } },
                                shape = SegmentedButtonDefaults.itemShape(idx, AppThemeMode.entries.size),
                            ) {
                                Text(
                                    when (mode) {
                                        AppThemeMode.SYSTEM -> "System"
                                        AppThemeMode.LIGHT -> "Light"
                                        AppThemeMode.DARK -> "Dark"
                                    },
                                )
                            }
                        }
                    }
                    Text(
                        text = "Theme Color",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    dev.luthesca.mobile.ui.components.ThemeColorSwatchPicker(
                        selectedArgb = uiPrefs.customSeedColorArgb,
                        onSelect = { argb -> viewModel.updateUiPrefs { it.copy(customSeedColorArgb = argb) } },
                    )
                    ListItem(
                        headlineContent = { Text("OLED pure black") },
                        supportingContent = { Text("Pure #000000 surfaces in dark mode") },
                        trailingContent = {
                            Switch(
                                checked = uiPrefs.amoledDark,
                                onCheckedChange = { v -> viewModel.updateUiPrefs { it.copy(amoledDark = v) } },
                            )
                        },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    )
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        ListItem(
                            headlineContent = { Text("Material You wallpaper color") },
                            trailingContent = {
                                Switch(
                                    checked = uiPrefs.dynamicColor,
                                    onCheckedChange = { v -> viewModel.updateUiPrefs { it.copy(dynamicColor = v) } },
                                )
                            },
                            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        )
                    }
                    ListItem(
                        headlineContent = { Text("Per-series dynamic theme") },
                        supportingContent = { Text("Adapt series & reader colors to each cover") },
                        trailingContent = {
                            Switch(
                                checked = uiPrefs.coverDerivedColor,
                                onCheckedChange = { v -> viewModel.updateUiPrefs { it.copy(coverDerivedColor = v) } },
                            )
                        },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    )
                }
            }

            // 2. Storage & Downloads
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = MaterialTheme.shapes.large,
                modifier = Modifier.fillMaxWidth(),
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
                            onClick = {
                                viewModel.updateUiPrefs {
                                    it.copy(
                                        downloadStorageMode = "EXTERNAL",
                                        downloadTreeUri = null,
                                        downloadStorageLabel = "App external storage",
                                    )
                                }
                            },
                            label = { Text("App external") },
                        )
                        FilterChip(
                            selected = uiPrefs.downloadStorageMode == "INTERNAL",
                            onClick = {
                                viewModel.updateUiPrefs {
                                    it.copy(
                                        downloadStorageMode = "INTERNAL",
                                        downloadTreeUri = null,
                                        downloadStorageLabel = "App internal storage",
                                    )
                                }
                            },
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

            // 3. Server Connection
            OutlinedTextField(
                value = state.serverUrl,
                onValueChange = viewModel::onUrlChanged,
                label = { Text("Server URL") },
                placeholder = { Text("https://luthesca.example.com or http://192.168.1.10:8088") },
                leadingIcon = { Icon(Icons.Rounded.Link, contentDescription = null) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Uri,
                    imeAction = ImeAction.Next,
                ),
                modifier = Modifier.fillMaxWidth(),
            )

            if (state.isCleartextHttp) {
                Surface(
                    color = MaterialTheme.colorScheme.tertiaryContainer,
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.padding(12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.WarningAmber,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onTertiaryContainer,
                        )
                        Text(
                            text = "Unencrypted HTTP connection. Fine for a private LAN, but use HTTPS if reachable over the internet.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onTertiaryContainer,
                        )
                    }
                }
            }

            OutlinedTextField(
                value = state.apiKey,
                onValueChange = viewModel::onApiKeyChanged,
                label = { Text("Bearer API Key") },
                placeholder = { Text("ltc_1a2b3c4d_...") },
                leadingIcon = { Icon(Icons.Rounded.Key, contentDescription = null) },
                trailingIcon = {
                    IconButton(onClick = { showKey = !showKey }) {
                        Icon(
                            imageVector = if (showKey) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                            contentDescription = if (showKey) "Hide key" else "Show key",
                        )
                    }
                },
                visualTransformation = if (showKey) VisualTransformation.None else PasswordVisualTransformation(),
                singleLine = true,
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Password,
                    imeAction = ImeAction.Done,
                ),
                modifier = Modifier.fillMaxWidth(),
            )

            if (state.error != null) {
                Card(
                    colors = CardDefaults.cardColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = state.error.orEmpty(),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onErrorContainer,
                        modifier = Modifier.padding(14.dp),
                    )
                }
            }

            Button(
                onClick = { viewModel.connect(onConnected) },
                enabled = !state.isConnecting,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(54.dp),
            ) {
                if (state.isConnecting) {
                    LoadingIndicator(modifier = Modifier.size(24.dp))
                } else {
                    Text("Connect")
                }
            }

            Text(
                text = "Your API key is encrypted with Android Keystore (AES-256-GCM) and never leaves your device except in Authorization headers to your server.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
