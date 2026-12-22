package dev.luthesca.mobile

import android.Manifest
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dagger.hilt.android.AndroidEntryPoint
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaApi
import dev.luthesca.mobile.core.notifications.NotificationPermissionCoordinator
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.ui.navigation.LuthescaAppShell
import dev.luthesca.mobile.ui.theme.AppThemeMode
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import javax.inject.Inject

@AndroidEntryPoint
class MainActivity : ComponentActivity() {

    @Inject
    lateinit var credentialsStore: ServerCredentialsStore

    @Inject
    lateinit var rustBackend: RustBackend

    @Inject
    lateinit var api: LuthescaApi

    @Inject
    lateinit var notificationPermission: NotificationPermissionCoordinator

    private var primed by mutableStateOf(false)

    private val requestNotificationsLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { /* optional notification permission — notifications remain best-effort */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        val splashScreen = installSplashScreen()
        splashScreen.setKeepOnScreenCondition { !primed }
        super.onCreate(savedInstanceState)

        // POST_NOTIFICATIONS is intentionally NOT requested here on cold start. The
        // NotificationPermissionCoordinator asks lazily when the user starts their first
        // download or translation (WorkDownloadManager / TranslationMonitor).
        setContent {
            val uiPrefs by credentialsStore.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
            val creds by credentialsStore.credentialsFlow.collectAsStateWithLifecycle(initialValue = null)
            var hadCredentials by remember { mutableStateOf(false) }

            val isDark = when (uiPrefs.themeMode) {
                AppThemeMode.SYSTEM -> isSystemInDarkTheme()
                AppThemeMode.LIGHT -> false
                AppThemeMode.DARK -> true
            }

            // Mihon-inspired reactive edge-to-edge system bar contrast synced to in-app theme
            DisposableEffect(isDark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { isDark },
                    navigationBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { isDark },
                )
                onDispose {}
            }

            // Deferred POST_NOTIFICATIONS: launch the system dialog only when a download or
            // translation actually starts (pending flag set by the coordinator).
            LaunchedEffect(Unit) {
                notificationPermission.pending.collect { pending ->
                    if (pending) {
                        notificationPermission.consume()
                        requestNotificationsLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                    }
                }
            }

            LaunchedEffect(Unit) {
                withContext(Dispatchers.IO) {
                    credentialsStore.primeCache()
                }
                primed = true
            }

            LaunchedEffect(creds?.serverUrl, creds?.apiKey) {
                val c = creds
                if (c != null) {
                    hadCredentials = true
                    withContext(Dispatchers.IO) {
                        rustBackend.ensureInitialized()
                        rustBackend.syncAuth(c.serverUrl, c.apiKey)
                        // Refresh server feature flags (e.g. AO3 enabled) in background.
                        runCatching { api.clientMe() }.onSuccess { freshMe ->
                            credentialsStore.updateClientMe(freshMe)
                        }
                    }
                } else if (hadCredentials) {
                    // Credentials were cleared (sign-out): clear caches scoped to the
                    // previous account so nothing leaks to the next signed-in user.
                    hadCredentials = false
                    withContext(Dispatchers.IO) {
                        rustBackend.syncAuth("", "")
                    }
                }
            }

            LuthescaTheme(
                themeMode = uiPrefs.themeMode,
                amoledDark = uiPrefs.amoledDark,
                dynamicColor = uiPrefs.dynamicColor,
                seedColor = uiPrefs.customSeedColor,
            ) {
                if (primed) {
                    LuthescaAppShell(
                        isConnected = creds != null,
                        ao3Enabled = creds?.hasAo3Access == true,
                    )
                }
            }
        }
    }
}
