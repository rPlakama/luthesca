package dev.luthesca.mobile

import dev.luthesca.mobile.core.network.dto.AnnotationsResponse
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkMutationResponse
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkRequest
import dev.luthesca.mobile.core.network.dto.Ao3CommentsResponse
import dev.luthesca.mobile.core.network.dto.Ao3SessionStatusDto
import dev.luthesca.mobile.core.network.dto.Ao3UserStateDto
import dev.luthesca.mobile.core.network.dto.Ao3WorkDetailResponse
import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import dev.luthesca.mobile.core.network.dto.CheckpointEventDto
import dev.luthesca.mobile.core.network.dto.ClientFeaturesDto
import dev.luthesca.mobile.core.network.dto.CreateAnnotationRequest
import dev.luthesca.mobile.core.network.dto.ExternalConfigChangedEventDto
import dev.luthesca.mobile.core.network.dto.HelloEventDto
import dev.luthesca.mobile.core.network.dto.PrefsResponseDto
import dev.luthesca.mobile.core.network.dto.ProgressDto
import dev.luthesca.mobile.core.network.dto.ScanProgressEventDto
import dev.luthesca.mobile.core.network.dto.TranslationActiveJobDto
import dev.luthesca.mobile.core.network.dto.UpdateAnnotationRequest
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.core.network.dto.completeProgressRequest
import dev.luthesca.mobile.core.network.dto.isChapterRead
import dev.luthesca.mobile.core.network.dto.isWorkRead
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * W3-M1 / W0-M4 core contract tests: annotations, AO3 social/session/bookmark/comment DTOs,
 * `/api/v1/prefs`, SSE payload DTOs, and chapter/work read-state helpers.
 */
class CoreContractTest {

    private val json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        coerceInputValues = true
        explicitNulls = false
    }

    @Test
    fun annotationsResponseParsesAllFields() {
        val raw = """
            {
              "annotations": [
                {
                  "id": "ann-1", "work_id": "w1", "chapter_idx": 2,
                  "start_block": 3, "start_offset": 10, "end_block": 4, "end_offset": 12,
                  "selected_text": "lantern glow", "note_md": "**important**",
                  "color_slot": 2, "created_at": 1700000000000, "updated_at": 1700000005000
                }
              ]
            }
        """.trimIndent()
        val parsed = json.decodeFromString<AnnotationsResponse>(raw)
        val ann = parsed.annotations.single()
        assertEquals("ann-1", ann.id)
        assertEquals("w1", ann.workId)
        assertEquals(2, ann.chapterIdx)
        assertEquals(3, ann.startBlock)
        assertEquals(10, ann.startOffset)
        assertEquals(4, ann.endBlock)
        assertEquals(12, ann.endOffset)
        assertEquals("lantern glow", ann.selectedText)
        assertEquals("**important**", ann.noteMd)
        assertEquals(2, ann.colorSlot)
        assertEquals(1_700_000_000_000L, ann.createdAt)
    }

    @Test
    fun annotationRequestsEncodeServerFieldNames() {
        val create = json.encodeToJsonElement(
            CreateAnnotationRequest(
                chapterIdx = 2,
                startBlock = 3,
                startOffset = 10,
                endBlock = 4,
                endOffset = 12,
                selectedText = "lantern glow",
                noteMd = "note",
                colorSlot = 1,
            ),
        ).jsonObject
        assertEquals(2, create.getValue("chapter_idx").jsonPrimitive.int)
        assertEquals(3, create.getValue("start_block").jsonPrimitive.int)
        assertEquals(10, create.getValue("start_offset").jsonPrimitive.int)
        assertEquals(4, create.getValue("end_block").jsonPrimitive.int)
        assertEquals(12, create.getValue("end_offset").jsonPrimitive.int)
        assertEquals("lantern glow", create.getValue("selected_text").jsonPrimitive.content)
        assertEquals("note", create.getValue("note_md").jsonPrimitive.content)
        assertEquals(1, create.getValue("color_slot").jsonPrimitive.int)

        // Nullable update fields are omitted when null so PATCH only touches supplied keys.
        val update = json.encodeToJsonElement(UpdateAnnotationRequest(noteMd = "edited")).jsonObject
        assertEquals("edited", update.getValue("note_md").jsonPrimitive.content)
        assertFalse(update.containsKey("color_slot"))
    }

    @Test
    fun ao3UserStateCarriesBookmarkFields() {
        val raw = """
            {
              "work": { "ao3_id": "123", "title": "A Work", "authors": ["writer"] },
              "progress": { "work_id": "123", "chapter_idx": 2, "pct": 0.4 },
              "user_state": {
                "kudosed": true, "subscribed": true, "marked_for_later": false,
                "bookmark_id": 77,
                "bookmark": { "id": 77, "notes": "great", "tags": "favorite, long", "private": true, "rec": true }
              }
            }
        """.trimIndent()
        val parsed = json.decodeFromString<Ao3WorkDetailResponse>(raw)
        val state = parsed.userState
        assertEquals(true, state?.kudosed)
        assertEquals(true, state?.subscribed)
        assertEquals(false, state?.markedForLater)
        assertEquals(77L, state?.bookmarkId)
        assertEquals(77L, state?.bookmark?.id)
        assertEquals("great", state?.bookmark?.notes)
        assertEquals(listOf("favorite", "long"), state?.bookmark?.tagList)
        assertEquals(true, state?.bookmark?.isPrivate)
        assertEquals(true, state?.bookmark?.rec)
    }

    @Test
    fun ao3BookmarkRequestAndMutationResponseRoundTrip() {
        val request = Ao3BookmarkRequest(
            notes = "keep",
            tags = listOf("favorite", "long"),
            isPrivate = true,
            rec = true,
            collections = "col1",
        )
        val encoded = json.encodeToJsonElement(request).jsonObject
        assertEquals("keep", encoded.getValue("notes").jsonPrimitive.content)
        assertTrue(encoded.getValue("private").jsonPrimitive.boolean)
        assertEquals(2, encoded.getValue("tags").let { it as kotlinx.serialization.json.JsonArray }.size)

        val raw = """{"ok":true,"bookmark_id":88,"bookmark":{"id":88,"notes":"n","tags":"a, b","private":false,"rec":true}}"""
        val parsed = json.decodeFromString<Ao3BookmarkMutationResponse>(raw)
        assertEquals(88L, parsed.bookmarkId)
        assertEquals("a, b", parsed.bookmark?.tags)
        assertEquals(listOf("a", "b"), parsed.bookmark?.tagList)
    }

    @Test
    fun ao3CommentsResponseParsesNestedComments() {
        val raw = """
            {
              "comments": [
                {
                  "seq": 1, "comment_id": "c1", "parent_id": null, "depth": 0,
                  "author": "Reader", "author_login": "reader", "posted_at": "2025-01-01",
                  "edited_at": null, "body_html": "<p>Loved it</p>"
                },
                {
                  "seq": 2, "comment_id": "c2", "parent_id": "c1", "depth": 1,
                  "author": "Writer", "author_login": "writer", "posted_at": "2025-01-02",
                  "edited_at": "2025-01-03", "body_html": "<p>Thanks!</p>"
                }
              ],
              "total": 2,
              "has_more": false
            }
        """.trimIndent()
        val parsed = json.decodeFromString<Ao3CommentsResponse>(raw)
        assertEquals(2, parsed.comments.size)
        assertEquals("c1", parsed.comments[0].commentId)
        assertNull(parsed.comments[0].parentId)
        assertEquals("c1", parsed.comments[1].parentId)
        assertEquals(1, parsed.comments[1].depth)
        assertEquals(2L, parsed.total)
        assertFalse(parsed.hasMore)
    }

    @Test
    fun ao3SessionStatusParsesStatesAndPseuds() {
        val raw = """
            {
              "session": {
                "account_id": 3, "ao3_username": "reader", "state": "active",
                "pseuds": [{"id": 1, "name": "Reader"}],
                "updated_at": 100, "verified_at": 200, "has_stored_credentials": true
              }
            }
        """.trimIndent()
        val rawSession = json.parseToJsonElement(raw).jsonObject.getValue("session")
        val status = json.decodeFromJsonElement<Ao3SessionStatusDto>(rawSession)
        assertEquals("reader", status.ao3Username)
        assertEquals("active", status.state)
        assertTrue(status.isActive)
        assertTrue(status.isUsable)
        assertEquals("Reader", status.pseuds.single().name)
        assertTrue(status.hasStoredCredentials)

        val loggedOut = status.copy(state = Ao3SessionStatusDto.STATE_LOGGED_OUT)
        assertFalse(loggedOut.isActive)
        assertFalse(loggedOut.isUsable)
    }

    @Test
    fun prefsResponseParsesArbitraryJsonObject() {
        val raw = """{"prefs":{"theme":"dark","m3":{"seed":"#112233"},"reader":{"font_size":20}}}"""
        val parsed = json.decodeFromString<PrefsResponseDto>(raw)
        assertEquals("dark", parsed.prefs.getValue("theme").jsonPrimitive.content)
        assertEquals("#112233", parsed.prefs.getValue("m3").jsonObject.getValue("seed").jsonPrimitive.content)
    }

    @Test
    fun sseEventPayloadsDecodeIntoTypedDtos() {
        val hello = json.decodeFromString<HelloEventDto>(
            """{"type":"hello","version":"0.1.6","write_epoch":42}""",
        )
        assertEquals("0.1.6", hello.version)
        assertEquals(42L, hello.writeEpoch)

        val translation = json.decodeFromString<TranslationActiveJobDto>(
            """{"type":"ao3_translation","work_id":"local:w1","chapter_idx":2,"target_lang":"pt","status":"running","state":"running","done_blocks":3,"total_blocks":10,"completed_chunks":3,"total_chunks":10,"pct":30,"error":null,"updated_at":1234}""",
        )
        assertEquals("local:w1", translation.workId)
        assertEquals(2, translation.chapterIdx)
        assertTrue(translation.isRunning)
        assertEquals(3, translation.doneChunks)
        assertEquals(10, translation.effectiveTotalChunks)
        assertEquals(30, translation.progressPercent)
        assertEquals(1234L, translation.updatedAt)

        val scan = json.decodeFromString<ScanProgressEventDto>(
            """{"type":"stage_progress","stage":"extract","processed":5,"total":10}""",
        )
        assertEquals(ScanProgressEventDto.TYPE_STAGE, scan.type)
        assertEquals("extract", scan.stage)
        assertEquals(0.5f, scan.fraction ?: 0f, 0.0001f)
        assertFalse(scan.isTerminal)

        val scanDone = json.decodeFromString<ScanProgressEventDto>(
            """{"type":"scan_completed","discovered":10,"changed":4,"unchanged":6,"non_media":0,"aborted_roots":0,"duration_ms":1200}""",
        )
        assertTrue(scanDone.isTerminal)
        assertTrue(scanDone.isSuccess)
        assertEquals(1200L, scanDone.durationMs)

        val checkpoint = json.decodeFromString<CheckpointEventDto>(
            """{"type":"checkpoint","database":"library.db","mode":"truncate","busy":0,"log_frames":4,"checkpointed_frames":4,"wal_bytes":0,"unix_ms":99}""",
        )
        assertEquals("library.db", checkpoint.database)
        assertEquals(99L, checkpoint.unixMs)

        val external = json.decodeFromString<ExternalConfigChangedEventDto>(
            """{"type":"external_config_changed","features":{"ao3_enabled":true,"ao3_writes_enabled":false,"ao3_translation_enabled":true}}""",
        )
        assertEquals(ClientFeaturesDto(ao3Enabled = true, ao3WritesEnabled = false, ao3TranslationEnabled = true), external.features)
    }

    @Test
    fun readStateHelpersMirrorWebSemantics() {
        val chapters = listOf(
            ChapterSummaryDto(idx = 1, title = "One"),
            ChapterSummaryDto(idx = 2, title = "Two"),
            ChapterSummaryDto(idx = 3, title = "Three"),
        )
        val work = WorkSummaryDto(
            id = "w1",
            chapterCount = 3,
            chapters = chapters,
            progress = ProgressDto(chapterIdx = 2, pct = 0.5, completed = false),
        )
        assertFalse(isWorkRead(work))
        assertTrue(isChapterRead(work.progress, chapters[0]))
        assertFalse(isChapterRead(work.progress, chapters[1]))
        assertFalse(isChapterRead(work.progress, chapters[2]))

        // 99% of the active chapter counts as read.
        val nearlyDone = ProgressDto(chapterIdx = 2, pct = 0.99)
        assertTrue(isChapterRead(nearlyDone, chapters[1]))
        assertFalse(isChapterRead(nearlyDone, chapters[2]))

        // Completed marks every chapter (and the work) read.
        val completed = ProgressDto(chapterIdx = 2, pct = 0.5, completed = true)
        assertTrue(isWorkRead(work.copy(progress = completed)))
        assertTrue(chapters.all { isChapterRead(completed, it) })
        assertFalse(isChapterRead(null, chapters[0]))
    }

    @Test
    fun completeProgressRequestMatchesWebPayloads() {
        val textWork = WorkSummaryDto(id = "n1", chapterCount = 4, renderPipeline = "text")
        val textReq = completeProgressRequest(textWork)
        assertEquals(4, textReq.chapterIdx)
        assertEquals(0, textReq.pageIdx)
        assertEquals(1.0, textReq.pct, 0.0)
        assertTrue(textReq.completed)
        assertNull(textReq.updatedAt)

        val manga = WorkSummaryDto(
            id = "m1",
            mediaType = "manga",
            renderPipeline = "pages",
            chapterCount = 0,
            pageCount = 12,
        )
        val mangaReq = completeProgressRequest(manga)
        assertEquals(1, mangaReq.chapterIdx)
        assertEquals(11, mangaReq.pageIdx)
        assertEquals(1.0, mangaReq.pct, 0.0)
        assertTrue(mangaReq.completed)
    }

}
