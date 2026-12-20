package dev.luthesca.mobile

import dev.luthesca.mobile.core.network.dto.Ao3CachedWorksResponse
import dev.luthesca.mobile.core.network.dto.ChapterResponseDto
import dev.luthesca.mobile.core.network.dto.ClientMeResponse
import dev.luthesca.mobile.core.network.dto.LuthescaErrorEnvelope
import dev.luthesca.mobile.core.network.dto.PageManifestDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LuthescaDtoTest {

    private val json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        coerceInputValues = true
    }

    @Test
    fun parsesClientMeEnvelope() {
        val raw = """
            {
              "account": { "id": "acc-1", "username": "reader", "display_name": "Reader", "role": "user" },
              "auth": {
                "type": "api_key",
                "key": { "id": "k1", "name": "Android", "prefix": "ltc_1a2b3c4d", "scopes": ["catalog:read", "media:read"] },
                "scopes": ["catalog:read", "media:read"]
              },
              "libraries": [{ "id": "manga", "name": "Manga", "media_type": "manga" }],
              "rate_limit": { "requests_per_minute": 120 },
              "version": "0.1.4"
            }
        """.trimIndent()
        val parsed = json.decodeFromString<ClientMeResponse>(raw)
        assertEquals("Reader", parsed.account.label)
        assertEquals("ltc_1a2b3c4d", parsed.auth?.key?.prefix)
        assertEquals(120, parsed.rateLimit?.requestsPerMinute)
        assertEquals(1, parsed.libraries.size)
    }

    @Test
    fun parsesPageManifestAndDoublePairs() {
        val raw = """
            {
              "work_id": "w1",
              "page_count": 3,
              "reading_direction": "rtl",
              "pages": [
                { "idx": 0, "width": 1200, "height": 1800, "is_wide": false, "mime": "image/webp" },
                { "idx": 1, "width": 1200, "height": 1800, "is_wide": false, "mime": "image/webp" },
                { "idx": 2, "width": 2400, "height": 1800, "is_wide": true, "mime": "image/webp" }
              ],
              "double_pairs_cover_alone": [[0], [1], [2]],
              "double_pairs_no_cover": [[0, 1], [2]]
            }
        """.trimIndent()
        val manifest = json.decodeFromString<PageManifestDto>(raw)
        assertEquals("rtl", manifest.readingDirection)
        assertEquals(3, manifest.pages.size)
        assertTrue(manifest.pages[2].isWide)
        assertEquals(listOf(0, 1), manifest.doublePairsNoCover[0])
    }

    @Test
    fun parsesChapterAndBlockAnchors() {
        val raw = """
            {
              "chapter": {
                "work_id": "n1",
                "chapter_idx": 2,
                "title": "Chapter 2",
                "html": "<p>Hello</p>",
                "css": "",
                "word_count": 420,
                "blocks": [{ "block_idx": 0, "char_offset": 0 }]
              }
            }
        """.trimIndent()
        val resp = json.decodeFromString<ChapterResponseDto>(raw)
        assertEquals(2, resp.chapter.chapterIdx)
        assertEquals(1, resp.chapter.blocks.size)
    }

    @Test
    fun parsesWorkSeedColorAndErrorEnvelope() {
        val workRaw = """
            {
              "id": "w99",
              "title": "Lanterns",
              "media_type": "manga",
              "render_pipeline": "fixed",
              "cover_seed": 16744272,
              "progress": { "chapter_idx": 1, "page_idx": 4, "pct": 0.2, "total_pct": 0.25 }
            }
        """.trimIndent()
        val work = json.decodeFromString<WorkSummaryDto>(workRaw)
        assertTrue(work.isFixedPage)
        assertNotNull(work.seedColor())
        assertEquals(0.25f, work.progress!!.displayFraction, 0.001f)

        val errRaw = """{ "error": { "code": "insufficient_scope", "message": "api key lacks the required scope" } }"""
        val err = json.decodeFromString<LuthescaErrorEnvelope>(errRaw)
        assertEquals("insufficient_scope", err.error?.code)
    }

    @Test
    fun detectsAo3AccessFromApiKeyScopesAndParsesAo3CachedWorks() {
        val meRaw = """
            {
              "account": { "id": "acc-2", "username": "alice", "role": "user" },
              "auth": {
                "type": "api_key",
                "key": { "id": "k2", "name": "Phone", "prefix": "ltc_abcd", "scopes": ["catalog:read", "ao3:read"] },
                "scopes": ["catalog:read", "ao3:read"]
              }
            }
        """.trimIndent()
        val me = json.decodeFromString<ClientMeResponse>(meRaw)
        assertTrue(me.hasAo3Access)

        val cachedRaw = """
            {
              "works": [
                {
                  "work_id": "12345",
                  "title": "Starlight Archive",
                  "authors": ["WriterA"],
                  "fandoms": ["Original Work"],
                  "rating": "Teen And Up Audiences",
                  "word_count": 42000,
                  "chapter_count": 8,
                  "complete": true
                }
              ],
              "total": 1,
              "page": 1,
              "has_next": false
            }
        """.trimIndent()
        val cached = json.decodeFromString<Ao3CachedWorksResponse>(cachedRaw)
        assertEquals(1, cached.works.size)
        assertEquals("12345", cached.works[0].effectiveId)
        assertEquals("WriterA", cached.works[0].authorLabel)

        val pagesWork = json.decodeFromString<WorkSummaryDto>(
            """{"id":"p1","title":"PDF Book","media_type":"book","render_pipeline":"pages"}""",
        )
        assertTrue(pagesWork.isFixedPage)
        val textWork = json.decodeFromString<WorkSummaryDto>(
            """{"id":"n1","title":"EPUB Novel","media_type":"novel","render_pipeline":"text"}""",
        )
        assertFalse(textWork.isFixedPage)
    }
}
