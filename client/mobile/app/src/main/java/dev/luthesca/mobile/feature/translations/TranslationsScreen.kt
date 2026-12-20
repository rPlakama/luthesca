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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Save
import androidx.compose.material.icons.rounded.Translate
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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.core.network.dto.PatchTranslationPrefsRequest
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import dev.luthesca.mobile.core.network.dto.TranslationAuditItemDto
import dev.luthesca.mobile.core.network.dto.TranslationPrefsDto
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

data class TranslationsUiState(
    val isLoading: Boolean = true,
    val isSaving: Boolean = false,
    val error: String? = null,
    val prefs: TranslationPrefsDto = TranslationPrefsDto(),
    val adminDefaultEngine: String? = null,
    val activeJob: TranslationActiveJobDto? = null,
    val audit: List<TranslationAuditItemDto> = emptyList(),
    val message: String? = null,
)

@HiltViewModel
class TranslationsViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val monitor: TranslationMonitor,
) : ViewModel() {

    private val _state = MutableStateFlow(TranslationsUiState())
    val state: StateFlow<TranslationsUiState> = _state.asStateFlow()

    init {
        viewModelScope.launch {
            monitor.activeJob.collect { job ->
                _state.update { it.copy(activeJob = job) }
            }
        }
        viewModelScope.launch {
            monitor.audit.collect { audit ->
                if (audit.isNotEmpty()) {
                    _state.update { it.copy(audit = audit) }
                }
            }
        }
        load()
    }

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(isLoading = it.audit.isEmpty() && it.activeJob == null, error = null) }
            runCatching {
                val prefsDef = async { repository.translationPrefs() }
                val jobsDef = async { repository.translationJobs(50) }
                val prefsResp = prefsDef.await()
                val jobsResp = jobsDef.await()
                _state.update {
                    it.copy(
                        isLoading = false,
                        prefs = prefsResp.prefs,
                        adminDefaultEngine = prefsResp.adminDefaultEngine ?: prefsResp.prefs.adminDefaultEngine,
                        activeJob = jobsResp.active,
                        audit = jobsResp.audit,
                    )
                }
                if (jobsResp.active?.isRunning == true) {
                    monitor.startPolling()
                }
            }.onFailure { err ->
                _state.update { it.copy(isLoading = false, error = repository.formatError(err)) }
            }
        }
    }

    fun savePrefs(request: PatchTranslationPrefsRequest) {
        viewModelScope.launch {
            _state.update { it.copy(isSaving = true) }
            runCatching { repository.updateTranslationPrefs(request) }
                .onSuccess { resp ->
                    _state.update {
                        it.copy(
                            isSaving = false,
                            prefs = resp.prefs,
                            adminDefaultEngine = resp.adminDefaultEngine ?: resp.prefs.adminDefaultEngine,
                            message = "Translation settings saved",
                        )
                    }
                }
                .onFailure { err ->
                    _state.update { it.copy(isSaving = false, message = repository.formatError(err)) }
                }
        }
    }

    fun cancelActive() {
        viewModelScope.launch {
            monitor.cancelActive()
                .onSuccess {
                    _state.update { it.copy(message = "Translation cancelled") }
                }
                .onFailure { err ->
                    _state.update { it.copy(message = repository.formatError(err)) }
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

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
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
                    IconButton(onClick = viewModel::load) {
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
                onRetry = viewModel::load,
                modifier = Modifier.padding(pad),
            )
            else -> {
                var targetLang by remember(state.prefs.targetLang) { mutableStateOf(state.prefs.targetLang) }
                var useAdminDefault by remember(state.prefs.useAdminDefault) { mutableStateOf(state.prefs.useAdminDefault) }
                var translateNotes by remember(state.prefs.translateNotes) { mutableStateOf(state.prefs.translateNotes) }
                var engine by remember(state.prefs.engine) { mutableStateOf(state.prefs.engine) }
                var endpoint by remember(state.prefs.endpoint) { mutableStateOf(state.prefs.endpoint) }
                var model by remember(state.prefs.model) { mutableStateOf(state.prefs.model) }
                var apiKey by remember { mutableStateOf("") }

                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(pad),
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
                                            selected = targetLang.equals(code, ignoreCase = true),
                                            onClick = { targetLang = code },
                                            label = { Text(label) },
                                        )
                                    }
                                }

                                ListItem(
                                    headlineContent = { Text("Use server default engine") },
                                    supportingContent = {
                                        Text(state.adminDefaultEngine ?: "Configured by server admin")
                                    },
                                    trailingContent = {
                                        Switch(
                                            checked = useAdminDefault,
                                            onCheckedChange = { useAdminDefault = it },
                                        )
                                    },
                                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                                )

                                ListItem(
                                    headlineContent = { Text("Translate author notes") },
                                    trailingContent = {
                                        Switch(
                                            checked = translateNotes,
                                            onCheckedChange = { translateNotes = it },
                                        )
                                    },
                                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                                )

                                if (!useAdminDefault) {
                                    Text("Engine", style = MaterialTheme.typography.labelLarge)
                                    FlowRow(
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        verticalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        ENGINE_OPTIONS.forEach { (id, label) ->
                                            FilterChip(
                                                selected = engine.equals(id, ignoreCase = true),
                                                onClick = { engine = id },
                                                label = { Text(label) },
                                            )
                                        }
                                    }
                                    OutlinedTextField(
                                        value = endpoint,
                                        onValueChange = { endpoint = it },
                                        label = { Text("Endpoint URL") },
                                        singleLine = true,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                    OutlinedTextField(
                                        value = model,
                                        onValueChange = { model = it },
                                        label = { Text("Model") },
                                        singleLine = true,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                    OutlinedTextField(
                                        value = apiKey,
                                        onValueChange = { apiKey = it },
                                        label = {
                                            Text(if (state.prefs.hasApiKey) "API Key (leave blank to keep saved)" else "API Key (optional)")
                                        },
                                        singleLine = true,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }

                                Button(
                                    enabled = !state.isSaving,
                                    onClick = {
                                        viewModel.savePrefs(
                                            PatchTranslationPrefsRequest(
                                                targetLang = targetLang,
                                                engine = if (useAdminDefault) null else engine,
                                                endpoint = if (useAdminDefault) null else endpoint,
                                                model = if (useAdminDefault) null else model,
                                                apiKey = apiKey.takeIf { it.isNotBlank() },
                                                useAdminDefault = useAdminDefault,
                                                translateNotes = translateNotes,
                                            ),
                                        )
                                    },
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
