package dev.luthesca.mobile.feature.ao3

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountCircle
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.Ao3SessionStatusDto
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import javax.inject.Inject

@Immutable
data class Ao3SessionUiState(
    val loading: Boolean = true,
    val status: Ao3SessionStatusDto? = null,
    val busy: Boolean = false,
    /** Result of the last ping/logout attempt, shown inline in the session card. */
    val notice: String? = null,
    /** Error from the sign-in dialog, shown inline inside the dialog. */
    val actionError: String? = null,
)

@HiltViewModel
class Ao3SessionViewModel @Inject constructor(
    private val repository: LuthescaRepository,
) : ViewModel() {
    private val _state = MutableStateFlow(Ao3SessionUiState())
    val state: StateFlow<Ao3SessionUiState> = _state.asStateFlow()
    private var job: Job? = null

    init {
        refresh()
    }

    fun refresh() {
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(loading = it.status == null) }
            try {
                val status = repository.ao3Session()
                _state.update { it.copy(loading = false, status = status) }
            } catch (c: CancellationException) {
                throw c
            } catch (_: Exception) {
                _state.update { it.copy(loading = false) }
            }
        }
    }

    fun ping() {
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            try {
                val resp = repository.ao3PingSession()
                val ping = resp.ping
                val status = resp.session ?: _state.value.status
                val notice = when {
                    ping == null -> "Session ping returned no result"
                    ping.ok -> "Session OK${ping.ao3Username?.let { " as $it" } ?: ""} (${ping.latencyMs} ms)"
                    else -> ping.message.ifBlank { "Session check failed" }
                }
                _state.update {
                    it.copy(busy = false, status = status, notice = notice)
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(busy = false, notice = repository.formatError(err)) }
            }
        }
    }

    fun login(username: String, password: String) {
        if (username.isBlank() || password.isBlank()) {
            _state.update { it.copy(actionError = "Enter both your AO3 username and password.") }
            return
        }
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(busy = true, actionError = null) }
            try {
                val status = repository.ao3LoginPassword(username.trim(), password)
                _state.update {
                    it.copy(
                        busy = false,
                        status = status,
                        notice = null,
                        actionError = signInFailureMessage(status),
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(busy = false, actionError = repository.formatError(err)) }
            }
        }
    }

    fun importCookies(cookies: String, usernameHint: String?) {
        if (cookies.isBlank()) {
            _state.update { it.copy(actionError = "Paste the Cookie header from a signed-in AO3 session.") }
            return
        }
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(busy = true, actionError = null) }
            try {
                val status = repository.ao3ImportCookies(cookies.trim(), usernameHint?.trim()?.ifBlank { null })
                _state.update {
                    it.copy(
                        busy = false,
                        status = status,
                        notice = null,
                        actionError = signInFailureMessage(status),
                    )
                }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(busy = false, actionError = repository.formatError(err)) }
            }
        }
    }

    fun logout() {
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            try {
                val status = repository.ao3Logout()
                _state.update { it.copy(busy = false, status = status, notice = "Signed out of AO3") }
            } catch (c: CancellationException) {
                throw c
            } catch (err: Exception) {
                _state.update { it.copy(busy = false, notice = repository.formatError(err)) }
            }
        }
    }

    fun clearActionError() {
        _state.update { it.copy(actionError = null) }
    }
}

/**
 * Returns an inline error for a sign-in response that did not yield a usable AO3 session, or
 * `null` when the session is active (the dialog closes automatically on `isUsable`).
 */
private fun signInFailureMessage(status: Ao3SessionStatusDto): String? = when {
    status.isUsable -> null
    status.state == Ao3SessionStatusDto.STATE_SESSION_INCOMPLETE ->
        "AO3 session is incomplete — the cookies are missing a required AO3 session cookie."
    status.state == Ao3SessionStatusDto.STATE_BLOCKED ->
        "AO3 blocked the sign-in attempt — wait a moment and try again, or import fresh cookies."
    else -> "Sign-in did not produce an active AO3 session (state: ${status.state})."
}

private enum class SessionAuthMode { PASSWORD, COOKIES }

/**
 * AO3 session status card for the AO3 tab: shows the server-side session state, lets the reader
 * ping the session, sign in (password or cookie import), or sign out. The password field is
 * masked with a visibility toggle and is never persisted on the device.
 */
@Composable
fun Ao3SessionCard(
    viewModel: Ao3SessionViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var showDialog by remember { mutableStateOf(false) }
    var showLogoutConfirm by remember { mutableStateOf(false) }
    val status = state.status

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.large,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(
                    imageVector = Icons.Rounded.AccountCircle,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                )
                Text("AO3 session", style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.weight(1f))
                when {
                    state.loading -> LoadingIndicator(modifier = Modifier.size(20.dp))
                    status?.isUsable == true -> Text(
                        text = "Signed in",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )

                    else -> Text(
                        text = "Not signed in",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Text(
                text = sessionStatusLabel(status),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            state.notice?.let { notice ->
                Text(
                    text = notice,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (status?.isUsable == true) {
                    TextButton(
                        onClick = viewModel::ping,
                        enabled = !state.busy,
                    ) { Text("Ping session") }
                    TextButton(
                        onClick = { showLogoutConfirm = true },
                        enabled = !state.busy,
                    ) { Text("Sign out", color = MaterialTheme.colorScheme.error) }
                } else {
                    Button(
                        onClick = {
                            viewModel.clearActionError()
                            showDialog = true
                        },
                        enabled = !state.busy,
                    ) { Text("Sign in") }
                    TextButton(
                        onClick = viewModel::ping,
                        enabled = !state.busy,
                    ) { Text("Ping") }
                }
            }
        }
    }

    if (showDialog) {
        Ao3SessionDialog(
            viewModel = viewModel,
            onDismiss = { showDialog = false },
        )
    }

    if (showLogoutConfirm) {
        AlertDialog(
            onDismissRequest = { showLogoutConfirm = false },
            title = { Text("Sign out of AO3?") },
            text = {
                Text("This clears the AO3 session stored on your Luthesca server. Reading progress and bookmarks are kept.")
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showLogoutConfirm = false
                        viewModel.logout()
                    },
                ) { Text("Sign out", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = {
                TextButton(onClick = { showLogoutConfirm = false }) { Text("Cancel") }
            },
        )
    }
}

private fun sessionStatusLabel(status: Ao3SessionStatusDto?): String = when {
    status == null -> "Session status unavailable"
    status.isActive -> "Signed in as ${status.ao3Username ?: "AO3 user"}"
    status.state == Ao3SessionStatusDto.STATE_IMPORTED ->
        "Imported session${status.ao3Username?.let { " for $it" } ?: ""}"

    status.state == Ao3SessionStatusDto.STATE_SESSION_INCOMPLETE ->
        "Session incomplete — ping to verify or sign in again"

    status.state == Ao3SessionStatusDto.STATE_BLOCKED ->
        "AO3 session blocked — sign in again or import fresh cookies"

    else -> "Sign in to kudos, comment, bookmark, and subscribe."
}

/**
 * Sign-in dialog supporting both AO3 username/password (proxied through the Luthesca server) and
 * session-cookie import. Closes automatically once the session becomes usable.
 */
@Composable
fun Ao3SessionDialog(
    viewModel: Ao3SessionViewModel,
    onDismiss: () -> Unit,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var mode by rememberSaveable { mutableStateOf(SessionAuthMode.PASSWORD) }
    var username by rememberSaveable { mutableStateOf("") }
    var password by rememberSaveable { mutableStateOf("") }
    var showPassword by rememberSaveable { mutableStateOf(false) }
    var cookies by rememberSaveable { mutableStateOf("") }
    var usernameHint by rememberSaveable { mutableStateOf("") }

    LaunchedEffect(state.status?.isUsable) {
        if (state.status?.isUsable == true) onDismiss()
    }

    fun submit() {
        if (state.busy) return
        if (mode == SessionAuthMode.PASSWORD) {
            viewModel.login(username, password)
        } else {
            viewModel.importCookies(cookies, usernameHint)
        }
    }

    val canSubmit = !state.busy && when (mode) {
        SessionAuthMode.PASSWORD -> username.isNotBlank() && password.isNotBlank()
        SessionAuthMode.COOKIES -> cookies.isNotBlank()
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Sign in to AO3") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .imePadding(),
            ) {
                Text(
                    text = "Credentials are sent only to your Luthesca server; your AO3 password is never stored on this device.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                    SegmentedButton(
                        selected = mode == SessionAuthMode.PASSWORD,
                        onClick = {
                            mode = SessionAuthMode.PASSWORD
                            viewModel.clearActionError()
                        },
                        shape = SegmentedButtonDefaults.itemShape(0, 2),
                    ) { Text("Password") }
                    SegmentedButton(
                        selected = mode == SessionAuthMode.COOKIES,
                        onClick = {
                            mode = SessionAuthMode.COOKIES
                            viewModel.clearActionError()
                        },
                        shape = SegmentedButtonDefaults.itemShape(1, 2),
                    ) { Text("Cookies") }
                }
                if (mode == SessionAuthMode.PASSWORD) {
                    OutlinedTextField(
                        value = username,
                        onValueChange = { username = it },
                        label = { Text("AO3 username") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Text,
                            imeAction = ImeAction.Next,
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = password,
                        onValueChange = { password = it },
                        label = { Text("Password") },
                        singleLine = true,
                        visualTransformation = if (showPassword) {
                            VisualTransformation.None
                        } else {
                            PasswordVisualTransformation()
                        },
                        trailingIcon = {
                            IconButton(onClick = { showPassword = !showPassword }) {
                                Icon(
                                    imageVector = if (showPassword) {
                                        Icons.Rounded.VisibilityOff
                                    } else {
                                        Icons.Rounded.Visibility
                                    },
                                    contentDescription = if (showPassword) "Hide password" else "Show password",
                                )
                            }
                        },
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Password,
                            imeAction = ImeAction.Done,
                        ),
                        keyboardActions = KeyboardActions(onDone = { submit() }),
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    OutlinedTextField(
                        value = cookies,
                        onValueChange = { cookies = it },
                        label = { Text("Session cookies") },
                        placeholder = { Text("Paste the Cookie header from a signed-in browser") },
                        minLines = 3,
                        maxLines = 5,
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Password,
                            imeAction = ImeAction.Done,
                        ),
                        keyboardActions = KeyboardActions(onDone = { submit() }),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = usernameHint,
                        onValueChange = { usernameHint = it },
                        label = { Text("Username hint (optional)") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Text,
                            imeAction = ImeAction.Done,
                        ),
                        keyboardActions = KeyboardActions(onDone = { submit() }),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(
                        text = "Cookies are stored encrypted on your Luthesca server and never logged.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                state.actionError?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { submit() },
                enabled = canSubmit,
            ) {
                Text(if (state.busy) "Signing in…" else "Sign in")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

/** Small inline callout shown on AO3 work detail when the server has no usable AO3 session. */
@Composable
fun Ao3SignInHint(
    onSignIn: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        color = MaterialTheme.colorScheme.tertiaryContainer,
        shape = MaterialTheme.shapes.medium,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        ) {
            Text(
                text = "Sign in to AO3 to kudos, bookmark, comment, or subscribe.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onTertiaryContainer,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onSignIn) {
                Text("Sign in", color = MaterialTheme.colorScheme.onTertiaryContainer)
            }
        }
    }
}

/** Filter chip with a checked state; extracted to keep social rows readable. */
@Composable
internal fun Ao3ToggleChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    leadingIcon: @Composable () -> Unit,
    enabled: Boolean = true,
) {
    FilterChip(
        selected = selected,
        onClick = onClick,
        enabled = enabled,
        label = { Text(label) },
        leadingIcon = leadingIcon,
    )
}
