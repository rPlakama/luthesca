package dev.luthesca.mobile.core.prefs

import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.intOrNull
import java.util.Locale
import kotlin.math.abs

/**
 * Pure mapping between on-device prefs and the server's `/api/v1/prefs` JSON document.
 *
 * Shared Web-compatible keys (so Web ↔ Mobile stay in sync):
 * - `theme`: `"auto" | "light" | "dark"` ↔ [AppThemeMode]
 * - `reading_preset`: `"warm-paper" | "sepia" | "soft-sage" | "deep-slate" | "oled-black"` ↔
 *   [NovelReaderPrefs.theme]
 * - `m3.seed`: `"#rrggbb"` ↔ [AppUiPrefs.customSeedColorArgb]
 * - `reader.mode` (`"continuous" | "paginated"`), `reader.font_family`
 *   (`"serif" | "sans" | "mono" | "dyslexic"`), `reader.font_size`, `reader.line_height`
 *
 * Android-only settings live under a `mobile.*` namespace so Web ignores them and mobile
 * never clobbers Web-only keys (`m3.contrast`, `reader.measure`, `reader.spread`, …).
 * Device-local download storage prefs (`downloadStorageMode`/`downloadTreeUri`) are
 * intentionally NOT synced: a SAF tree URI from one device is meaningless on another.
 */
object PrefsSyncMapper {

    private const val KEY_THEME = "theme"
    private const val KEY_READING_PRESET = "reading_preset"
    private const val KEY_M3_SEED = "m3.seed"
    private const val KEY_READER_MODE = "reader.mode"
    private const val KEY_READER_FONT_FAMILY = "reader.font_family"
    private const val KEY_READER_FONT_SIZE = "reader.font_size"
    private const val KEY_READER_LINE_HEIGHT = "reader.line_height"

    private val DEFAULT_UI = AppUiPrefs()
    private val DEFAULT_MANGA = MangaReaderPrefs()
    private val DEFAULT_NOVEL = NovelReaderPrefs()

    /** All keys this platform understands; unknown remote keys are ignored and preserved. */
    val KNOWN_KEYS: Set<String> by lazy {
        localFlat(DEFAULT_UI, DEFAULT_MANGA, DEFAULT_NOVEL).keys
    }

    // ── Local -> flat key/value map ──────────────────────────────────────────────────────────

    /**
     * Full local snapshot as dotted key paths (`"reader.font_size"`, `"mobile.manga.scale_type"`,
     * …). Every known key is always present so diffs are deterministic; a null seed is `JsonNull`.
     */
    fun localFlat(
        ui: AppUiPrefs,
        manga: MangaReaderPrefs,
        novel: NovelReaderPrefs,
    ): Map<String, JsonElement> {
        val out = LinkedHashMap<String, JsonElement>()
        // Shared / Web-compatible keys.
        out[KEY_THEME] = JsonPrimitive(themeModeToServer(ui.themeMode))
        out[KEY_READING_PRESET] = JsonPrimitive(novelThemeToPreset(novel.theme))
        out[KEY_M3_SEED] = ui.customSeedColorArgb?.let { JsonPrimitive(argbToHex(it)) } ?: JsonNull
        out[KEY_READER_MODE] = JsonPrimitive(if (novel.layoutMode == "SCROLL") "continuous" else "paginated")
        out[KEY_READER_FONT_FAMILY] = JsonPrimitive(fontFamilyToServer(novel.fontFamily))
        out[KEY_READER_FONT_SIZE] = JsonPrimitive(novel.fontSizeSp)
        out[KEY_READER_LINE_HEIGHT] = JsonPrimitive(novel.lineHeightMultiplier)

        // Android-only UI prefs.
        out["mobile.ui.amoled_dark"] = JsonPrimitive(ui.amoledDark)
        out["mobile.ui.dynamic_color"] = JsonPrimitive(ui.dynamicColor)
        out["mobile.ui.cover_derived_color"] = JsonPrimitive(ui.coverDerivedColor)

        // Android-only novel prefs (shared typography lives under `reader.*`).
        out["mobile.novel.paragraph_spacing_dp"] = JsonPrimitive(novel.paragraphSpacingDp)
        out["mobile.novel.horizontal_margin_dp"] = JsonPrimitive(novel.horizontalMarginDp)
        out["mobile.novel.justify_text"] = JsonPrimitive(novel.justifyText)
        out["mobile.novel.custom_brightness"] = JsonPrimitive(novel.customBrightness)
        out["mobile.novel.volume_keys_enabled"] = JsonPrimitive(novel.volumeKeysEnabled)
        out["mobile.novel.keep_screen_on"] = JsonPrimitive(novel.keepScreenOn)

        // Android-only manga prefs.
        out["mobile.manga.default_mode"] = JsonPrimitive(manga.defaultMode)
        out["mobile.manga.crop_borders"] = JsonPrimitive(manga.cropBorders)
        out["mobile.manga.double_page_spreads_on_wide"] = JsonPrimitive(manga.doublePageSpreadsOnWide)
        out["mobile.manga.cover_alone_in_spread"] = JsonPrimitive(manga.coverAloneInSpread)
        out["mobile.manga.scale_type"] = JsonPrimitive(manga.scaleType)
        out["mobile.manga.zoom_start"] = JsonPrimitive(manga.zoomStart)
        out["mobile.manga.tap_zone_preset"] = JsonPrimitive(manga.tapZonePreset)
        out["mobile.manga.invert_tapping"] = JsonPrimitive(manga.invertTapping)
        out["mobile.manga.volume_keys_enabled"] = JsonPrimitive(manga.volumeKeysEnabled)
        out["mobile.manga.volume_keys_inverted"] = JsonPrimitive(manga.volumeKeysInverted)
        out["mobile.manga.custom_brightness"] = JsonPrimitive(manga.customBrightness)
        out["mobile.manga.warm_tint_enabled"] = JsonPrimitive(manga.warmTintEnabled)
        out["mobile.manga.warm_tint_alpha"] = JsonPrimitive(manga.warmTintAlpha)
        out["mobile.manga.grayscale"] = JsonPrimitive(manga.grayscale)
        out["mobile.manga.invert_colors"] = JsonPrimitive(manga.invertColors)
        out["mobile.manga.keep_screen_on"] = JsonPrimitive(manga.keepScreenOn)
        out["mobile.manga.webtoon_side_padding_percent"] = JsonPrimitive(manga.webtoonSidePaddingPercent)
        out["mobile.manga.show_page_indicator"] = JsonPrimitive(manga.showPageIndicator)
        return out
    }

    // ── Remote JSON -> flat key/value map ────────────────────────────────────────────────────

    /** Flattens a nested JSON object into dotted paths. Non-object leaves (incl. null) are kept. */
    fun flatten(root: JsonObject): Map<String, JsonElement> {
        val out = LinkedHashMap<String, JsonElement>()
        fun walk(prefix: String, node: JsonObject) {
            for ((key, value) in node) {
                val path = if (prefix.isEmpty()) key else "$prefix.$key"
                if (value is JsonObject) {
                    walk(path, value)
                } else {
                    out[path] = value
                }
            }
        }
        walk("", root)
        return out
    }

    /** Remote JSON restricted to keys this platform understands (with raw remote values). */
    fun remoteFlat(remote: JsonObject): Map<String, JsonElement> =
        flatten(remote).filterKeys { it in KNOWN_KEYS }

    // ── Remote -> local model application (only keys present in remote are applied) ─────────

    /**
     * Applies remote `/api/v1/prefs` values onto the current local models. Keys absent from
     * the remote document leave local values untouched, so a brand-new account never resets
     * local preferences, and unmapped Web values (e.g., `soft-sage`) normalize defensively.
     */
    fun applyRemote(
        ui: AppUiPrefs,
        manga: MangaReaderPrefs,
        novel: NovelReaderPrefs,
        remote: JsonObject,
    ): Triple<AppUiPrefs, MangaReaderPrefs, NovelReaderPrefs> {
        val flat = remoteFlat(remote)

        fun stringAt(key: String): String? =
            (flat[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

        fun boolAt(key: String): Boolean? =
            (flat[key] as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull

        fun intAt(key: String): Int? =
            (flat[key] as? JsonPrimitive)?.takeIf { !it.isString }?.intOrNull

        fun floatAt(key: String): Float? =
            (flat[key] as? JsonPrimitive)?.takeIf { !it.isString }?.floatOrNull

        var nextUi = ui
        stringAt(KEY_THEME)?.let { raw ->
            themeModeFromServer(raw)?.let { mode -> nextUi = nextUi.copy(themeMode = mode) }
        }
        if (flat.containsKey(KEY_M3_SEED)) {
            val seed = flat[KEY_M3_SEED]
            if (seed is JsonNull) {
                nextUi = nextUi.copy(customSeedColorArgb = null)
            } else {
                stringAt(KEY_M3_SEED)?.let { hex ->
                    hexToArgb(hex)?.let { argb -> nextUi = nextUi.copy(customSeedColorArgb = argb) }
                }
            }
        }
        boolAt("mobile.ui.amoled_dark")?.let { nextUi = nextUi.copy(amoledDark = it) }
        boolAt("mobile.ui.dynamic_color")?.let { nextUi = nextUi.copy(dynamicColor = it) }
        boolAt("mobile.ui.cover_derived_color")?.let { nextUi = nextUi.copy(coverDerivedColor = it) }

        var nextNovel = novel
        stringAt(KEY_READING_PRESET)?.let { preset ->
            novelThemeFromPreset(preset)?.let { theme -> nextNovel = nextNovel.copy(theme = theme) }
        }
        stringAt(KEY_READER_MODE)?.let { mode ->
            when (mode) {
                "continuous" -> nextNovel = nextNovel.copy(layoutMode = "SCROLL")
                "paginated" -> nextNovel = nextNovel.copy(layoutMode = "PAGINATED")
            }
        }
        stringAt(KEY_READER_FONT_FAMILY)?.let { family ->
            fontFamilyFromServer(family)?.let { nextNovel = nextNovel.copy(fontFamily = it) }
        }
        floatAt(KEY_READER_FONT_SIZE)?.let { size ->
            nextNovel = nextNovel.copy(fontSizeSp = size.coerceIn(14f, 28f))
        }
        floatAt(KEY_READER_LINE_HEIGHT)?.let { height ->
            nextNovel = nextNovel.copy(lineHeightMultiplier = height.coerceIn(1.35f, 2.0f))
        }
        floatAt("mobile.novel.paragraph_spacing_dp")?.let {
            nextNovel = nextNovel.copy(paragraphSpacingDp = it.coerceIn(0f, 32f))
        }
        floatAt("mobile.novel.horizontal_margin_dp")?.let {
            nextNovel = nextNovel.copy(horizontalMarginDp = it.coerceIn(0f, 48f))
        }
        boolAt("mobile.novel.justify_text")?.let { nextNovel = nextNovel.copy(justifyText = it) }
        intAt("mobile.novel.custom_brightness")?.let {
            nextNovel = nextNovel.copy(customBrightness = it.coerceIn(-75, 100))
        }
        boolAt("mobile.novel.volume_keys_enabled")?.let { nextNovel = nextNovel.copy(volumeKeysEnabled = it) }
        boolAt("mobile.novel.keep_screen_on")?.let { nextNovel = nextNovel.copy(keepScreenOn = it) }

        var nextManga = manga
        stringAt("mobile.manga.default_mode")?.let { nextManga = nextManga.copy(defaultMode = it) }
        boolAt("mobile.manga.crop_borders")?.let { nextManga = nextManga.copy(cropBorders = it) }
        boolAt("mobile.manga.double_page_spreads_on_wide")?.let {
            nextManga = nextManga.copy(doublePageSpreadsOnWide = it)
        }
        boolAt("mobile.manga.cover_alone_in_spread")?.let {
            nextManga = nextManga.copy(coverAloneInSpread = it)
        }
        stringAt("mobile.manga.scale_type")?.let { nextManga = nextManga.copy(scaleType = it) }
        stringAt("mobile.manga.zoom_start")?.let { nextManga = nextManga.copy(zoomStart = it) }
        stringAt("mobile.manga.tap_zone_preset")?.let { nextManga = nextManga.copy(tapZonePreset = it) }
        stringAt("mobile.manga.invert_tapping")?.let { nextManga = nextManga.copy(invertTapping = it) }
        boolAt("mobile.manga.volume_keys_enabled")?.let { nextManga = nextManga.copy(volumeKeysEnabled = it) }
        boolAt("mobile.manga.volume_keys_inverted")?.let { nextManga = nextManga.copy(volumeKeysInverted = it) }
        intAt("mobile.manga.custom_brightness")?.let {
            nextManga = nextManga.copy(customBrightness = it.coerceIn(-75, 100))
        }
        boolAt("mobile.manga.warm_tint_enabled")?.let { nextManga = nextManga.copy(warmTintEnabled = it) }
        floatAt("mobile.manga.warm_tint_alpha")?.let {
            nextManga = nextManga.copy(warmTintAlpha = it.coerceIn(0f, 1f))
        }
        boolAt("mobile.manga.grayscale")?.let { nextManga = nextManga.copy(grayscale = it) }
        boolAt("mobile.manga.invert_colors")?.let { nextManga = nextManga.copy(invertColors = it) }
        boolAt("mobile.manga.keep_screen_on")?.let { nextManga = nextManga.copy(keepScreenOn = it) }
        intAt("mobile.manga.webtoon_side_padding_percent")?.let {
            nextManga = nextManga.copy(webtoonSidePaddingPercent = it.coerceIn(0, 40))
        }
        boolAt("mobile.manga.show_page_indicator")?.let { nextManga = nextManga.copy(showPageIndicator = it) }

        return Triple(nextUi, nextManga, nextNovel)
    }

    // ── Diff + patch building ────────────────────────────────────────────────────────────────

    /**
     * Computes which keys need to be PATCHed to the server:
     * - keys whose local value changed since `lastLocal` and still differs from `server`, and
     * - keys the server has never seen (`server[key] == null`) so a fresh account receives the
     *   device's current preferences on first sync.
     *
     * Remote-provided keys that mobile merely normalized (e.g. `soft-sage` → `MATERIAL_YOU`)
     * are never pushed back unless the user actually changes them locally.
     */
    fun computePatch(
        current: Map<String, JsonElement>,
        lastLocal: Map<String, JsonElement>,
        server: Map<String, JsonElement>,
    ): Map<String, JsonElement> {
        val patch = LinkedHashMap<String, JsonElement>()
        for ((key, value) in current) {
            val localPrevious = lastLocal[key]
            val remoteValue = server[key]
            val changedLocally = localPrevious == null || !valuesEqual(value, localPrevious)
            val differsFromServer = remoteValue == null || !valuesEqual(value, remoteValue)
            if (changedLocally && differsFromServer) {
                patch[key] = value
            } else if (remoteValue == null && !changedLocally) {
                // First sync for a key the server does not have yet: seed it once.
                patch[key] = value
            }
        }
        return patch
    }

    /** Builds the nested JSON object accepted by `PATCH /api/v1/prefs` from dotted flat keys. */
    fun buildPatch(values: Map<String, JsonElement>): JsonObject {
        if (values.isEmpty()) return JsonObject(emptyMap())
        return buildNested(values)
    }

    private fun buildNested(values: Map<String, JsonElement>): JsonObject {
        val grouped = values.entries.groupBy { it.key.substringBefore('.') }
        val out = LinkedHashMap<String, JsonElement>()
        for ((head, entries) in grouped) {
            val leaf = entries.firstOrNull { it.key == head }
            if (leaf != null && entries.size == 1) {
                out[head] = leaf.value
            } else {
                val nested = LinkedHashMap<String, JsonElement>()
                for (entry in entries) {
                    if (entry.key == head) {
                        // A scalar under the same prefix as nested objects cannot be represented.
                        continue
                    }
                    nested[entry.key.removePrefix("$head.")] = entry.value
                }
                out[head] = buildNested(nested)
            }
        }
        return JsonObject(out)
    }

    /** Numeric-aware JSON equality so `18` and `18.0` compare equal across Web/Mobile writers. */
    fun valuesEqual(a: JsonElement, b: JsonElement): Boolean {
        val pa = a as? JsonPrimitive
        val pb = b as? JsonPrimitive
        if (pa != null && pb != null && pa !is JsonNull && pb !is JsonNull && !pa.isString && !pb.isString) {
            val da = pa.doubleOrNull
            val db = pb.doubleOrNull
            if (da != null && db != null) return abs(da - db) < 1e-6
        }
        return a == b
    }

    // ── Value conversions ────────────────────────────────────────────────────────────────────

    fun themeModeToServer(mode: AppThemeMode): String = when (mode) {
        AppThemeMode.SYSTEM -> "auto"
        AppThemeMode.LIGHT -> "light"
        AppThemeMode.DARK -> "dark"
    }

    fun themeModeFromServer(raw: String): AppThemeMode? = when (raw.trim().lowercase(Locale.ROOT)) {
        "auto", "system" -> AppThemeMode.SYSTEM
        "light" -> AppThemeMode.LIGHT
        "dark" -> AppThemeMode.DARK
        else -> null
    }

    fun novelThemeToPreset(theme: String): String = when (theme.uppercase(Locale.ROOT)) {
        "SEPIA" -> "sepia"
        "DARK" -> "deep-slate"
        "OLED" -> "oled-black"
        else -> "warm-paper" // MATERIAL_YOU and unknown fall back to the Web default preset
    }

    fun novelThemeFromPreset(preset: String): String? = when (preset.trim().lowercase(Locale.ROOT)) {
        "warm-paper" -> "MATERIAL_YOU"
        "sepia" -> "SEPIA"
        "soft-sage" -> "MATERIAL_YOU" // no Android equivalent; nearest Material You surface
        "deep-slate" -> "DARK"
        "oled-black" -> "OLED"
        else -> null
    }

    fun fontFamilyToServer(family: String): String = when (family.uppercase(Locale.ROOT)) {
        "SANS", "SYSTEM" -> "sans"
        "MONO" -> "mono"
        else -> "serif"
    }

    fun fontFamilyFromServer(raw: String): String? = when (raw.trim().lowercase(Locale.ROOT)) {
        "serif" -> "SERIF"
        "sans" -> "SANS"
        "mono" -> "MONO"
        "dyslexic" -> "SYSTEM"
        "system" -> "SYSTEM"
        else -> null
    }

    fun argbToHex(argb: Long): String {
        val rgb = (argb and 0xFFFFFFL).toInt()
        return String.format(Locale.ROOT, "#%06x", rgb)
    }

    fun hexToArgb(hex: String): Long? {
        val trimmed = hex.trim()
        if (!HEX_COLOR.matches(trimmed)) return null
        val rgb = trimmed.substring(1).toLong(16)
        return 0xFF000000L or rgb
    }

    private val HEX_COLOR = Regex("^#[0-9a-fA-F]{6}$")
}
