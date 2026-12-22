package dev.luthesca.mobile.core.prefs

import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Two-way sync between on-device preferences and the account's `/api/v1/prefs` document.
 *
 * Lifecycle (per authenticated account/server):
 * 1. Fetch the remote prefs once (`GET /api/v1/prefs`, fresh) and apply known values onto
 *    the local DataStore snapshot in one atomic edit — remote wins on startup/account switch,
 *    while keys absent from the remote document keep their local values.
 * 2. Observe local UI/manga/novel prefs. Any local change that differs from both the last
 *    locally-observed value and the last known server value is debounced ([DEBOUNCE_MS]) and
 *    PATCHed as a minimal nested diff, so Web-only keys are never clobbered.
 * 3. A brand-new account (server has no prefs yet) receives the device's current prefs on
 *    first sync once.
 *
 * Sync is best-effort like the Web client: failures are ignored and retried on the next
 * local change or app start. Only [PrefsSyncMapper.KNOWN_KEYS] are exchanged; device-local
 * download storage preferences are never synced.
 */
@Singleton
class PrefsSyncManager @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val appScope: CoroutineScope,
) {
    private val started = AtomicBoolean(false)

    /** Starts observing credentials/prefs. Idempotent; call once from the Application. */
    fun start() {
        if (!started.compareAndSet(false, true)) return
        appScope.launch {
            store.credentialsFlow
                .map { creds -> creds?.let { "${it.serverUrl}|${it.clientMe?.account?.id.orEmpty()}" } }
                .distinctUntilChanged()
                .collectLatest { accountKey ->
                    if (accountKey == null) return@collectLatest
                    syncAccount()
                }
        }
    }

    private suspend fun syncAccount() {
        var localUi = store.uiPrefsFlow.first()
        var localManga = store.mangaPrefsFlow.first()
        var localNovel = store.novelPrefsFlow.first()

        val lastLocalRef = AtomicReference(
            PrefsSyncMapper.localFlat(localUi, localManga, localNovel),
        )
        val serverRef = AtomicReference<Map<String, JsonElement>>(emptyMap())

        val remote = runCatching { repository.prefs(forceRefresh = true).prefs }.getOrNull()
        if (remote != null) {
            val (ui, manga, novel) = PrefsSyncMapper.applyRemote(localUi, localManga, localNovel, remote)
            if (ui != localUi || manga != localManga || novel != localNovel) {
                store.applySyncedPrefs(ui, manga, novel)
            }
            localUi = ui
            localManga = manga
            localNovel = novel
            lastLocalRef.set(PrefsSyncMapper.localFlat(ui, manga, novel))
            serverRef.set(PrefsSyncMapper.remoteFlat(remote))
        }

        val pendingRef = AtomicReference<Map<String, JsonElement>>(emptyMap())
        var debounceJob: Job? = null
        try {
            combine(
                store.uiPrefsFlow,
                store.mangaPrefsFlow,
                store.novelPrefsFlow,
            ) { ui, manga, novel -> Triple(ui, manga, novel) }
                .distinctUntilChanged()
                .collect { (ui, manga, novel) ->
                    val currentFlat = PrefsSyncMapper.localFlat(ui, manga, novel)
                    val patch = PrefsSyncMapper.computePatch(
                        current = currentFlat,
                        lastLocal = lastLocalRef.get(),
                        server = serverRef.get(),
                    )
                    if (patch.isEmpty()) return@collect
                    pendingRef.updateAndGet { it + patch }
                    debounceJob?.cancel()
                    debounceJob = appScope.launch {
                        delay(DEBOUNCE_MS)
                        val toSend = pendingRef.getAndSet(emptyMap())
                        if (toSend.isEmpty()) return@launch
                        val result = runCatching {
                            repository.patchPrefs(PrefsSyncMapper.buildPatch(toSend))
                        }
                        if (result.isSuccess) {
                            lastLocalRef.updateAndGet { it + toSend }
                            serverRef.updateAndGet { it + toSend }
                        }
                    }
                }
        } finally {
            debounceJob?.cancel()
        }
    }

    companion object {
        const val DEBOUNCE_MS = 400L
    }
}
