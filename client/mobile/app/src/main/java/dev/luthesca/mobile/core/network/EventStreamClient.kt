package dev.luthesca.mobile.core.network

import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.dto.CheckpointEventDto
import dev.luthesca.mobile.core.network.dto.ExternalConfigChangedEventDto
import dev.luthesca.mobile.core.network.dto.HelloEventDto
import dev.luthesca.mobile.core.network.dto.ScanProgressEventDto
import dev.luthesca.mobile.core.network.dto.ShutdownEventDto
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Singleton
import kotlin.random.Random

/** Connection lifecycle of the `/api/v1/events` SSE stream. */
enum class EventStreamState {
    DISCONNECTED,
    CONNECTING,
    CONNECTED,
    RECONNECTING,
    /** `401`/`403`: credentials rejected; the stream stays idle until credentials change. */
    UNAUTHORIZED,
    /** `404`/`405`/other non-retryable status: server does not expose the SSE endpoint. */
    UNSUPPORTED,
}

/** One decoded Server-Sent Event. Typed consumers should prefer the dedicated flows below. */
data class ServerEvent(
    val event: String,
    val data: String?,
    val payload: JsonObject?,
    val id: String?,
    val receivedAtMs: Long = System.currentTimeMillis(),
)

/**
 * OkHttp Server-Sent Events listener for `GET /api/v1/events`.
 *
 * Replaces 2-second polling of `/api/v1/ao3/translation/jobs` with the server's push stream
 * and exposes typed flows for translation progress, scanner progress, WAL checkpoints,
 * shutdown notices and external feature-flag changes.
 *
 * Design:
 * - Requests go through the shared placeholder URL (`http://luthesca.local/api/v1/events`)
 *   so [DynamicBaseUrlInterceptor] rewrites to the configured server and
 *   [BearerAuthInterceptor] attaches the API key only for that exact origin.
 * - One long-lived `execute()` runs on a dedicated `Dispatchers.IO` coroutine; coroutine
 *   cancellation cancels the underlying OkHttp call (no leaked socket/thread).
 * - Reconnects use exponential backoff with jitter (1.5 s → 30 s), honor `Retry-After` on
 *   `429` (delta-seconds or HTTP-date, capped), and stop retrying on `401`/`403` (credential
 *   problem) or `404`/`405` (SSE unsupported) until credentials change.
 * - The stream lifecycle follows [ServerCredentialsStore.credentialsFlow]: it connects once
 *   credentials exist and reconnects cleanly when the server/account changes.
 * - `hello` resets the reconnect attempt counter and records the server version.
 */
@Singleton
class EventStreamClient @Inject constructor(
    private val okHttpClient: OkHttpClient,
    private val store: ServerCredentialsStore,
    private val json: Json,
    private val appScope: CoroutineScope,
) {
    private val started = AtomicBoolean(false)
    private var streamJob: Job? = null

    private val _events = MutableSharedFlow<ServerEvent>(extraBufferCapacity = 64)

    /** Raw decoded stream events (every `event:` family, including unknown/future ones). */
    val events: SharedFlow<ServerEvent> = _events.asSharedFlow()

    private val _connectionState = MutableStateFlow(EventStreamState.DISCONNECTED)
    val connectionState: StateFlow<EventStreamState> = _connectionState.asStateFlow()

    private val _serverVersion = MutableStateFlow<String?>(null)
    val serverVersion: StateFlow<String?> = _serverVersion.asStateFlow()

    private val _helloEvents = MutableSharedFlow<HelloEventDto>(extraBufferCapacity = 8)
    val helloEvents: SharedFlow<HelloEventDto> = _helloEvents.asSharedFlow()

    private val _translationEvents = MutableSharedFlow<TranslationActiveJobDto>(extraBufferCapacity = 32)

    /** Live AO3/local translation progress (`ao3_translation` SSE family). */
    val translationEvents: SharedFlow<TranslationActiveJobDto> = _translationEvents.asSharedFlow()

    private val _lastTranslationEvent = MutableStateFlow<TranslationActiveJobDto?>(null)
    val lastTranslationEvent: StateFlow<TranslationActiveJobDto?> = _lastTranslationEvent.asStateFlow()

    private val _scanEvents = MutableSharedFlow<ScanProgressEventDto>(extraBufferCapacity = 64)

    /** Live scanner progress (`scan` SSE family; admin accounts only). */
    val scanEvents: SharedFlow<ScanProgressEventDto> = _scanEvents.asSharedFlow()

    private val _lastScanEvent = MutableStateFlow<ScanProgressEventDto?>(null)
    val lastScanEvent: StateFlow<ScanProgressEventDto?> = _lastScanEvent.asStateFlow()

    private val _checkpointEvents = MutableSharedFlow<CheckpointEventDto>(extraBufferCapacity = 8)
    val checkpointEvents: SharedFlow<CheckpointEventDto> = _checkpointEvents.asSharedFlow()

    private val _shutdownEvents = MutableSharedFlow<ShutdownEventDto>(extraBufferCapacity = 4)
    val shutdownEvents: SharedFlow<ShutdownEventDto> = _shutdownEvents.asSharedFlow()

    private val _externalConfigEvents = MutableSharedFlow<ExternalConfigChangedEventDto>(extraBufferCapacity = 8)
    val externalConfigEvents: SharedFlow<ExternalConfigChangedEventDto> = _externalConfigEvents.asSharedFlow()

    /** Starts observing credentials and streaming `/api/v1/events`. Idempotent. */
    fun start() {
        if (!started.compareAndSet(false, true)) return
        streamJob = appScope.launch {
            store.credentialsFlow
                .map { creds -> creds?.let { it.serverUrl to it.apiKey } }
                .distinctUntilChanged()
                .collectLatest { auth ->
                    if (auth == null) {
                        _connectionState.value = EventStreamState.DISCONNECTED
                        _serverVersion.value = null
                        _lastTranslationEvent.value = null
                        _lastScanEvent.value = null
                        return@collectLatest
                    }
                    runReconnectLoop()
                }
        }
    }

    /** Stops streaming and cancels any in-flight connection. */
    fun stop() {
        if (!started.compareAndSet(true, false)) return
        streamJob?.cancel()
        streamJob = null
        _connectionState.value = EventStreamState.DISCONNECTED
    }

    private suspend fun runReconnectLoop() {
        var attempt = 0
        while (currentCoroutineContext().isActive) {
            _connectionState.value = if (attempt == 0) {
                EventStreamState.CONNECTING
            } else {
                EventStreamState.RECONNECTING
            }
            val outcome = try {
                connectOnce()
            } catch (c: CancellationException) {
                throw c
            } catch (t: Throwable) {
                StreamOutcome.Retry(retryAfterMs = null, message = t.message)
            }
            when (outcome) {
                is StreamOutcome.ClosedAfterConnect -> {
                    // A healthy connection ended (server restart / proxy timeout): reconnect
                    // quickly rather than treating it as a failure.
                    attempt = 0
                    _connectionState.value = EventStreamState.RECONNECTING
                    delay(RECONNECT_BASE_MS + jitterMs())
                }
                is StreamOutcome.Retry -> {
                    attempt = (attempt + 1).coerceAtMost(MAX_BACKOFF_EXPONENT)
                    val waitMs = outcome.retryAfterMs ?: backoffDelayMs(attempt)
                    _connectionState.value = EventStreamState.RECONNECTING
                    delay(waitMs + jitterMs())
                }
                StreamOutcome.Unauthorized -> {
                    _connectionState.value = EventStreamState.UNAUTHORIZED
                    return
                }
                StreamOutcome.Unsupported -> {
                    _connectionState.value = EventStreamState.UNSUPPORTED
                    return
                }
            }
        }
    }

    private suspend fun connectOnce(): StreamOutcome = withContext(Dispatchers.IO) {
        val request = Request.Builder()
            .url(EVENTS_PLACEHOLDER_URL)
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache")
            .get()
            .build()
        val call = okHttpClient.newCall(request)
        // Cancelling the coroutine (auth change / stop) must close the stream socket.
        val handle = currentCoroutineContext()[Job]?.invokeOnCompletion { call.cancel() }
        try {
            call.execute().use { response ->
                val code = response.code
                when {
                    code == 200 -> streamResponse(response)
                    code == 401 || code == 403 -> StreamOutcome.Unauthorized
                    code == 404 || code == 405 || code == 406 || code == 501 -> StreamOutcome.Unsupported
                    code == 429 -> {
                        val retryAfterMs = RetryAfter.parseSeconds(response.header("Retry-After"))
                            ?.let { (it * 1000L).coerceAtMost(MAX_RETRY_AFTER_MS) }
                        StreamOutcome.Retry(retryAfterMs, "rate limited")
                    }
                    code >= 500 -> StreamOutcome.Retry(null, "HTTP $code")
                    // Other 4xx: retrying will not help; wait for a credential change.
                    else -> StreamOutcome.Unsupported
                }
            }
        } catch (e: IOException) {
            if (!currentCoroutineContext().isActive) {
                StreamOutcome.Retry(null, "cancelled")
            } else {
                StreamOutcome.Retry(null, e.message)
            }
        } finally {
            handle?.dispose()
        }
    }

    private suspend fun streamResponse(response: okhttp3.Response): StreamOutcome {
        _connectionState.value = EventStreamState.CONNECTED
        val source = response.body?.source()
            ?: return StreamOutcome.Retry(null, "empty event stream body")
        val parser = SseFrameParser()
        while (currentCoroutineContext().isActive) {
            val line = source.readUtf8Line() ?: break
            val frame = parser.feedLine(line) ?: continue
            dispatchFrame(frame)
        }
        return StreamOutcome.ClosedAfterConnect()
    }

    private fun dispatchFrame(frame: SseFrame) {
        val payload = runCatching {
            json.parseToJsonElement(frame.data) as? JsonObject
        }.getOrNull()
        _events.tryEmit(
            ServerEvent(
                event = frame.event,
                data = frame.data,
                payload = payload,
                id = frame.id,
            ),
        )
        when (frame.event) {
            EVENT_HELLO -> decodeOrNull<HelloEventDto>(frame.data)?.let { hello ->
                _serverVersion.value = hello.version
                _helloEvents.tryEmit(hello)
            }
            EVENT_SCAN -> decodeOrNull<ScanProgressEventDto>(frame.data)?.let { scan ->
                _lastScanEvent.value = scan
                _scanEvents.tryEmit(scan)
            }
            EVENT_TRANSLATION -> decodeOrNull<TranslationActiveJobDto>(frame.data)?.let { job ->
                _lastTranslationEvent.value = job
                _translationEvents.tryEmit(job)
            }
            EVENT_CHECKPOINT -> decodeOrNull<CheckpointEventDto>(frame.data)?.let { _checkpointEvents.tryEmit(it) }
            EVENT_SHUTDOWN -> decodeOrNull<ShutdownEventDto>(frame.data)?.let { _shutdownEvents.tryEmit(it) }
            EVENT_EXTERNAL_CONFIG -> decodeOrNull<ExternalConfigChangedEventDto>(frame.data)?.let {
                _externalConfigEvents.tryEmit(it)
            }
            else -> Unit
        }
    }

    private inline fun <reified T> decodeOrNull(data: String): T? =
        runCatching { json.decodeFromString<T>(data) }.getOrNull()

    private fun backoffDelayMs(attempt: Int): Long {
        val exponent = (attempt - 1).coerceIn(0, 5)
        return (RECONNECT_BASE_MS * (1L shl exponent)).coerceAtMost(MAX_RECONNECT_MS)
    }

    private fun jitterMs(): Long = Random.nextLong(0L, 250L)

    private sealed interface StreamOutcome {
        data class ClosedAfterConnect(val retryAfterMs: Long? = null) : StreamOutcome
        data class Retry(val retryAfterMs: Long?, val message: String?) : StreamOutcome
        data object Unauthorized : StreamOutcome
        data object Unsupported : StreamOutcome
    }

    companion object {
        const val EVENTS_PATH = "/api/v1/events"
        const val EVENTS_PLACEHOLDER_URL = "http://luthesca.local/api/v1/events"
        const val RECONNECT_BASE_MS = 1_500L
        const val MAX_RECONNECT_MS = 30_000L
        const val MAX_RETRY_AFTER_MS = 60_000L
        private const val MAX_BACKOFF_EXPONENT = 5
        private const val EVENT_HELLO = "hello"
        private const val EVENT_SCAN = "scan"
        private const val EVENT_TRANSLATION = "ao3_translation"
        private const val EVENT_CHECKPOINT = "checkpoint"
        private const val EVENT_SHUTDOWN = "shutdown"
        private const val EVENT_EXTERNAL_CONFIG = "external_config_changed"
    }
}
