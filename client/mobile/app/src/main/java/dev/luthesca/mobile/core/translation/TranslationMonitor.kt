package dev.luthesca.mobile.core.translation

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import dev.luthesca.mobile.core.network.dto.TranslationAuditItemDto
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
import kotlinx.coroutines.launch
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Shared singleton that polls active server translation jobs, posts Android
 * progress & completion notifications, and invalidates local work/chapter
 * caches whenever a translation finishes so detail/reader screens update
 * immediately without waiting for TTL expiry.
 */
@Singleton
class TranslationMonitor @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LuthescaRepository,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _activeJob = MutableStateFlow<TranslationActiveJobDto?>(null)
    val activeJob: StateFlow<TranslationActiveJobDto?> = _activeJob.asStateFlow()

    private val _audit = MutableStateFlow<List<TranslationAuditItemDto>>(emptyList())
    val audit: StateFlow<List<TranslationAuditItemDto>> = _audit.asStateFlow()

    private val _completedWorkIds = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val completedWorkIds: SharedFlow<String> = _completedWorkIds.asSharedFlow()

    private var pollJob: Job? = null
    private var lastObservedRunningId: String? = null
    private var lastWorkTitle: String? = null

    init {
        ensureChannels()
    }

    fun trackStarted(workTitle: String? = null) {
        if (!workTitle.isNullOrBlank()) {
            lastWorkTitle = workTitle
        }
        startPolling()
    }

    fun refreshOnce() {
        scope.launch {
            pollStep()
            if (_activeJob.value?.isRunning == true) {
                startPolling()
            }
        }
    }

    fun startPolling() {
        if (pollJob?.isActive == true) return
        pollJob = scope.launch {
            while (true) {
                val running = pollStep()
                if (!running) break
                delay(2_000L)
            }
        }
    }

    suspend fun cancelActive(): Result<Unit> = runCatching {
        repository.cancelActiveTranslation()
        pollJob?.cancel()
        pollJob = null
        val prev = _activeJob.value
        if (prev != null) {
            _activeJob.value = prev.copy(status = "cancelled", state = "cancelled")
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

    private suspend fun pollStep(): Boolean {
        val resp = runCatching { repository.translationJobs(50) }.getOrNull() ?: return false
        val job = resp.active
        _activeJob.value = job
        _audit.value = resp.audit

        if (job != null && job.isRunning) {
            lastObservedRunningId = job.workId
            postProgressNotification(job)
            return true
        }

        // Transitioned from running -> terminal (completed / cancelled / failed)
        if (job != null && lastObservedRunningId != null) {
            lastObservedRunningId = null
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
        }
        return false
    }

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
    }
}
