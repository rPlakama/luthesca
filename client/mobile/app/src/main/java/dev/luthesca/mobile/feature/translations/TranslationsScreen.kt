package dev.luthesca.mobile.feature.translations

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Save
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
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
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.PatchTranslationPrefsRequest
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import dev.luthesca.mobile.core.network.dto.TranslationAuditItemDto
import dev.luthesca.mobile.core.network.dto.TranslationPrefsDto
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

private val TARGET_LANGUAGES = listOf(
    "en" to "English",
    "pt" to "Português",
    "es" to "Español",
    "fr" to "Français",
    "de" to "Deutsch",
    "ja" to "日本語",
    "zh" to "中文",
    "ko" to "한국어",
)

private val ENGINE_OPTIONS = listOf(
    "libretranslate" to "LibreTranslate",
    "ctranslate2" to "CTranslate2",
    "ollama" to "Ollama",
    "openai" to "OpenAI",
    "gemini" to "Gemini",
    "claude" to "Claude",
    "openrouter" to "OpenRouter",
)

/**
 * Non-secret translation preference drafts edited on the Translations screen.
 *
 * Kept in the ViewModel (not in `remember` UI state) so unsaved edits survive configuration
 * changes and recomposition. The translation provider API key is deliberately **not** part of
 * this state — it stays a transient UI-only field and is cleared once a save succeeds.
 */
@Immutable
data class TranslationDrafts(
    val targetLang: String = "en",
    val useAdminDefault: Boolean = true,
    val translateNotes: Boolean = false,
    val engine: String = "libretranslate",
    val endpoint: String = "",
    val model: String = "",
)

@Immutable
data class TranslationsUiState(
    val isLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val isSaving: Boolean = false,
    val error: String? = null,
    val prefs: TranslationPrefsDto = TranslationPrefsDto(),
    val adminDefaultEngine: String? = null,
    val activeJob: TranslationActiveJobDto? = null,
    val audit: ImmutableList<TranslationAuditItemDto> = persistentListOf(),
    val drafts: TranslationDrafts = TranslationDrafts(),
    /** Incremented on each successful save so the screen can clear the transient API-key field. */
    val saveVersion: Int = 0,
    val message: String? = null,
)

private fun TranslationPrefsDto.toDrafts(): TranslationDrafts = TranslationDrafts(
    targetLang = targetLang,
    useAdminDefault = useAdminDefault,
    translateNotes = translateNotes,
    engine = engine,
    endpoint = endpoint,
    model = model,
)

@HiltViewModel
class TranslationsViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val monitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(TranslationsUiState())
    val state: StateFlow<TranslationsUiState> = _state.asStateFlow()

    private var loadJob: Job? = null
    private var saveJob: Job? = null
    private var cancelJob: Job? = null

    init {
        viewModelScope.launch {
            monitor.activeJob.collect { job ->
                _state.update { it.copy(activeJob = job) }
            }
        }
        viewModelScope.launch {
            monitor.audit.collect { audit ->
                if (audit.isNotEmpty()) {
                    _state.update { it.copy(audit = audit.toImmutableList()) }
                }
            }
        }
        load()
    }

    fun load(isRefresh: Boolean = false) {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update {
                it.copy(
                    isLoading = !isRefresh && it.audit.isEmpty() && it.activeJob == null,
                    isRefreshing = isRefresh,
                    error = null,
                )
            }
            try {
                val prefsDef = async { repository.translationPrefs() }
                val jobsDef = async { repository.translationJobs(50) }
                val prefsResp = prefsDef.await()
                val jobsResp = jobsDef.await()
                _state.update {
                    it.copy(
                        isLoading = false,
                        isRefreshing = false,
                        prefs = prefsResp.prefs,
                        adminDefaultEngine = prefsResp.adminDefaultEngine ?: prefsResp.prefs.adminDefaultEngine,
                        activeJob = jobsResp.active,
                        audit = jobsResp.audit.toImmutableList(),
                        drafts = prefsResp.prefs.toDrafts(),
                    )
                }
                if (jobsResp.active?.isRunning == true) {
                    monitor.startPolling()
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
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

    fun updateDrafts(transform: (TranslationDrafts) -> TranslationDrafts) {
        _state.update { it.copy(drafts = transform(it.drafts)) }
    }

    fun savePrefs(apiKey: String?) {
        val drafts = _state.value.drafts
        saveJob?.cancel()
        saveJob = viewModelScope.launch {
            _state.update { it.copy(isSaving = true) }
            try {
                val resp = repository.updateTranslationPrefs(
                    PatchTranslationPrefsRequest(
                        targetLang = drafts.targetLang,
                        engine = if (drafts.useAdminDefault) null else drafts.engine,
                        endpoint = if (drafts.useAdminDefault) null else drafts.endpoint,
                        model = if (drafts.useAdminDefault) null else drafts.model,
                        apiKey = apiKey?.takeIf { it.isNotBlank() },
                        useAdminDefault = drafts.useAdminDefault,
                        translateNotes = drafts.translateNotes,
                    ),
                )
                _state.update {
                    it.copy(
                        isSaving = false,
                        prefs = resp.prefs,
                        adminDefaultEngine = resp.adminDefaultEngine ?: resp.prefs.adminDefaultEngine,
                        drafts = resp.prefs.toDrafts(),
                        saveVersion = it.saveVersion + 1,
                        message = "Translation settings saved",
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(isSaving = false, message = repository.formatError(err)) }
            }
        }
    }

    fun cancelActive() {
        cancelJob?.cancel()
        cancelJob = viewModelScope.launch {
            try {
                monitor.cancelActive()
                    .onSuccess {
                        _state.update { it.copy(message = "Translation cancelled") }
                    }
                    .onFailure { err ->
                        if (err is CancellationException) throw err
                        _state.update { it.copy(message = repository.formatError(err)) }
                    }
            } catch (c: CancellationException) {
                throw c
            }
        }
    }

    fun consumeMessage() = _state.update { it.copy(message = null) }
}

@Composable
fun TranslationsScreen(
    onBack: () -> Unit,
    viewModel: TranslationsViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }
    // The provider API key is a secret draft: kept out of the ViewModel and masked by default.
    var apiKey by rememberSaveable { mutableStateOf("") }
    var showApiKey by rememberSaveable { mutableStateOf(false) }
    var savedVersionSeen by remember { mutableIntStateOf(0) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    // Clear the transient API key field once a save succeeds; the key itself lives on the server.
    LaunchedEffect(state.saveVersion) {
        if (state.saveVersion > savedVersionSeen) {
            savedVersionSeen = state.saveVersion
            apiKey = ""
            showApiKey = false
        }
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            TopAppBar(
                title = { Text("Translations") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
                    }
                },
                actions = {
                    IconButton(onClick = { viewModel.load(isRefresh = true) }) {
                        Icon(Icons.Rounded.Refresh, contentDescription = "Refresh")
                    }
                },
            )
        },
    ) { pad ->
        when {
            state.isLoading -> ExpressiveLoadingState(Modifier.padding(pad), label = "Loading translations…")
            state.error != null -> ErrorRetryState(
                message = state.error.orEmpty(),
                onRetry = { viewModel.load() },
                modifier = Modifier.padding(pad),
            )

            else -> {
                val drafts = state.drafts
                PullToRefreshBox(
                    isRefreshing = state.isRefreshing,
                    onRefresh = { viewModel.load(isRefresh = true) },
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(pad),
                ) {
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                        modifier = Modifier
                            .fillMaxSize()
                            .imePadding(),
                    ) {
                        // Active / latest job status
                        state.activeJob?.let { job ->
                            item(key = "active-job", contentType = "active-job") {
                                val containerColor = when {
                                    job.isFailed -> MaterialTheme.colorScheme.errorContainer
                                    job.isRunning -> MaterialTheme.colorScheme.secondaryContainer
                                    else -> MaterialTheme.colorScheme.surfaceContainerHigh
                                }
                                val contentColor = when {
                                    job.isFailed -> MaterialTheme.colorScheme.onErrorContainer
                                    job.isRunning -> MaterialTheme.colorScheme.onSecondaryContainer
                                    else -> MaterialTheme.colorScheme.onSurface
                                }
                                val statusLabel = when {
                                    job.isRunning -> "Translating (${job.targetLang.uppercase()})"
                                    job.isCompleted -> "Translation Complete (${job.targetLang.uppercase()})"
                                    job.isCancelled -> "Translation Cancelled (${job.targetLang.uppercase()})"
                                    job.isFailed -> "Translation Failed (${job.targetLang.uppercase()})"
                                    else -> "Translation (${job.targetLang.uppercase()})"
                                }
                                Surface(
                                    color = containerColor,
                                    shape = MaterialTheme.shapes.large,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(
                                        modifier = Modifier.padding(16.dp),
                                        verticalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.SpaceBetween,
                                            modifier = Modifier.fillMaxWidth(),
                                        ) {
                                            Text(
                                                text = statusLabel,
                                                style = MaterialTheme.typography.titleMedium,
                                                color = contentColor,
                                                modifier = Modifier.weight(1f),
                                            )
                                            if (job.isRunning) {
                                                OutlinedButton(onClick = viewModel::cancelActive) {
                                                    Icon(Icons.Rounded.Cancel, contentDescription = null)
                                                    Spacer(Modifier.width(4.dp))
                                                    Text("Cancel")
                                                }
                                            }
                                        }
                                        val chunkText = if (job.effectiveTotalChunks > 0) {
                                            "${job.doneChunks}/${job.effectiveTotalChunks} chunks (${job.progressPercent}%)"
                                        } else if (job.isRunning) {
                                            "Starting…"
                                        } else {
                                            "${job.progressPercent}%"
                                        }
                                        Text(
                                            text = "Work ${job.workId.removePrefix("local:")} • Ch. ${job.chapterIdx} • $chunkText",
                                            style = MaterialTheme.typography.bodySmall,
                                            color = contentColor,
                                        )
                                        if (!job.error.isNullOrBlank()) {
                                            Text(
                                                text = job.error,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.error,
                                            )
                                        }
                                        if (job.isRunning && job.effectiveTotalChunks <= 0) {
                                            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                                        } else if (job.isRunning || job.isCompleted) {
                                            LinearProgressIndicator(
                                                progress = { job.progressFraction },
                                                modifier = Modifier.fillMaxWidth(),
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        // Translation Preferences
                        item(key = "prefs", contentType = "prefs") {
                            Surface(
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                shape = MaterialTheme.shapes.large,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier.padding(16.dp),
                                    verticalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Text("Translation Preferences", style = MaterialTheme.typography.titleMedium)

                                    Text("Target Language", style = MaterialTheme.typography.labelLarge)
                                    FlowRow(
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        verticalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        TARGET_LANGUAGES.forEach { (code, label) ->
                                            FilterChip(
                                                selected = drafts.targetLang.equals(code, ignoreCase = true),
                                                onClick = { viewModel.updateDrafts { it.copy(targetLang = code) } },
                                                label = { Text(label) },
                                            )
                                        }
                                    }

                                    ToggleListItem(
                                        title = "Use server default engine",
                                        subtitle = state.adminDefaultEngine ?: "Configured by server admin",
                                        checked = drafts.useAdminDefault,
                                        onCheckedChange = { v ->
                                            viewModel.updateDrafts { it.copy(useAdminDefault = v) }
                                        },
                                    )

                                    ToggleListItem(
                                        title = "Translate author notes",
                                        subtitle = null,
                                        checked = drafts.translateNotes,
                                        onCheckedChange = { v ->
                                            viewModel.updateDrafts { it.copy(translateNotes = v) }
                                        },
                                    )

                                    if (!drafts.useAdminDefault) {
                                        Text("Engine", style = MaterialTheme.typography.labelLarge)
                                        FlowRow(
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            verticalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            ENGINE_OPTIONS.forEach { (id, label) ->
                                                FilterChip(
                                                    selected = drafts.engine.equals(id, ignoreCase = true),
                                                    onClick = { viewModel.updateDrafts { it.copy(engine = id) } },
                                                    label = { Text(label) },
                                                )
                                            }
                                        }
                                        OutlinedTextField(
                                            value = drafts.endpoint,
                                            onValueChange = { v -> viewModel.updateDrafts { it.copy(endpoint = v) } },
                                            label = { Text("Endpoint URL") },
                                            singleLine = true,
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                        OutlinedTextField(
                                            value = drafts.model,
                                            onValueChange = { v -> viewModel.updateDrafts { it.copy(model = v) } },
                                            label = { Text("Model") },
                                            singleLine = true,
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                        OutlinedTextField(
                                            value = apiKey,
                                            onValueChange = { apiKey = it },
                                            label = {
                                                Text(
                                                    if (state.prefs.hasApiKey) {
                                                        "API Key (leave blank to keep saved)"
                                                    } else {
                                                        "API Key (optional)"
                                                    },
                                                )
                                            },
                                            leadingIcon = { Icon(Icons.Rounded.Key, contentDescription = null) },
                                            trailingIcon = {
                                                IconButton(
                                                    onClick = { showApiKey = !showApiKey },
                                                    modifier = Modifier.size(48.dp),
                                                ) {
                                                    Icon(
                                                        imageVector = if (showApiKey) {
                                                            Icons.Rounded.VisibilityOff
                                                        } else {
                                                            Icons.Rounded.Visibility
                                                        },
                                                        contentDescription = if (showApiKey) {
                                                            "Hide translation API key"
                                                        } else {
                                                            "Show translation API key"
                                                        },
                                                    )
                                                }
                                            },
                                            visualTransformation = if (showApiKey) {
                                                VisualTransformation.None
                                            } else {
                                                PasswordVisualTransformation()
                                            },
                                            singleLine = true,
                                            keyboardOptions = KeyboardOptions(
                                                keyboardType = KeyboardType.Password,
                                                imeAction = ImeAction.Done,
                                            ),
                                            keyboardActions = KeyboardActions(
                                                onDone = { viewModel.savePrefs(apiKey) },
                                            ),
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                    }

                                    Button(
                                        enabled = !state.isSaving,
                                        onClick = { viewModel.savePrefs(apiKey) },
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .height(48.dp),
                                    ) {
                                        Icon(Icons.Rounded.Save, contentDescription = null)
                                        Spacer(Modifier.width(8.dp))
                                        Text(if (state.isSaving) "Saving…" else "Save preferences")
                                    }
                                }
                            }
                        }

                        // Translation Audit / History
                        item(key = "history-header", contentType = "header") {
                            Text(
                                text = "Recent Translations (${state.audit.size})",
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }

                        if (state.audit.isEmpty()) {
                            item(key = "empty", contentType = "empty") {
                                EmptyState(
                                    icon = Icons.Rounded.Translate,
                                    title = "No translation jobs yet",
                                    subtitle = "Start a translation from any reflowable Work or AO3 Work detail screen.",
                                )
                            }
                        } else {
                            items(
                                items = state.audit,
                                key = { "${it.id}-${it.workId}-${it.chapterIdx}" },
                                contentType = { "audit-row" },
                            ) { entry ->
                                ListItem(
                                    headlineContent = {
                                        Text(
                                            buildString {
                                                append("Work ${entry.workId}")
                                                entry.chapterIdx?.let { append(" • Ch. $it") }
                                            },
                                        )
                                    },
                                    supportingContent = {
                                        Text(
                                            listOfNotNull(
                                                entry.targetLang.uppercase().takeIf { it.isNotBlank() },
                                                entry.engineKind.takeIf { it.isNotBlank() },
                                                entry.status.takeIf { it.isNotBlank() },
                                                entry.errorMessage?.takeIf { it.isNotBlank() },
                                            ).joinToString(" • "),
                                        )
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
}

@Composable
private fun ToggleListItem(
    title: String,
    subtitle: String?,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = subtitle?.let { text -> { Text(text) } },
        trailingContent = { Switch(checked = checked, onCheckedChange = null) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.toggleable(
            value = checked,
            role = Role.Switch,
            onValueChange = onCheckedChange,
        ),
    )
}
