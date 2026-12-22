package dev.luthesca.mobile.core.auth

import android.content.Context
import androidx.compose.ui.graphics.Color
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.MutablePreferences
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.floatPreferencesKey
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.network.dto.ClientMeResponse
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.serialization.json.Json
import javax.inject.Inject
import javax.inject.Singleton

private val Context.luthescaDataStore: DataStore<Preferences> by preferencesDataStore(name = "luthesca_prefs")

data class ServerCredentials(
    val serverUrl: String,
    val apiKey: String,
    val clientMe: ClientMeResponse? = null,
) {
    val scopes: Set<String>
        get() = clientMe?.effectiveScopes.orEmpty()

    fun hasScope(scope: String): Boolean = scopes.isEmpty() || scope in scopes

    val hasAo3Access: Boolean
        get() = clientMe?.hasAo3Access == true

    val rateLimitPerMinute: Int
        get() = clientMe?.rateLimit?.requestsPerMinute?.coerceAtLeast(10) ?: 120
}

/** Snapshot of in-memory auth used to roll back a failed transient connect attempt. */
data class AuthSnapshot(
    val serverUrl: String?,
    val apiKey: String?,
)

data class AppUiPrefs(
    val themeMode: AppThemeMode = AppThemeMode.SYSTEM,
    val amoledDark: Boolean = false,
    val dynamicColor: Boolean = false,
    val coverDerivedColor: Boolean = true,
    val customSeedColorArgb: Long? = null,
    val downloadStorageMode: String = "EXTERNAL", // EXTERNAL, INTERNAL, CUSTOM
    val downloadTreeUri: String? = null,
    val downloadStorageLabel: String = "App external storage",
) {
    val customSeedColor: Color?
        get() = customSeedColorArgb?.let { Color(it.toInt()) }

    fun effectiveSeedColor(coverSeed: Color? = null): Color? =
        if (coverDerivedColor && coverSeed != null) coverSeed else customSeedColor
}

data class MangaReaderPrefs(
    val defaultMode: String = "AUTO", // AUTO, LTR, RTL, VERTICAL, WEBTOON, CONTINUOUS_VERTICAL
    val cropBorders: Boolean = true,
    val doublePageSpreadsOnWide: Boolean = true,
    val coverAloneInSpread: Boolean = true,
    val scaleType: String = "FIT_SCREEN", // FIT_SCREEN, FIT_WIDTH, FIT_HEIGHT, ORIGINAL, SMART_FIT
    val zoomStart: String = "AUTOMATIC", // AUTOMATIC, LEFT, RIGHT, CENTER
    val tapZonePreset: String = "L_SHAPED", // L_SHAPED, RIGHT_AND_LEFT, KINDLISH, EDGE, DISABLED
    val invertTapping: String = "NONE", // NONE, HORIZONTAL, VERTICAL, BOTH
    val volumeKeysEnabled: Boolean = true,
    val volumeKeysInverted: Boolean = false,
    val customBrightness: Int = 0, // -75..100, 0 = system
    val warmTintEnabled: Boolean = false,
    val warmTintAlpha: Float = 0.2f,
    val grayscale: Boolean = false,
    val invertColors: Boolean = false,
    val keepScreenOn: Boolean = true,
    val webtoonSidePaddingPercent: Int = 0,
    val showPageIndicator: Boolean = true,
)

data class NovelReaderPrefs(
    val layoutMode: String = "PAGINATED", // SCROLL, PAGINATED
    val fontFamily: String = "SERIF", // SERIF, SANS, MONO, SYSTEM
    val fontSizeSp: Float = 18f,
    val lineHeightMultiplier: Float = 1.55f,
    val paragraphSpacingDp: Float = 12f,
    val horizontalMarginDp: Float = 20f,
    val justifyText: Boolean = false,
    val theme: String = "MATERIAL_YOU", // MATERIAL_YOU, SEPIA, DARK, OLED
    val customBrightness: Int = 0,
    val volumeKeysEnabled: Boolean = true,
    val keepScreenOn: Boolean = true,
)

@Singleton
class ServerCredentialsStore @Inject constructor(
    @ApplicationContext private val context: Context,
    private val crypto: CryptoManager,
    private val json: Json,
) {
    private val dataStore = context.luthescaDataStore

    @Volatile
    var cachedUrl: String? = null
        private set

    @Volatile
    var cachedToken: String? = null
        private set

    @Volatile
    var cachedRateLimitRpm: Int = 120
        private set

    private val _credentialError = MutableStateFlow<String?>(null)

    /**
     * User-safe description of why a stored credential could not be decrypted (keystore key
     * invalidated/rotated/missing, corrupted ciphertext). `null` when credentials decrypted
     * normally or no credentials are stored. Collected by `ConnectViewModel` so the failure
     * is shown instead of silently dropping to the connect screen.
     */
    val credentialError: StateFlow<String?> = _credentialError.asStateFlow()

    val credentialsFlow: Flow<ServerCredentials?> = dataStore.data
        .map { prefs ->
            Triple(
                prefs[KEY_SERVER_URL]?.takeIf { it.isNotBlank() },
                prefs[KEY_API_TOKEN_ENC],
                prefs[KEY_CLIENT_ME_JSON],
            )
        }
        .distinctUntilChanged()
        .map { (url, encryptedToken, meJson) ->
            if (url == null || encryptedToken == null) {
                _credentialError.value = null
                return@map null
            }
            val token = try {
                crypto.decryptOrThrow(encryptedToken).takeIf { it.isNotBlank() }
            } catch (e: CryptoManager.CryptoException) {
                // Keep the server URL so the connect form can be prefilled, but never keep a
                // stale token around; surface the keystore failure to the UI.
                cachedUrl = url
                cachedToken = null
                cachedRateLimitRpm = 120
                _credentialError.value = e.message ?: CREDENTIAL_ERROR_FALLBACK
                return@map null
            }
            if (token == null) {
                cachedUrl = url
                cachedToken = null
                cachedRateLimitRpm = 120
                _credentialError.value = CREDENTIAL_ERROR_FALLBACK
                return@map null
            }
            _credentialError.value = null
            val me = meJson?.let { raw ->
                runCatching { json.decodeFromString<ClientMeResponse>(raw) }.getOrNull()
            }
            cachedUrl = url
            cachedToken = token
            cachedRateLimitRpm = me?.rateLimit?.requestsPerMinute?.coerceAtLeast(10) ?: 120
            ServerCredentials(url, token, me)
        }
        // Keystore decrypt + JSON parsing run on the IO dispatcher so collecting credentials
        // from Compose never blocks the main thread with Android Keystore binder calls.
        .flowOn(Dispatchers.IO)

    val uiPrefsFlow: Flow<AppUiPrefs> = dataStore.data.map { it.toUiPrefs() }.distinctUntilChanged()

    val mangaPrefsFlow: Flow<MangaReaderPrefs> = dataStore.data.map { it.toMangaPrefs() }.distinctUntilChanged()

    val novelPrefsFlow: Flow<NovelReaderPrefs> = dataStore.data.map { it.toNovelPrefs() }.distinctUntilChanged()

    suspend fun primeCache() {
        credentialsFlow.first()
    }

    fun setTransientAuth(serverUrl: String, apiKey: String) {
        cachedUrl = normalizeServerUrl(serverUrl)
        cachedToken = apiKey.trim()
    }

    /** Captures the current in-memory auth so a failed connect attempt can restore it. */
    fun snapshotAuth(): AuthSnapshot = AuthSnapshot(serverUrl = cachedUrl, apiKey = cachedToken)

    /** Restores a snapshot taken before [setTransientAuth]; used when connect fails. */
    fun restoreAuth(snapshot: AuthSnapshot) {
        cachedUrl = snapshot.serverUrl
        cachedToken = snapshot.apiKey
    }

    suspend fun saveCredentials(serverUrl: String, apiKey: String, clientMe: ClientMeResponse) {
        val normalized = normalizeServerUrl(serverUrl)
        val trimmedKey = apiKey.trim()
        // May throw CryptoManager.CryptoException; the caller restores transient auth and
        // surfaces the keystore error to the UI.
        val encrypted = crypto.encrypt(trimmedKey)
        val meJson = json.encodeToString(ClientMeResponse.serializer(), clientMe)
        cachedUrl = normalized
        cachedToken = trimmedKey
        cachedRateLimitRpm = clientMe.rateLimit?.requestsPerMinute?.coerceAtLeast(10) ?: 120
        _credentialError.value = null
        dataStore.edit { prefs ->
            prefs[KEY_SERVER_URL] = normalized
            prefs[KEY_API_TOKEN_ENC] = encrypted
            prefs[KEY_CLIENT_ME_JSON] = meJson
        }
    }

    suspend fun updateClientMe(clientMe: ClientMeResponse) {
        val meJson = json.encodeToString(ClientMeResponse.serializer(), clientMe)
        cachedRateLimitRpm = clientMe.rateLimit?.requestsPerMinute?.coerceAtLeast(10) ?: 120
        dataStore.edit { prefs ->
            prefs[KEY_CLIENT_ME_JSON] = meJson
        }
    }

    suspend fun clearCredentials() {
        cachedUrl = null
        cachedToken = null
        cachedRateLimitRpm = 120
        _credentialError.value = null
        dataStore.edit { prefs ->
            prefs.remove(KEY_SERVER_URL)
            prefs.remove(KEY_API_TOKEN_ENC)
            prefs.remove(KEY_CLIENT_ME_JSON)
        }
    }

    /**
     * Applies a complete remote/local synced preference snapshot in one atomic DataStore edit
     * (used by `PrefsSyncManager` when merging `/api/v1/prefs`).
     */
    suspend fun applySyncedPrefs(
        ui: AppUiPrefs,
        manga: MangaReaderPrefs,
        novel: NovelReaderPrefs,
    ) {
        dataStore.edit { p ->
            writeUiPrefs(p, ui)
            writeMangaPrefs(p, manga)
            writeNovelPrefs(p, novel)
        }
    }

    // ── Preference mutations: read-transform-write inside a single `dataStore.edit {}` ──────
    // No outer `.first()` snapshot, so concurrent updates can never lose each other's changes.

    suspend fun updateUiPrefs(transform: (AppUiPrefs) -> AppUiPrefs) {
        dataStore.edit { p ->
            writeUiPrefs(p, transform(p.toUiPrefs()))
        }
    }

    suspend fun updateMangaPrefs(transform: (MangaReaderPrefs) -> MangaReaderPrefs) {
        dataStore.edit { p ->
            writeMangaPrefs(p, transform(p.toMangaPrefs()))
        }
    }

    suspend fun updateNovelPrefs(transform: (NovelReaderPrefs) -> NovelReaderPrefs) {
        dataStore.edit { p ->
            writeNovelPrefs(p, transform(p.toNovelPrefs()))
        }
    }

    // ── Preferences <-> model mapping (shared by flows, edits and sync) ─────────────────────

    private fun Preferences.toUiPrefs(): AppUiPrefs = AppUiPrefs(
        themeMode = this[KEY_THEME_MODE]?.let { runCatching { AppThemeMode.valueOf(it) }.getOrNull() }
            ?: AppThemeMode.SYSTEM,
        amoledDark = this[KEY_AMOLED_DARK] ?: false,
        dynamicColor = this[KEY_DYNAMIC_COLOR] ?: false,
        coverDerivedColor = this[KEY_COVER_DERIVED_COLOR] ?: true,
        customSeedColorArgb = this[KEY_CUSTOM_SEED_COLOR],
        downloadStorageMode = this[KEY_DOWNLOAD_STORAGE_MODE] ?: "EXTERNAL",
        downloadTreeUri = this[KEY_DOWNLOAD_TREE_URI],
        downloadStorageLabel = this[KEY_DOWNLOAD_STORAGE_LABEL] ?: "App external storage",
    )

    private fun Preferences.toMangaPrefs(): MangaReaderPrefs = MangaReaderPrefs(
        defaultMode = this[KEY_MANGA_MODE] ?: "AUTO",
        cropBorders = this[KEY_MANGA_CROP] ?: true,
        doublePageSpreadsOnWide = this[KEY_MANGA_SPREADS] ?: true,
        coverAloneInSpread = this[KEY_MANGA_COVER_ALONE] ?: true,
        scaleType = this[KEY_MANGA_SCALE] ?: "FIT_SCREEN",
        zoomStart = this[KEY_MANGA_ZOOM_START] ?: "AUTOMATIC",
        tapZonePreset = this[KEY_MANGA_TAP_ZONE] ?: "L_SHAPED",
        invertTapping = this[KEY_MANGA_TAP_INVERT] ?: "NONE",
        volumeKeysEnabled = this[KEY_MANGA_VOL_KEYS] ?: true,
        volumeKeysInverted = this[KEY_MANGA_VOL_INV] ?: false,
        customBrightness = this[KEY_MANGA_BRIGHTNESS] ?: 0,
        warmTintEnabled = this[KEY_MANGA_WARM_TINT] ?: false,
        warmTintAlpha = this[KEY_MANGA_WARM_ALPHA] ?: 0.2f,
        grayscale = this[KEY_MANGA_GRAYSCALE] ?: false,
        invertColors = this[KEY_MANGA_INVERT] ?: false,
        keepScreenOn = this[KEY_MANGA_KEEP_SCREEN] ?: true,
        webtoonSidePaddingPercent = this[KEY_MANGA_WEBTOON_PAD] ?: 0,
        showPageIndicator = this[KEY_MANGA_PAGE_IND] ?: true,
    )

    private fun Preferences.toNovelPrefs(): NovelReaderPrefs = NovelReaderPrefs(
        layoutMode = this[KEY_NOVEL_LAYOUT] ?: "PAGINATED",
        fontFamily = this[KEY_NOVEL_FONT] ?: "SERIF",
        fontSizeSp = this[KEY_NOVEL_FONT_SIZE] ?: 18f,
        lineHeightMultiplier = this[KEY_NOVEL_LINE_HEIGHT] ?: 1.55f,
        paragraphSpacingDp = this[KEY_NOVEL_PARA_SPACE] ?: 12f,
        horizontalMarginDp = this[KEY_NOVEL_MARGIN] ?: 20f,
        justifyText = this[KEY_NOVEL_JUSTIFY] ?: false,
        theme = this[KEY_NOVEL_THEME] ?: "MATERIAL_YOU",
        customBrightness = this[KEY_NOVEL_BRIGHTNESS] ?: 0,
        volumeKeysEnabled = this[KEY_NOVEL_VOL_KEYS] ?: true,
        keepScreenOn = this[KEY_NOVEL_KEEP_SCREEN] ?: true,
    )

    private fun writeUiPrefs(p: MutablePreferences, updated: AppUiPrefs) {
        p[KEY_THEME_MODE] = updated.themeMode.name
        p[KEY_AMOLED_DARK] = updated.amoledDark
        p[KEY_DYNAMIC_COLOR] = updated.dynamicColor
        p[KEY_COVER_DERIVED_COLOR] = updated.coverDerivedColor
        if (updated.customSeedColorArgb != null) {
            p[KEY_CUSTOM_SEED_COLOR] = updated.customSeedColorArgb
        } else {
            p.remove(KEY_CUSTOM_SEED_COLOR)
        }
        p[KEY_DOWNLOAD_STORAGE_MODE] = updated.downloadStorageMode
        if (updated.downloadTreeUri != null) {
            p[KEY_DOWNLOAD_TREE_URI] = updated.downloadTreeUri
        } else {
            p.remove(KEY_DOWNLOAD_TREE_URI)
        }
        p[KEY_DOWNLOAD_STORAGE_LABEL] = updated.downloadStorageLabel
    }

    private fun writeMangaPrefs(p: MutablePreferences, u: MangaReaderPrefs) {
        p[KEY_MANGA_MODE] = u.defaultMode
        p[KEY_MANGA_CROP] = u.cropBorders
        p[KEY_MANGA_SPREADS] = u.doublePageSpreadsOnWide
        p[KEY_MANGA_COVER_ALONE] = u.coverAloneInSpread
        p[KEY_MANGA_SCALE] = u.scaleType
        p[KEY_MANGA_ZOOM_START] = u.zoomStart
        p[KEY_MANGA_TAP_ZONE] = u.tapZonePreset
        p[KEY_MANGA_TAP_INVERT] = u.invertTapping
        p[KEY_MANGA_VOL_KEYS] = u.volumeKeysEnabled
        p[KEY_MANGA_VOL_INV] = u.volumeKeysInverted
        p[KEY_MANGA_BRIGHTNESS] = u.customBrightness
        p[KEY_MANGA_WARM_TINT] = u.warmTintEnabled
        p[KEY_MANGA_WARM_ALPHA] = u.warmTintAlpha
        p[KEY_MANGA_GRAYSCALE] = u.grayscale
        p[KEY_MANGA_INVERT] = u.invertColors
        p[KEY_MANGA_KEEP_SCREEN] = u.keepScreenOn
        p[KEY_MANGA_WEBTOON_PAD] = u.webtoonSidePaddingPercent
        p[KEY_MANGA_PAGE_IND] = u.showPageIndicator
    }

    private fun writeNovelPrefs(p: MutablePreferences, u: NovelReaderPrefs) {
        p[KEY_NOVEL_LAYOUT] = u.layoutMode
        p[KEY_NOVEL_FONT] = u.fontFamily
        p[KEY_NOVEL_FONT_SIZE] = u.fontSizeSp
        p[KEY_NOVEL_LINE_HEIGHT] = u.lineHeightMultiplier
        p[KEY_NOVEL_PARA_SPACE] = u.paragraphSpacingDp
        p[KEY_NOVEL_MARGIN] = u.horizontalMarginDp
        p[KEY_NOVEL_JUSTIFY] = u.justifyText
        p[KEY_NOVEL_THEME] = u.theme
        p[KEY_NOVEL_BRIGHTNESS] = u.customBrightness
        p[KEY_NOVEL_VOL_KEYS] = u.volumeKeysEnabled
        p[KEY_NOVEL_KEEP_SCREEN] = u.keepScreenOn
    }

    companion object {
        const val CREDENTIAL_ERROR_FALLBACK =
            "Saved API key could not be decrypted on this device. Reconnect with your API key."

        fun normalizeServerUrl(raw: String): String {
            val trimmed = raw.trim().trimEnd('/')
            return if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
                trimmed
            } else {
                "https://$trimmed"
            }
        }

        private val KEY_SERVER_URL = stringPreferencesKey("server_url")
        private val KEY_API_TOKEN_ENC = stringPreferencesKey("api_token_enc")
        private val KEY_CLIENT_ME_JSON = stringPreferencesKey("client_me_json")

        private val KEY_THEME_MODE = stringPreferencesKey("theme_mode")
        private val KEY_AMOLED_DARK = booleanPreferencesKey("amoled_dark")
        private val KEY_DYNAMIC_COLOR = booleanPreferencesKey("dynamic_color")
        private val KEY_COVER_DERIVED_COLOR = booleanPreferencesKey("cover_derived_color")
        private val KEY_CUSTOM_SEED_COLOR = longPreferencesKey("custom_seed_color")
        private val KEY_DOWNLOAD_STORAGE_MODE = stringPreferencesKey("download_storage_mode")
        private val KEY_DOWNLOAD_TREE_URI = stringPreferencesKey("download_tree_uri")
        private val KEY_DOWNLOAD_STORAGE_LABEL = stringPreferencesKey("download_storage_label")

        private val KEY_MANGA_MODE = stringPreferencesKey("manga_mode")
        private val KEY_MANGA_CROP = booleanPreferencesKey("manga_crop")
        private val KEY_MANGA_SPREADS = booleanPreferencesKey("manga_spreads")
        private val KEY_MANGA_COVER_ALONE = booleanPreferencesKey("manga_cover_alone")
        private val KEY_MANGA_SCALE = stringPreferencesKey("manga_scale")
        private val KEY_MANGA_ZOOM_START = stringPreferencesKey("manga_zoom_start")
        private val KEY_MANGA_TAP_ZONE = stringPreferencesKey("manga_tap_zone")
        private val KEY_MANGA_TAP_INVERT = stringPreferencesKey("manga_tap_invert")
        private val KEY_MANGA_VOL_KEYS = booleanPreferencesKey("manga_vol_keys")
        private val KEY_MANGA_VOL_INV = booleanPreferencesKey("manga_vol_inv")
        private val KEY_MANGA_BRIGHTNESS = intPreferencesKey("manga_brightness")
        private val KEY_MANGA_WARM_TINT = booleanPreferencesKey("manga_warm_tint")
        private val KEY_MANGA_WARM_ALPHA = floatPreferencesKey("manga_warm_alpha")
        private val KEY_MANGA_GRAYSCALE = booleanPreferencesKey("manga_grayscale")
        private val KEY_MANGA_INVERT = booleanPreferencesKey("manga_invert")
        private val KEY_MANGA_KEEP_SCREEN = booleanPreferencesKey("manga_keep_screen")
        private val KEY_MANGA_WEBTOON_PAD = intPreferencesKey("manga_webtoon_pad")
        private val KEY_MANGA_PAGE_IND = booleanPreferencesKey("manga_page_ind")

        private val KEY_NOVEL_LAYOUT = stringPreferencesKey("novel_layout")
        private val KEY_NOVEL_FONT = stringPreferencesKey("novel_font")
        private val KEY_NOVEL_FONT_SIZE = floatPreferencesKey("novel_font_size")
        private val KEY_NOVEL_LINE_HEIGHT = floatPreferencesKey("novel_line_height")
        private val KEY_NOVEL_PARA_SPACE = floatPreferencesKey("novel_para_space")
        private val KEY_NOVEL_MARGIN = floatPreferencesKey("novel_margin")
        private val KEY_NOVEL_JUSTIFY = booleanPreferencesKey("novel_justify")
        private val KEY_NOVEL_THEME = stringPreferencesKey("novel_theme")
        private val KEY_NOVEL_BRIGHTNESS = intPreferencesKey("novel_brightness")
        private val KEY_NOVEL_VOL_KEYS = booleanPreferencesKey("novel_vol_keys")
        private val KEY_NOVEL_KEEP_SCREEN = booleanPreferencesKey("novel_keep_screen")
    }
}
