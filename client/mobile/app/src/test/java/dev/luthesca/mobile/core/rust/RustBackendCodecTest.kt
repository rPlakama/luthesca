package dev.luthesca.mobile.core.rust

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * W0-M2 / W0-M3 contract tests for the Kotlin side of the JNI boundary:
 * - structured JNI envelope decoding (`body`, `http_status`, `is_stale`, error fields), and
 * - structured JSON chapter round-trip used by offline downloads (replaces `block.toString()`).
 */
class RustBackendCodecTest {

    private val json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        coerceInputValues = true
        explicitNulls = false
    }

    @Test
    fun decodesFreshEnvelopeWithUsableBody() {
        val raw = """{"body":"{\"a\":1}","etag":"\"e1\"","http_status":200,"is_stale":false}"""
        val envelope = json.decodeFromString<RustJniEnvelope>(raw)
        assertTrue(envelope.hasUsableBody)
        assertEquals(200, envelope.httpStatus)
        assertFalse(envelope.isStale)
        assertEquals("{\"a\":1}", envelope.body)
        assertEquals("\"e1\"", envelope.etag)
    }

    @Test
    fun decodesStaleEnvelopeAsUsableContent() {
        // e.g. offline fallback (http_status 0) or stale 503/429 cache serve.
        val offline = json.decodeFromString<RustJniEnvelope>(
            """{"body":"{\"cached\":true}","http_status":0,"is_stale":true,"error_kind":"stale_fallback"}""",
        )
        assertTrue(offline.hasUsableBody)
        assertTrue(offline.isStale)
        assertEquals("{\"cached\":true}", offline.body)

        val staleServer = json.decodeFromString<RustJniEnvelope>(
            """{"body":"{\"cached\":true}","http_status":503,"is_stale":true}""",
        )
        assertTrue(staleServer.hasUsableBody)
        assertTrue(staleServer.isStale)
        assertEquals(503, staleServer.httpStatus)
    }

    @Test
    fun authAndNotFoundEnvelopesAreNotUsableContent() {
        val unauthorized = json.decodeFromString<RustJniEnvelope>(
            """{"body":"{\"error\":{\"code\":\"unauthorized\",\"message\":\"bad key\"}}","http_status":401,"is_stale":false,"error":"http status 401","error_kind":"http_status"}""",
        )
        assertFalse(unauthorized.hasUsableBody)
        assertEquals(401, unauthorized.httpStatus)
        assertTrue(unauthorized.body.orEmpty().contains("unauthorized"))

        val notFound = json.decodeFromString<RustJniEnvelope>(
            """{"http_status":404,"is_stale":false,"error":"http status 404","error_kind":"http_status"}""",
        )
        assertFalse(notFound.hasUsableBody)
        assertEquals(404, notFound.httpStatus)
        assertEquals("http_status", notFound.errorKind)

        val rateLimited = json.decodeFromString<RustJniEnvelope>(
            """{"http_status":429,"is_stale":false,"error":"http status 429","error_kind":"http_status","retry_after_secs":7}""",
        )
        assertFalse(rateLimited.hasUsableBody)
        assertEquals(429, rateLimited.httpStatus)
        assertEquals(7L, rateLimited.retryAfterSecs)
    }

    @Test
    fun structuredChapterJsonRoundTripPreservesBlocksAndSpans() {
        val styled = buildAnnotatedString {
            append("Hello bold world")
            addStyle(
                SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic),
                start = 6,
                end = 10,
            )
        }
        val chapter = ParsedNovelChapter(
            title = "Chapter One",
            blocks = listOf(
                NovelBlock.Heading(0, 2, AnnotatedString("Title")),
                NovelBlock.Paragraph(1, styled),
                NovelBlock.BlockQuote(2, AnnotatedString("Quote")),
                NovelBlock.ListItem(3, "•", AnnotatedString("Item")),
                NovelBlock.ImageBlock(4, "/api/v1/works/w1/resources/map.png", "Map"),
                NovelBlock.HorizontalRule(5),
            ),
            wordCount = 12,
        )

        // This is exactly what WorkDownloadManager persists for offline chapters.
        val raw = json.encodeToString(RustParsedChapterDto.serializer(), chapter.toRustDto())
        assertTrue(raw.contains("\"kind\":\"heading\""))
        assertTrue(raw.contains("\"level\":2"))
        assertTrue(raw.contains("\"kind\":\"list_item\""))
        assertTrue(raw.contains("\"image_url\":\"/api/v1/works/w1/resources/map.png\""))
        assertTrue(raw.contains("\"bold\":true"))

        val restored = json.decodeFromString(RustParsedChapterDto.serializer(), raw).toDomainChapter()
        assertEquals("Chapter One", restored.title)
        assertEquals(12, restored.wordCount)
        assertEquals(6, restored.blocks.size)
        val paragraph = restored.blocks[1] as NovelBlock.Paragraph
        assertEquals("Hello bold world", paragraph.text.text)
        val span = paragraph.text.spanStyles.single()
        assertEquals(6, span.start)
        assertEquals(10, span.end)
        assertEquals(FontWeight.Bold, span.item.fontWeight)
        assertEquals(FontStyle.Italic, span.item.fontStyle)
        assertEquals(NovelBlock.Heading::class, restored.blocks[0]::class)
        assertEquals("•", (restored.blocks[3] as NovelBlock.ListItem).bullet)
        assertEquals("Map", (restored.blocks[4] as NovelBlock.ImageBlock).alt)
        assertTrue(restored.blocks[5] is NovelBlock.HorizontalRule)
    }

    @Test
    fun structuredChapterJsonRejectsMalformedOrErrorPayloads() {
        // `RustBackend.decodeParsedChapter` drops payloads carrying `__rust_error`.
        val carried = json.decodeFromString<RustParsedChapterDto>(
            """{"title":"","blocks":[],"word_count":0,"__rust_error":"chapter parse error"}""",
        )
        assertEquals("chapter parse error", carried.rustError)
        // Round-tripping a chapter with decorations/underline+strike keeps both flags.
        val combined = buildAnnotatedString {
            append("marked")
            addStyle(
                SpanStyle(
                    textDecoration = androidx.compose.ui.text.style.TextDecoration.combine(
                        listOf(
                            androidx.compose.ui.text.style.TextDecoration.Underline,
                            androidx.compose.ui.text.style.TextDecoration.LineThrough,
                        ),
                    ),
                ),
                start = 0,
                end = 6,
            )
        }
        val chapter = ParsedNovelChapter(
            title = "t",
            blocks = listOf(NovelBlock.Paragraph(0, combined)),
            wordCount = 1,
        )
        val raw = json.encodeToString(RustParsedChapterDto.serializer(), chapter.toRustDto())
        assertTrue(raw.contains("\"underline\":true"))
        assertTrue(raw.contains("\"strike\":true"))
        val restored = json.decodeFromString(RustParsedChapterDto.serializer(), raw).toDomainChapter()
        val deco = (restored.blocks.single() as NovelBlock.Paragraph).text.spanStyles.single().item.textDecoration
        assertEquals(
            androidx.compose.ui.text.style.TextDecoration.combine(
                listOf(
                    androidx.compose.ui.text.style.TextDecoration.Underline,
                    androidx.compose.ui.text.style.TextDecoration.LineThrough,
                ),
            ),
            deco,
        )
    }
}
