package dev.luthesca.mobile.feature.connect

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AutoStories
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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
import dev.luthesca.mobile.core.auth.CryptoManager
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.feature.more.StorageSettingsSection
import dev.luthesca.mobile.feature.more.ThemeSettingsSection
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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

    init {
        // Surface a stored-credential keystore decryption failure instead of silently
        // dropping to an empty connect form (ServerCredentialsStore sets this when the
        // Android Keystore key was invalidated/rotated or the ciphertext is corrupt).
        viewModelScope.launch {
            store.credentialError.collect { message ->
                if (!message.isNullOrBlank()) {
                    _state.update { it.copy(error = message) }
                }
            }
        }
    }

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
            // Snapshot the in-memory auth before swapping to the candidate credentials so a
            // failed probe restores the prior server/key instead of leaving auth half-applied.
            val previousAuth = store.snapshotAuth()
            store.setTransientAuth(url, key)
            runCatching {
                // Force a fresh /client/me probe: never accept a cached response from a
                // previous connection or the transient URL's cache entry.
                repository.clientMe(forceRefresh = true)
            }.onSuccess { me ->
                // Keystore AES-GCM encryption + DataStore write happen off the main thread.
                val saved = runCatching {
                    withContext(Dispatchers.IO) { store.saveCredentials(url, key, me) }
                }
                if (saved.isSuccess) {
                    _state.update { it.copy(isConnecting = false) }
                    onConnected()
                } else {
                    // Keystore encryption failed: roll back to the prior auth and surface the
                    // user-safe keystore message instead of crashing or silently disconnecting.
                    store.restoreAuth(previousAuth)
                    _state.update {
                        it.copy(
                            isConnecting = false,
                            error = saved.exceptionOrNull().toConnectError(),
                        )
                    }
                }
            }.onFailure { err ->
                store.restoreAuth(previousAuth)
                _state.update {
                    it.copy(
                        isConnecting = false,
                        error = err.toConnectError(),
                    )
                }
            }
        }
    }

    private fun Throwable?.toConnectError(): String = when (this) {
        null -> "Could not save credentials. Try again."
        is CryptoManager.CryptoException -> message ?: ServerCredentialsStore.CREDENTIAL_ERROR_FALLBACK
        else -> repository.formatError(this)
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

            // 1. Appearance / Theme — shared with Settings (`/inherit`).
            ThemeSettingsSection(
                uiPrefs = uiPrefs,
                onThemeModeChange = { mode -> viewModel.updateUiPrefs { it.copy(themeMode = mode) } },
                onSeedColorChange = { argb -> viewModel.updateUiPrefs { it.copy(customSeedColorArgb = argb) } },
                onAmoledDarkChange = { v -> viewModel.updateUiPrefs { it.copy(amoledDark = v) } },
                onDynamicColorChange = { v -> viewModel.updateUiPrefs { it.copy(dynamicColor = v) } },
                onCoverDerivedColorChange = { v -> viewModel.updateUiPrefs { it.copy(coverDerivedColor = v) } },
            )

            // 2. Storage & Downloads — shared with Settings (`/inherit`).
            StorageSettingsSection(
                uiPrefs = uiPrefs,
                onStorageSelected = { mode, treeUri, label ->
                    viewModel.updateUiPrefs {
                        it.copy(
                            downloadStorageMode = mode,
                            downloadTreeUri = treeUri,
                            downloadStorageLabel = label,
                        )
                    }
                },
            )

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
                    IconButton(
                        onClick = { showKey = !showKey },
                        modifier = Modifier.size(48.dp),
                    ) {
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
