package dev.luthesca.mobile

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import dagger.hilt.android.AndroidEntryPoint
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.ui.navigation.LuthescaAppShell
import dev.luthesca.mobile.ui.theme.AppThemeMode
import dev.luthesca.mobile.ui.theme.LuthescaTheme
import javax.inject.Inject

@AndroidEntryPoint
class MainActivity : ComponentActivity() {

    @Inject
    lateinit var credentialsStore: ServerCredentialsStore

    @Inject
    lateinit var rustBackend: RustBackend

    private var primed by mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        val splashScreen = installSplashScreen()
        splashScreen.setKeepOnScreenCondition { !primed }
        super.onCreate(savedInstanceState)

        setContent {
            val uiPrefs by credentialsStore.uiPrefsFlow.collectAsState(initial = AppUiPrefs())
            val creds by credentialsStore.credentialsFlow.collectAsState(initial = null)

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
                credentialsStore.primeCache()
                primed = true
            }

            LaunchedEffect(creds?.serverUrl, creds?.apiKey) {
                val c = creds
                if (c != null) {
                    rustBackend.syncAuth(c.serverUrl, c.apiKey)
                }
            }

            LuthescaTheme(
                themeMode = uiPrefs.themeMode,
                dynamicColor = uiPrefs.dynamicColor,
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
