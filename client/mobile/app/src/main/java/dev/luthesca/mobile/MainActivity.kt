package dev.luthesca.mobile

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dagger.hilt.android.AndroidEntryPoint
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaApi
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

    private var primed by mutableStateOf(false)

    private val requestNotificationsLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { /* optional notification permission */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        val splashScreen = installSplashScreen()
        splashScreen.setKeepOnScreenCondition { !primed }
        super.onCreate(savedInstanceState)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestNotificationsLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }

        setContent {
            val uiPrefs by credentialsStore.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
            val creds by credentialsStore.credentialsFlow.collectAsStateWithLifecycle(initialValue = null)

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

            LaunchedEffect(Unit) {
                withContext(Dispatchers.IO) {
                    credentialsStore.primeCache()
                }
                primed = true
            }

            LaunchedEffect(creds?.serverUrl, creds?.apiKey) {
                val c = creds
                if (c != null) {
                    withContext(Dispatchers.IO) {
                        rustBackend.ensureInitialized()
                        rustBackend.syncAuth(c.serverUrl, c.apiKey)
                        // Refresh server feature flags (e.g. AO3 enabled) in background.
                        runCatching { api.clientMe() }.onSuccess { freshMe ->
                            credentialsStore.updateClientMe(freshMe)
                        }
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
