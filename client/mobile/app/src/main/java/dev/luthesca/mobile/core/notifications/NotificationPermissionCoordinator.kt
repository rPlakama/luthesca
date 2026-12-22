package dev.luthesca.mobile.core.notifications

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.ContextCompat
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Defers the Android 13+ `POST_NOTIFICATIONS` runtime permission request until the user
 * actually starts a download or translation, instead of prompting immediately in
 * `MainActivity.onCreate` before the feature is understood.
 *
 * `MainActivity` observes [pending] and launches the system permission dialog once; the
 * request is only made once per process (and never when already granted or on API < 33).
 * Notifications remain best-effort: [dev.luthesca.mobile.core.translation.TranslationMonitor]
 * checks the permission before posting and simply skips posting when denied.
 */
@Singleton
class NotificationPermissionCoordinator @Inject constructor(
    @ApplicationContext private val context: Context,
) {
    private val _pending = MutableStateFlow(false)
    val pending: StateFlow<Boolean> = _pending.asStateFlow()

    private val requested = AtomicBoolean(false)

    /**
     * Requests the notification permission the first time a download or translation starts.
     * Safe to call from any thread and repeatedly; a no-op once satisfied/requested.
     */
    fun ensureRequested() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        if (hasPermission()) return
        if (!requested.compareAndSet(false, true)) return
        _pending.value = true
    }

    /** Called by `MainActivity` after launching the system permission dialog. */
    fun consume() {
        _pending.value = false
    }

    private fun hasPermission(): Boolean = ContextCompat.checkSelfPermission(
        context,
        Manifest.permission.POST_NOTIFICATIONS,
    ) == PackageManager.PERMISSION_GRANTED
}
