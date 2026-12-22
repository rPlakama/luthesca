package dev.luthesca.mobile.core.sync

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.MutablePreferences
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.network.LuthescaApi
import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.rust.RustBackend
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json
import okhttp3.ResponseBody
import retrofit2.HttpException
import retrofit2.Response
import java.io.IOException
import javax.inject.Inject
import javax.inject.Singleton

private val Context.outboxDataStore: DataStore<Preferences> by preferencesDataStore(name = "luthesca_progress_outbox")

@Serializable
data class PendingProgressEntry(
    val workId: String,
    /** `"local"` for local works, `"ao3"` for AO3 works. */
    val source: String = SOURCE_LOCAL,
    val request: ProgressUpdateRequest? = null,
    val ao3Request: Ao3ProgressUpdateRequest? = null,
    /** Local timestamp used to order/guard outbox overwrites (`updatedAt`). */
    val updatedAt: Long = 0L,
) {
    val effectiveUpdatedAt: Long
        get() = if (updatedAt > 0L) updatedAt else request?.updatedAt ?: 0L

    val isAo3: Boolean get() = source == SOURCE_AO3

    val isWellFormed: Boolean
        get() = workId.isNotBlank() && if (isAo3) ao3Request != null else request != null

    companion object {
        const val SOURCE_LOCAL = "local"
        const val SOURCE_AO3 = "ao3"
    }
}

/**
 * Serialized, app-scoped reading progress sync manager inspired by Mihon's ReaderViewModel:
 * - Debounces normal page/block turns by [DEBOUNCE_MS] (2 seconds).
 * - Flushes immediately on chapter completion or reader exit.
 * - Persists failed writes into a DataStore outbox tagged with `source` (`local` / `ao3`),
 *   keyed by `<source>:<workId>` (legacy `workId`-only keys are still read/removed), and
 *   guarded by `updatedAt` so a stale success never clobbers newer failed progress.
 * - Never holds [writeMutex] across network I/O; [writeMutex] only guards outbox
 *   read-modify-write edits. A separate [drainMutex] serializes drain passes.
 * - `drainOutbox()` only stops at transient failures (IO, 5xx, 408, 429); permanent 4xx
 *   entries (e.g., a deleted work or revoked permission) are dropped so one bad entry can
 *   never block the whole queue.
 */
@Singleton
class ProgressSyncManager @Inject constructor(
    @ApplicationContext private val context: Context,
    private val api: LuthescaApi,
    private val rustBackend: RustBackend,
    private val json: Json,
    private val appScope: CoroutineScope,
) {
    /** Guards outbox read-modify-write edits only — never held across network I/O. */
    private val writeMutex = Mutex()

    /** Serializes outbox drain passes (held across network I/O by design). */
    private val drainMutex = Mutex()

    private val debounceJobs = mutableMapOf<String, Job>()
    private val outboxSerializer = MapSerializer(String.serializer(), PendingProgressEntry.serializer())

    val pendingCountFlow: Flow<Int> = context.outboxDataStore.data
        .map { it[KEY_OUTBOX] }
        .distinctUntilChanged()
        .map { decodeOutbox(it).size }

    // ── Local work progress ──────────────────────────────────────────────────────────────────

    fun reportProgress(
        workId: String,
        chapterIdx: Int = 1,
        pageIdx: Int = 0,
        blockIdx: Int = 0,
        charOffset: Int = 0,
        pct: Double = 0.0,
        completed: Boolean = false,
        immediate: Boolean = false,
    ) {
        val payload = ProgressUpdateRequest(
            chapterIdx = chapterIdx.coerceAtLeast(1),
            pageIdx = pageIdx.coerceAtLeast(0),
            blockIdx = blockIdx.coerceAtLeast(0),
            charOffset = charOffset.coerceAtLeast(0),
            pct = pct.coerceIn(0.0, 1.0),
            completed = completed,
            updatedAt = System.currentTimeMillis(),
        )
        val updatedAt = payload.updatedAt ?: System.currentTimeMillis()
        scheduleSend(
            key = outboxKey(PendingProgressEntry.SOURCE_LOCAL, workId),
            delayMs = if (immediate || completed) 0L else DEBOUNCE_MS,
        ) {
            sendOrEnqueue(
                source = PendingProgressEntry.SOURCE_LOCAL,
                workId = workId,
                updatedAt = updatedAt,
                request = payload,
            )
        }
    }

    fun flushNow(workId: String, request: ProgressUpdateRequest) {
        cancelPending(workId, PendingProgressEntry.SOURCE_LOCAL)
        val updatedAt = request.updatedAt ?: System.currentTimeMillis()
        appScope.launch {
            sendOrEnqueue(
                source = PendingProgressEntry.SOURCE_LOCAL,
                workId = workId,
                updatedAt = updatedAt,
                request = request,
            )
        }
    }

    // ── AO3 progress ─────────────────────────────────────────────────────────────────────────

    /**
     * Debounced AO3 progress report. Mirrors [reportProgress] for AO3 works: writes are
     * serialized behind the same outbox, tagged `source = "ao3"`, and drained via
     * `PUT /api/v1/ao3/works/{id}/progress`.
     */
    fun reportAo3Progress(
        workId: String,
        chapterIdx: Int = 1,
        blockIdx: Int = 0,
        charOffset: Int = 0,
        pct: Double = 0.0,
        immediate: Boolean = false,
    ) {
        val payload = Ao3ProgressUpdateRequest(
            chapterIdx = chapterIdx.coerceAtLeast(1),
            blockIdx = blockIdx.coerceAtLeast(0),
            charOffset = charOffset.coerceAtLeast(0),
            pct = pct.coerceIn(0.0, 1.0),
        )
        scheduleSend(
            key = outboxKey(PendingProgressEntry.SOURCE_AO3, workId),
            delayMs = if (immediate) 0L else DEBOUNCE_MS,
        ) {
            sendOrEnqueue(
                source = PendingProgressEntry.SOURCE_AO3,
                workId = workId,
                updatedAt = System.currentTimeMillis(),
                ao3Request = payload,
            )
        }
    }

    /**
     * Flushes AO3 progress immediately (reader exit / chapter completion). Kept
     * source-compatible with the previous direct-send implementation; failures now land in
     * the source-tagged outbox instead of being dropped.
     */
    fun flushAo3ProgressNow(
        workId: String,
        chapterIdx: Int,
        blockIdx: Int,
        charOffset: Int,
        pct: Double,
    ) {
        val payload = Ao3ProgressUpdateRequest(
            chapterIdx = chapterIdx.coerceAtLeast(1),
            blockIdx = blockIdx.coerceAtLeast(0),
            charOffset = charOffset.coerceAtLeast(0),
            pct = pct.coerceIn(0.0, 1.0),
        )
        cancelPending(workId, PendingProgressEntry.SOURCE_AO3)
        val updatedAt = System.currentTimeMillis()
        appScope.launch {
            sendOrEnqueue(
                source = PendingProgressEntry.SOURCE_AO3,
                workId = workId,
                updatedAt = updatedAt,
                ao3Request = payload,
            )
        }
    }

    /** Cancels a pending debounce job for `(workId, source)`; no-op when none is pending. */
    fun cancelPending(workId: String, source: String = PendingProgressEntry.SOURCE_LOCAL) {
        val key = outboxKey(source, workId)
        synchronized(debounceJobs) {
            debounceJobs.remove(key)?.cancel()
        }
    }

    // ── Connectivity / drain ─────────────────────────────────────────────────────────────────

    fun startConnectivityObserver() {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        runCatching {
            cm.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val caps = cm.getNetworkCapabilities(network)
                    if (caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true) {
                        appScope.launch { drainOutbox() }
                    }
                }
            })
        }
        appScope.launch { drainOutbox() }
    }

    suspend fun drainOutbox() {
        if (!drainMutex.tryLock()) return
        try {
            val current = readOutbox()
            if (current.isEmpty()) return
            for ((key, entry) in current) {
                if (!entry.isWellFormed) {
                    // Corrupt/legacy-incompatible entry: quarantine by dropping it.
                    removeOutboxEntry(key, entry)
                    continue
                }
                val result = runSend { sendEntry(entry) }
                if (result.isSuccess) {
                    invalidateAfterWrite(entry.source, entry.workId)
                    removeOutboxEntry(key, entry)
                } else {
                    val error = result.exceptionOrNull() ?: return
                    if (isTransientProgressFailure(error)) {
                        break // Network still down / rate limited; retry on next drain.
                    }
                    // Permanent 4xx: drop so a deleted work cannot head-of-line block the queue.
                    removeOutboxEntry(key, entry)
                }
            }
        } finally {
            drainMutex.unlock()
        }
    }

    // ── Internals ────────────────────────────────────────────────────────────────────────────

    private fun scheduleSend(key: String, delayMs: Long, block: suspend () -> Unit) {
        synchronized(debounceJobs) {
            debounceJobs[key]?.cancel()
            debounceJobs[key] = appScope.launch {
                if (delayMs > 0L) delay(delayMs)
                block()
            }
        }
    }

    private suspend fun sendOrEnqueue(
        source: String,
        workId: String,
        updatedAt: Long,
        request: ProgressUpdateRequest? = null,
        ao3Request: Ao3ProgressUpdateRequest? = null,
    ) {
        val entry = PendingProgressEntry(
            workId = workId,
            source = source,
            request = request,
            ao3Request = ao3Request,
            updatedAt = updatedAt,
        )
        // Network I/O happens outside writeMutex so outbox edits never block on the network.
        val result = runSend { sendEntry(entry) }
        if (result.isSuccess) {
            invalidateAfterWrite(source, workId)
            removeOutboxEntryFor(source, workId, updatedAt)
        } else {
            val error = result.exceptionOrNull()
            if (error != null && !isTransientProgressFailure(error)) {
                // Permanent 4xx: do not persist a doomed entry; drop any older pending one.
                removeOutboxEntryFor(source, workId, updatedAt)
            } else {
                enqueueEntry(entry)
            }
        }
    }

    private suspend fun sendEntry(entry: PendingProgressEntry) {
        if (entry.isAo3) {
            val payload = entry.ao3Request ?: error("Missing AO3 progress payload")
            val resp = api.ao3UpsertProgress(entry.workId, payload)
            requireSuccess(resp)
        } else {
            val payload = entry.request ?: error("Missing local progress payload")
            api.upsertProgress(entry.workId, payload)
        }
    }

    private fun requireSuccess(resp: Response<ResponseBody>) {
        if (!resp.isSuccessful) throw HttpException(resp)
        resp.body()?.close()
    }

    private suspend fun runSend(block: suspend () -> Unit): Result<Unit> = try {
        Result.success(block())
    } catch (c: CancellationException) {
        throw c
    } catch (t: Throwable) {
        Result.failure(t)
    }

    private suspend fun invalidateAfterWrite(source: String, workId: String) {
        if (source == PendingProgressEntry.SOURCE_AO3) {
            rustBackend.invalidatePrefix("/api/v1/ao3/continue")
            rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
        } else {
            rustBackend.invalidatePrefix("/api/v1/history/continue")
            rustBackend.invalidatePrefix("/api/v1/works/$workId")
            rustBackend.invalidatePrefix("/api/v1/series")
        }
    }

    // ── Outbox persistence (writeMutex only around these edits) ──────────────────────────────

    private suspend fun enqueueEntry(entry: PendingProgressEntry) {
        writeMutex.withLock {
            context.outboxDataStore.edit { prefs ->
                val map = decodeOutbox(prefs[KEY_OUTBOX]).toMutableMap()
                val key = findKey(map, entry.workId, entry.source)
                    ?: outboxKey(entry.source, entry.workId)
                val existing = map[key]
                // Guard: an older failed report must never overwrite newer pending progress.
                if (existing == null || existing.effectiveUpdatedAt <= entry.effectiveUpdatedAt) {
                    map[key] = entry
                }
                writeOutboxToPrefs(prefs, map)
            }
        }
    }

    /**
     * Removes the entry for `(source, workId)` only when its pending `updatedAt` is not newer
     * than the write that just completed/was rejected, so a concurrent newer failure survives.
     */
    private suspend fun removeOutboxEntryFor(source: String, workId: String, notNewerThan: Long) {
        writeMutex.withLock {
            context.outboxDataStore.edit { prefs ->
                val map = decodeOutbox(prefs[KEY_OUTBOX]).toMutableMap()
                val key = findKey(map, workId, source) ?: return@edit
                val existing = map[key] ?: return@edit
                if (existing.effectiveUpdatedAt <= notNewerThan) {
                    map.remove(key)
                    writeOutboxToPrefs(prefs, map)
                }
            }
        }
    }

    private suspend fun removeOutboxEntry(key: String, expected: PendingProgressEntry) {
        writeMutex.withLock {
            context.outboxDataStore.edit { prefs ->
                val map = decodeOutbox(prefs[KEY_OUTBOX]).toMutableMap()
                val current = map[key] ?: return@edit
                // Never delete a newer entry that replaced the one we attempted.
                if (current.effectiveUpdatedAt == expected.effectiveUpdatedAt &&
                    current.source == expected.source
                ) {
                    map.remove(key)
                    writeOutboxToPrefs(prefs, map)
                }
            }
        }
    }

    private fun writeOutboxToPrefs(prefs: MutablePreferences, map: Map<String, PendingProgressEntry>) {
        if (map.isEmpty()) {
            prefs.remove(KEY_OUTBOX)
        } else {
            prefs[KEY_OUTBOX] = json.encodeToString(outboxSerializer, map)
        }
    }

    private suspend fun readOutbox(): Map<String, PendingProgressEntry> {
        val raw = context.outboxDataStore.data.first()[KEY_OUTBOX]
        return decodeOutbox(raw)
    }

    private fun decodeOutbox(raw: String?): Map<String, PendingProgressEntry> {
        if (raw.isNullOrBlank()) return emptyMap()
        return runCatching { json.decodeFromString(outboxSerializer, raw) }.getOrDefault(emptyMap())
    }

    private fun findKey(
        map: Map<String, PendingProgressEntry>,
        workId: String,
        source: String,
    ): String? = map.entries.firstOrNull { (_, entry) ->
        entry.workId == workId && entry.source == source
    }?.key

    private fun outboxKey(source: String, workId: String): String = "$source:$workId"

    companion object {
        const val DEBOUNCE_MS = 2_000L
        private val KEY_OUTBOX = stringPreferencesKey("pending_progress_map_v1")

        /**
         * Whether a failed progress write is worth retrying later.
         *
         * Transient: transport/IO failures, HTTP 408, HTTP 429 (`Retry-After`), and 5xx.
         * Permanent: other 4xx responses (deleted work, revoked access, bad payload) are
         * dropped so one entry cannot block the whole outbox queue.
         */
        internal fun isTransientProgressFailure(error: Throwable): Boolean = when (error) {
            is HttpException -> {
                val code = error.code()
                code == 408 || code == 429 || code >= 500
            }
            is IOException -> true
            // Unknown non-HTTP failure: keep the entry queued rather than lose progress.
            else -> true
        }
    }
}
