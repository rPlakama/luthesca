package dev.luthesca.mobile.core.sync

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.network.LuthescaApi
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import dev.luthesca.mobile.core.rust.RustBackend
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
import javax.inject.Inject
import javax.inject.Singleton

private val Context.outboxDataStore: DataStore<Preferences> by preferencesDataStore(name = "luthesca_progress_outbox")

@Serializable
data class PendingProgressEntry(
    val workId: String,
    val request: ProgressUpdateRequest,
)

/**
 * Serialized, app-scoped reading progress sync manager inspired by Mihon's ReaderViewModel:
 * - Debounces normal page/block turns by [DEBOUNCE_MS] (2 seconds).
 * - Flushes immediately on chapter completion or reader exit.
 * - Serializes writes behind a fair [Mutex] so closing the reader never drops progress.
 * - Persists failed writes into a DataStore outbox keyed by `workId` (preserving `updated_at`
 *   for Luthesca's stale-write guard) and automatically drains when connectivity returns.
 */
@Singleton
class ProgressSyncManager @Inject constructor(
    @ApplicationContext private val context: Context,
    private val api: LuthescaApi,
    private val rustBackend: RustBackend,
    private val json: Json,
    private val appScope: CoroutineScope,
) {
    private val writeMutex = Mutex()
    private val debounceJobs = mutableMapOf<String, Job>()
    private val outboxSerializer = MapSerializer(String.serializer(), PendingProgressEntry.serializer())

    val pendingCountFlow: Flow<Int> = context.outboxDataStore.data
        .map { it[KEY_OUTBOX] }
        .distinctUntilChanged()
        .map { decodeOutbox(it).size }

    fun flushAo3ProgressNow(
        workId: String,
        chapterIdx: Int,
        blockIdx: Int,
        charOffset: Int,
        pct: Double,
    ) {
        appScope.launch {
            runCatching {
                api.ao3UpsertProgress(
                    workId = workId,
                    body = dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest(
                        chapterIdx = chapterIdx,
                        blockIdx = blockIdx,
                        charOffset = charOffset,
                        pct = pct,
                    ),
                )
            }.onSuccess {
                rustBackend.invalidatePrefix("/api/v1/ao3/continue")
                rustBackend.invalidatePrefix("/api/v1/ao3/works/$workId")
            }
        }
    }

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

        synchronized(debounceJobs) {
            debounceJobs[workId]?.cancel()
            debounceJobs[workId] = appScope.launch {
                if (!immediate && !completed) {
                    delay(DEBOUNCE_MS)
                }
                sendOrEnqueue(workId, payload)
            }
        }
    }

    fun flushNow(workId: String, request: ProgressUpdateRequest) {
        synchronized(debounceJobs) {
            debounceJobs[workId]?.cancel()
            debounceJobs.remove(workId)
        }
        appScope.launch {
            sendOrEnqueue(workId, request)
        }
    }

    suspend fun drainOutbox() {
        writeMutex.withLock {
            val current = readOutbox()
            if (current.isEmpty()) return
            val remaining = current.toMutableMap()
            for ((workId, entry) in current) {
                val ok = runCatching {
                    api.upsertProgress(workId, entry.request)
                }.isSuccess
                if (ok) {
                    remaining.remove(workId)
                    invalidateAfterProgressWrite(workId)
                } else {
                    break // Network still down; stop draining
                }
            }
            if (remaining.size != current.size) {
                writeOutbox(remaining)
            }
        }
    }

    private suspend fun sendOrEnqueue(workId: String, request: ProgressUpdateRequest) {
        writeMutex.withLock {
            val ok = runCatching {
                api.upsertProgress(workId, request)
            }.isSuccess

            val current = readOutbox().toMutableMap()
            if (ok) {
                invalidateAfterProgressWrite(workId)
                if (current.remove(workId) != null) {
                    writeOutbox(current)
                }
            } else {
                current[workId] = PendingProgressEntry(workId, request)
                writeOutbox(current)
            }
        }
    }

    private suspend fun invalidateAfterProgressWrite(workId: String) {
        rustBackend.invalidatePrefix("/api/v1/history/continue")
        rustBackend.invalidatePrefix("/api/v1/works/$workId")
        rustBackend.invalidatePrefix("/api/v1/series")
    }

    private suspend fun readOutbox(): Map<String, PendingProgressEntry> {
        val raw = context.outboxDataStore.data.first()[KEY_OUTBOX]
        return decodeOutbox(raw)
    }

    private suspend fun writeOutbox(map: Map<String, PendingProgressEntry>) {
        context.outboxDataStore.edit { prefs ->
            if (map.isEmpty()) {
                prefs.remove(KEY_OUTBOX)
            } else {
                prefs[KEY_OUTBOX] = json.encodeToString(outboxSerializer, map)
            }
        }
    }

    private fun decodeOutbox(raw: String?): Map<String, PendingProgressEntry> {
        if (raw.isNullOrBlank()) return emptyMap()
        return runCatching { json.decodeFromString(outboxSerializer, raw) }.getOrDefault(emptyMap())
    }

    companion object {
        const val DEBOUNCE_MS = 2_000L
        private val KEY_OUTBOX = stringPreferencesKey("pending_progress_map_v1")
    }
}
