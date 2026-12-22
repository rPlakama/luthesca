package dev.luthesca.mobile.core.translation

import android.Manifest
import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.network.EventStreamClient
import dev.luthesca.mobile.core.network.EventStreamState
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import dev.luthesca.mobile.core.network.dto.TranslationAuditItemDto
import dev.luthesca.mobile.core.notifications.NotificationPermissionCoordinator
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Shared singleton that tracks active server translation jobs, posts Android progress &
 * completion notifications, and invalidates local work/chapter caches whenever a
 * translation finishes so detail/reader screens update immediately.
 *
 * Live progress is driven by [EventStreamClient]'s `ao3_translation` SSE events, replacing
 * the old 2-second polling loop. A slower fallback poll (5 s) is started only when the
 * server reports the SSE endpoint as unsupported (`404`/`405`), so older servers still
 * surface progress. `POST_NOTIFICATIONS` is requested lazily the first time a translation
 * starts (via [NotificationPermissionCoordinator]).
 */
@Singleton
class TranslationMonitor @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LuthescaRepository,
    private val eventStream: EventStreamClient,
    private val notificationPermission: NotificationPermissionCoordinator,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _activeJob = MutableStateFlow<TranslationActiveJobDto?>(null)
    val activeJob: StateFlow<TranslationActiveJobDto?> = _activeJob.asStateFlow()

    private val _audit = MutableStateFlow<List<TranslationAuditItemDto>>(emptyList())
    val audit: StateFlow<List<TranslationAuditItemDto>> = _audit.asStateFlow()

    private val _completedWorkIds = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val completedWorkIds: SharedFlow<String> = _completedWorkIds.asSharedFlow()

    private var fallbackPollJob: Job? = null
    private var lastObservedRunningId: String? = null
    private var lastWorkTitle: String? = null
    private var lastTerminalEventKey: String? = null

    init {
        ensureChannels()
        // Live translation progress via the shared /api/v1/events SSE stream.
        scope.launch {
            eventStream.translationEvents.collect { job -> onLiveTranslation(job) }
        }
        // Fallback polling is only ever used when the server does not expose SSE.
        scope.launch {
            eventStream.connectionState.collect { state ->
                when (state) {
                    EventStreamState.CONNECTED -> stopFallbackPolling()
                    EventStreamState.UNSUPPORTED -> {
                        if (_activeJob.value?.isRunning == true) startFallbackPolling()
                    }
                    else -> Unit
                }
            }
        }
        eventStream.start()
        // Seed a running job that may have arrived between SSE connect and monitor creation.
        eventStream.lastTranslationEvent.value?.takeIf { it.isRunning }?.let { job ->
            scope.launch { onLiveTranslation(job) }
        }
    }

    /** Called when the user starts a translation; ensures live updates + lazy permission ask. */
    fun trackStarted(workTitle: String? = null) {
        if (!workTitle.isNullOrBlank()) {
            lastWorkTitle = workTitle
        }
        notificationPermission.ensureRequested()
        eventStream.start()
        refreshOnce()
    }

    /** Fetches current jobs once to seed state/audit (no polling loop). */
    fun refreshOnce() {
        scope.launch {
            pollStep()
            if (_activeJob.value?.isRunning == true &&
                eventStream.connectionState.value == EventStreamState.UNSUPPORTED
            ) {
                startFallbackPolling()
            }
        }
    }

    /**
     * Ensures progress updates are flowing. Live mode is SSE; a 5 s fallback poll runs only
     * when the server reports the SSE endpoint as unsupported.
     */
    fun startPolling() {
        eventStream.start()
        refreshOnce()
    }

    suspend fun cancelActive(): Result<Unit> = runCatching {
        repository.cancelActiveTranslation()
        stopFallbackPolling()
        val prev = _activeJob.value
        if (prev != null) {
            _activeJob.value = prev.copy(status = "cancelled", state = "cancelled")
            lastTerminalEventKey = "${prev.workId}:${prev.chapterIdx}:cancelled"
        }
        lastObservedRunningId = null
        NotificationManagerCompat.from(context).cancel(PROGRESS_NOTIFICATION_ID)
        postResultNotification(
            title = "Translation cancelled",
            body = lastWorkTitle ?: prev?.workId?.removePrefix("local:")?.let { "Work $it" } ?: "Active job stopped",
        )
        // Refresh server state once so audit/active reflect cancellation cleanly.
        runCatching { pollStep() }
    }

    // ── SSE live path ────────────────────────────────────────────────────────────────────────

    private suspend fun onLiveTranslation(job: TranslationActiveJobDto) {
        _activeJob.value = job
        if (job.isRunning) {
            lastObservedRunningId = job.workId
            lastTerminalEventKey = null
            notificationPermission.ensureRequested()
            postProgressNotification(job)
            return
        }
        val terminalKey = "${job.workId}:${job.chapterIdx}:${job.effectiveStatus}"
        if (terminalKey == lastTerminalEventKey) return
        lastTerminalEventKey = terminalKey
        lastObservedRunningId = null
        stopFallbackPolling()
        NotificationManagerCompat.from(context).cancel(PROGRESS_NOTIFICATION_ID)
        val label = lastWorkTitle ?: "Work ${job.workId.removePrefix("local:")}"
        when {
            job.isCompleted -> {
                repository.invalidateTranslationCaches(job.workId)
                _completedWorkIds.tryEmit(job.workId.removePrefix("local:"))
                postResultNotification(
                    title = "Translation complete (${job.targetLang.uppercase()})",
                    body = "$label • Chapter ${job.chapterIdx} is ready to read",
                )
            }
            job.isFailed -> {
                postResultNotification(
                    title = "Translation failed",
                    body = job.error?.take(120) ?: "$label • Chapter ${job.chapterIdx}",
                )
            }
            job.isCancelled -> {
                postResultNotification(
                    title = "Translation cancelled",
                    body = "$label • Chapter ${job.chapterIdx}",
                )
            }
        }
        refreshJobsMetadata()
    }

    // ── One-shot / fallback poll path ────────────────────────────────────────────────────────

    private suspend fun pollStep(): Boolean {
        val resp = runCatching { repository.translationJobs(50) }.getOrNull() ?: return false
        val job = resp.active
        _audit.value = resp.audit

        if (job != null && job.isRunning) {
            _activeJob.value = job
            lastObservedRunningId = job.workId
            lastTerminalEventKey = null
            notificationPermission.ensureRequested()
            postProgressNotification(job)
            return true
        }

        if (job != null) {
            // Transitioned from running -> terminal (completed / cancelled / failed), or a
            // stale terminal row loaded on first refresh. Only announce real transitions.
            if (lastObservedRunningId != null) {
                onLiveTranslation(job)
            } else {
                _activeJob.value = job
            }
        } else if (lastObservedRunningId != null) {
            lastObservedRunningId = null
            NotificationManagerCompat.from(context).cancel(PROGRESS_NOTIFICATION_ID)
        } else {
            _activeJob.value = null
        }
        return false
    }

    /** Refreshes the audit trail (and active state if still running) after a terminal event. */
    private suspend fun refreshJobsMetadata() {
        val resp = runCatching { repository.translationJobs(50) }.getOrNull() ?: return
        _audit.value = resp.audit
        val active = resp.active
        if (active != null && active.isRunning) {
            _activeJob.value = active
            lastObservedRunningId = active.workId
            postProgressNotification(active)
        }
    }

    private fun startFallbackPolling() {
        if (fallbackPollJob?.isActive == true) return
        fallbackPollJob = scope.launch {
            while (isActive) {
                val running = pollStep()
                if (!running) break
                delay(FALLBACK_POLL_MS)
            }
        }
    }

    private fun stopFallbackPolling() {
        fallbackPollJob?.cancel()
        fallbackPollJob = null
    }

    // ── Notifications ────────────────────────────────────────────────────────────────────────

    private fun canPostNotifications(): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) return false
        }
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    @SuppressLint("MissingPermission") // Guarded by canPostNotifications(): POST_NOTIFICATIONS + areNotificationsEnabled()
    private fun postProgressNotification(job: TranslationActiveJobDto) {
        if (!canPostNotifications()) return
        val label = lastWorkTitle ?: "Work ${job.workId.removePrefix("local:")}"
        val total = job.effectiveTotalChunks
        val done = job.doneChunks
        val indeterminate = total <= 0
        val contentText = if (total > 0) {
            "Ch. ${job.chapterIdx} • $done/$total chunks (${job.progressPercent}%)"
        } else {
            "Ch. ${job.chapterIdx} • Starting translation…"
        }
        val notif = NotificationCompat.Builder(context, PROGRESS_CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("Translating $label (${job.targetLang.uppercase()})")
            .setContentText(contentText)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setProgress(total.coerceAtLeast(100), if (total > 0) done else 0, indeterminate)
            .build()
        runCatching {
            NotificationManagerCompat.from(context).notify(PROGRESS_NOTIFICATION_ID, notif)
        }
    }

    @SuppressLint("MissingPermission") // Guarded by canPostNotifications(): POST_NOTIFICATIONS + areNotificationsEnabled()
    private fun postResultNotification(title: String, body: String) {
        if (!canPostNotifications()) return
        val notif = NotificationCompat.Builder(context, RESULT_CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .build()
        runCatching {
            NotificationManagerCompat.from(context).notify(RESULT_NOTIFICATION_ID, notif)
        }
    }

    private fun ensureChannels() {
        val mgr = context.getSystemService(NotificationManager::class.java) ?: return
        mgr.createNotificationChannel(
            NotificationChannel(
                PROGRESS_CHANNEL_ID,
                "Translation Progress",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "Live progress updates while chapters are translating"
                setShowBadge(false)
            },
        )
        mgr.createNotificationChannel(
            NotificationChannel(
                RESULT_CHANNEL_ID,
                "Translation Complete",
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = "Alerts when a translation completes, fails, or is cancelled"
            },
        )
    }

    companion object {
        private const val PROGRESS_CHANNEL_ID = "luthesca_translation_progress"
        private const val RESULT_CHANNEL_ID = "luthesca_translation_result"
        private const val PROGRESS_NOTIFICATION_ID = 4101
        private const val RESULT_NOTIFICATION_ID = 4102

        /** Slower fallback cadence used only when `/api/v1/events` is unavailable. */
        const val FALLBACK_POLL_MS = 5_000L
    }
}
