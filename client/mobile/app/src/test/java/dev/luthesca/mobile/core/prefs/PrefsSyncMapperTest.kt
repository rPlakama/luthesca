package dev.luthesca.mobile.core.prefs

import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.ui.theme.AppThemeMode
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PrefsSyncMapperTest {

    @Test
    fun mapsThemeModesToWebValuesAndBack() {
        assertEquals("auto", PrefsSyncMapper.themeModeToServer(AppThemeMode.SYSTEM))
        assertEquals("light", PrefsSyncMapper.themeModeToServer(AppThemeMode.LIGHT))
        assertEquals("dark", PrefsSyncMapper.themeModeToServer(AppThemeMode.DARK))
        assertEquals(AppThemeMode.SYSTEM, PrefsSyncMapper.themeModeFromServer("auto"))
        assertEquals(AppThemeMode.SYSTEM, PrefsSyncMapper.themeModeFromServer("system"))
        assertEquals(AppThemeMode.LIGHT, PrefsSyncMapper.themeModeFromServer("light"))
        assertEquals(AppThemeMode.DARK, PrefsSyncMapper.themeModeFromServer("dark"))
        assertNull(PrefsSyncMapper.themeModeFromServer("neon"))
    }

    @Test
    fun mapsNovelPresetsAndFontFamilies() {
        assertEquals("warm-paper", PrefsSyncMapper.novelThemeToPreset("MATERIAL_YOU"))
        assertEquals("sepia", PrefsSyncMapper.novelThemeToPreset("SEPIA"))
        assertEquals("deep-slate", PrefsSyncMapper.novelThemeToPreset("DARK"))
        assertEquals("oled-black", PrefsSyncMapper.novelThemeToPreset("OLED"))
        assertEquals("MATERIAL_YOU", PrefsSyncMapper.novelThemeFromPreset("warm-paper"))
        assertEquals("SEPIA", PrefsSyncMapper.novelThemeFromPreset("sepia"))
        assertEquals("MATERIAL_YOU", PrefsSyncMapper.novelThemeFromPreset("soft-sage"))
        assertEquals("DARK", PrefsSyncMapper.novelThemeFromPreset("deep-slate"))
        assertEquals("OLED", PrefsSyncMapper.novelThemeFromPreset("oled-black"))
        assertNull(PrefsSyncMapper.novelThemeFromPreset("unknown"))

        assertEquals("serif", PrefsSyncMapper.fontFamilyToServer("SERIF"))
        assertEquals("sans", PrefsSyncMapper.fontFamilyToServer("SANS"))
        assertEquals("sans", PrefsSyncMapper.fontFamilyToServer("SYSTEM"))
        assertEquals("mono", PrefsSyncMapper.fontFamilyToServer("MONO"))
        assertEquals("SERIF", PrefsSyncMapper.fontFamilyFromServer("serif"))
        assertEquals("SANS", PrefsSyncMapper.fontFamilyFromServer("sans"))
        assertEquals("MONO", PrefsSyncMapper.fontFamilyFromServer("mono"))
        assertEquals("SYSTEM", PrefsSyncMapper.fontFamilyFromServer("dyslexic"))
        assertNull(PrefsSyncMapper.fontFamilyFromServer("comic"))
    }

    @Test
    fun seedColorConvertsBetweenArgbAndHex() {
        assertEquals("#112233", PrefsSyncMapper.argbToHex(0xFF112233L))
        assertEquals(0xFF112233L, PrefsSyncMapper.hexToArgb("#112233"))
        assertEquals(0xFFAABBCCL, PrefsSyncMapper.hexToArgb("#AABBCC"))
        assertNull(PrefsSyncMapper.hexToArgb("112233"))
        assertNull(PrefsSyncMapper.hexToArgb("#11223"))
        assertNull(PrefsSyncMapper.hexToArgb("#GGGGGG"))
    }

    @Test
    fun localFlatCoversSharedAndMobileKeysAndOmitsDeviceLocalStorage() {
        val flat = PrefsSyncMapper.localFlat(
            ui = AppUiPrefs(
                themeMode = AppThemeMode.DARK,
                amoledDark = true,
                customSeedColorArgb = 0xFF445566L,
                downloadStorageMode = "CUSTOM",
                downloadTreeUri = "content://tree/abc",
            ),
            manga = MangaReaderPrefs(scaleType = "FIT_WIDTH", customBrightness = 40),
            novel = NovelReaderPrefs(layoutMode = "SCROLL", fontSizeSp = 22f, lineHeightMultiplier = 1.8f),
        )
        assertEquals("dark", flat.getValue("theme").jsonPrimitive.content)
        assertEquals("warm-paper", flat.getValue("reading_preset").jsonPrimitive.content)
        assertEquals("#445566", flat.getValue("m3.seed").jsonPrimitive.content)
        assertEquals("continuous", flat.getValue("reader.mode").jsonPrimitive.content)
        assertEquals(22f, flat.getValue("reader.font_size").jsonPrimitive.floatOrNull)
        assertEquals(1.8f, flat.getValue("reader.line_height").jsonPrimitive.floatOrNull)
        assertEquals("FIT_WIDTH", flat.getValue("mobile.manga.scale_type").jsonPrimitive.content)
        assertTrue(flat.getValue("mobile.ui.amoled_dark").jsonPrimitive.booleanOrNull == true)
        // Device-local storage prefs must never leave the device.
        assertFalse(flat.keys.any { it.contains("download") || it.contains("storage") })
        assertEquals(PrefsSyncMapper.KNOWN_KEYS, flat.keys)
    }

    @Test
    fun applyRemoteMapsSharedAndMobileValuesAndIgnoresWebOnlyKeys() {
        val remote = buildJsonObject {
            put("theme", "light")
            putJsonObject("m3") {
                put("seed", "#aabbcc")
                put("contrast", 0.4)
                put("saturation", 0.2)
                put("variant", "vibrant")
            }
            put("reading_preset", "sepia")
            putJsonObject("reader") {
                put("mode", "continuous")
                put("font_family", "mono")
                put("font_size", 22)
                put("line_height", 1.8)
                put("measure", 60)
                put("spread", 2)
            }
            putJsonObject("mobile") {
                putJsonObject("ui") {
                    put("amoled_dark", true)
                    put("dynamic_color", true)
                    put("cover_derived_color", false)
                }
                putJsonObject("novel") {
                    put("justify_text", true)
                    put("paragraph_spacing_dp", 18)
                    put("custom_brightness", 30)
                }
                putJsonObject("manga") {
                    put("scale_type", "FIT_WIDTH")
                    put("crop_borders", false)
                    put("webtoon_side_padding_percent", 12)
                }
            }
        }
        val (ui, manga, novel) = PrefsSyncMapper.applyRemote(
            AppUiPrefs(),
            MangaReaderPrefs(),
            NovelReaderPrefs(),
            remote,
        )
        assertEquals(AppThemeMode.LIGHT, ui.themeMode)
        assertEquals(0xFFAABBCCL, ui.customSeedColorArgb)
        assertTrue(ui.amoledDark)
        assertTrue(ui.dynamicColor)
        assertFalse(ui.coverDerivedColor)

        assertEquals("SEPIA", novel.theme)
        assertEquals("SCROLL", novel.layoutMode)
        assertEquals("MONO", novel.fontFamily)
        assertEquals(22f, novel.fontSizeSp)
        assertEquals(1.8f, novel.lineHeightMultiplier)
        assertTrue(novel.justifyText)
        assertEquals(18f, novel.paragraphSpacingDp)
        assertEquals(30, novel.customBrightness)

        assertEquals("FIT_WIDTH", manga.scaleType)
        assertFalse(manga.cropBorders)
        assertEquals(12, manga.webtoonSidePaddingPercent)

        // Web-only keys are not part of the mobile contract and are preserved on the server.
        val remoteFlat = PrefsSyncMapper.remoteFlat(remote)
        assertFalse(remoteFlat.containsKey("m3.contrast"))
        assertFalse(remoteFlat.containsKey("reader.measure"))
        assertFalse(remoteFlat.containsKey("reader.spread"))
    }

    @Test
    fun applyRemoteLeavesAbsentLocalValuesUntouched() {
        val currentUi = AppUiPrefs(themeMode = AppThemeMode.DARK, customSeedColorArgb = 0xFF010203L)
        val currentNovel = NovelReaderPrefs(fontSizeSp = 24f, layoutMode = "SCROLL")
        val (ui, _, novel) = PrefsSyncMapper.applyRemote(
            currentUi,
            MangaReaderPrefs(),
            currentNovel,
            JsonObject(emptyMap()),
        )
        assertEquals(currentUi, ui)
        assertEquals(currentNovel, novel)
    }

    @Test
    fun applyRemoteCanClearSeedWithJsonNull() {
        val remote = buildJsonObject {
            putJsonObject("m3") { put("seed", JsonNull) }
        }
        val (ui, _, _) = PrefsSyncMapper.applyRemote(
            AppUiPrefs(customSeedColorArgb = 0xFF010203L),
            MangaReaderPrefs(),
            NovelReaderPrefs(),
            remote,
        )
        assertNull(ui.customSeedColorArgb)
    }

    @Test
    fun buildPatchProducesNestedWebCompatibleJson() {
        val patch = PrefsSyncMapper.buildPatch(
            linkedMapOf(
                "theme" to JsonPrimitive("dark"),
                "m3.seed" to JsonPrimitive("#112233"),
                "reader.font_size" to JsonPrimitive(20f),
                "reader.mode" to JsonPrimitive("continuous"),
                "mobile.ui.amoled_dark" to JsonPrimitive(true),
                "mobile.manga.scale_type" to JsonPrimitive("FIT_WIDTH"),
            ),
        )
        assertEquals("dark", patch.getValue("theme").jsonPrimitive.content)
        val m3 = patch.getValue("m3").jsonObject
        assertEquals("#112233", m3.getValue("seed").jsonPrimitive.content)
        val reader = patch.getValue("reader").jsonObject
        assertEquals(20f, reader.getValue("font_size").jsonPrimitive.floatOrNull)
        assertEquals("continuous", reader.getValue("mode").jsonPrimitive.content)
        val mobile = patch.getValue("mobile").jsonObject
        assertTrue(mobile.getValue("ui").jsonObject.getValue("amoled_dark").jsonPrimitive.booleanOrNull == true)
        assertEquals("FIT_WIDTH", mobile.getValue("manga").jsonObject.getValue("scale_type").jsonPrimitive.content)
        // Exactly the provided keys are present; no Web-only fields are ever authored.
        assertEquals(
            setOf("theme", "m3", "reader", "mobile"),
            patch.keys,
        )
        assertEquals(setOf("seed"), m3.keys)
        assertEquals(setOf("font_size", "mode"), reader.keys)
    }

    @Test
    fun buildPatchWithEmptyMapIsEmptyObject() {
        assertEquals(JsonObject(emptyMap()), PrefsSyncMapper.buildPatch(emptyMap()))
    }

    @Test
    fun computePatchPushesAllKeysForANewAccount() {
        val current = PrefsSyncMapper.localFlat(AppUiPrefs(), MangaReaderPrefs(), NovelReaderPrefs())
        val patch = PrefsSyncMapper.computePatch(current, lastLocal = current, server = emptyMap())
        assertEquals(current.keys, patch.keys)
    }

    @Test
    fun computePatchPushesOnlyLocallyChangedKeys() {
        val baseUi = AppUiPrefs(themeMode = AppThemeMode.SYSTEM)
        val baseManga = MangaReaderPrefs()
        val baseNovel = NovelReaderPrefs()
        val base = PrefsSyncMapper.localFlat(baseUi, baseManga, baseNovel)
        val changed = PrefsSyncMapper.localFlat(baseUi.copy(themeMode = AppThemeMode.DARK), baseManga, baseNovel)
        val patch = PrefsSyncMapper.computePatch(changed, lastLocal = base, server = base)
        assertEquals(setOf("theme"), patch.keys)
        assertEquals("dark", patch.getValue("theme").jsonPrimitive.content)
    }

    @Test
    fun computePatchDoesNotClobberNormalizedRemotePreset() {
        // Web has "soft-sage" (no Android equivalent). Mobile normalizes it to MATERIAL_YOU
        // (maps back to "warm-paper") but must not push "warm-paper" back unless the user
        // actually changes the preset.
        val remote = buildJsonObject { put("reading_preset", "soft-sage") }
        val (ui, manga, novel) = PrefsSyncMapper.applyRemote(
            AppUiPrefs(),
            MangaReaderPrefs(),
            NovelReaderPrefs(),
            remote,
        )
        assertEquals("MATERIAL_YOU", novel.theme)
        val current = PrefsSyncMapper.localFlat(ui, manga, novel)
        val lastLocal = current
        val server = PrefsSyncMapper.remoteFlat(remote)
        val patch = PrefsSyncMapper.computePatch(current, lastLocal, server)
        assertFalse("normalized remote preset must not be pushed back", patch.containsKey("reading_preset"))

        // Once the user changes the preset locally it is pushed.
        val changed = PrefsSyncMapper.localFlat(ui, manga, novel.copy(theme = "SEPIA"))
        val changedPatch = PrefsSyncMapper.computePatch(changed, lastLocal, server)
        assertTrue(changedPatch.containsKey("reading_preset"))
        assertEquals("sepia", changedPatch.getValue("reading_preset").jsonPrimitive.content)
    }

    @Test
    fun valuesEqualIsNumericAware() {
        assertTrue(PrefsSyncMapper.valuesEqual(JsonPrimitive(18), JsonPrimitive(18.0f)))
        assertTrue(PrefsSyncMapper.valuesEqual(JsonPrimitive(1.5f), JsonPrimitive(1.5)))
        assertTrue(PrefsSyncMapper.valuesEqual(JsonNull, JsonNull))
        assertFalse(PrefsSyncMapper.valuesEqual(JsonPrimitive("18"), JsonPrimitive(18)))
        assertFalse(PrefsSyncMapper.valuesEqual(JsonPrimitive("sepia"), JsonPrimitive("Sepia")))
        assertFalse(PrefsSyncMapper.valuesEqual(JsonPrimitive(18), JsonPrimitive(19)))
    }
}
