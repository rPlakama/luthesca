package dev.luthesca.mobile.core.sync

import dev.luthesca.mobile.core.network.dto.Ao3ProgressUpdateRequest
import dev.luthesca.mobile.core.network.dto.ProgressUpdateRequest
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import retrofit2.HttpException
import retrofit2.Response
import java.io.IOException

/**
 * W0-M4: outbox source tagging, `updatedAt` ordering, legacy decoding, and the
 * transient-vs-permanent failure policy (only IO / 408 / 429 / 5xx are retried; permanent
 * 4xx entries are dropped so one deleted work cannot block the whole queue).
 */
class ProgressSyncManagerOutboxTest {

    private val json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        coerceInputValues = true
        explicitNulls = false
    }
    private val serializer = MapSerializer(String.serializer(), PendingProgressEntry.serializer())

    private fun httpException(code: Int): HttpException =
        HttpException(Response.error<Any>(code, "{}".toResponseBody("application/json".toMediaType())))

    @Test
    fun transientFailuresAreRetried() {
        assertTrue(ProgressSyncManager.isTransientProgressFailure(IOException("offline")))
        assertTrue(ProgressSyncManager.isTransientProgressFailure(httpException(408)))
        assertTrue(ProgressSyncManager.isTransientProgressFailure(httpException(429)))
        assertTrue(ProgressSyncManager.isTransientProgressFailure(httpException(500)))
        assertTrue(ProgressSyncManager.isTransientProgressFailure(httpException(502)))
        assertTrue(ProgressSyncManager.isTransientProgressFailure(httpException(503)))
        // Unknown/non-HTTP failures are kept queued rather than silently losing progress.
        assertTrue(ProgressSyncManager.isTransientProgressFailure(IllegalStateException("transport")))
    }

    @Test
    fun permanentClientErrorsAreDropped() {
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(400)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(401)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(403)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(404)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(409)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(410)))
        assertFalse(ProgressSyncManager.isTransientProgressFailure(httpException(422)))
    }

    @Test
    fun newLocalEntryIsSourceTaggedAndRoundTrips() {
        val request = ProgressUpdateRequest(chapterIdx = 3, blockIdx = 7, pct = 0.42, updatedAt = 1_000L)
        val entry = PendingProgressEntry(workId = "w1", request = request, updatedAt = 1_000L)
        assertFalse(entry.isAo3)
        assertTrue(entry.isWellFormed)
        assertEquals("local", entry.source)
        assertEquals(1_000L, entry.effectiveUpdatedAt)

        val encoded = json.encodeToString(serializer, mapOf("local:w1" to entry))
        val decoded = json.decodeFromString(serializer, encoded)
        val restored = decoded.getValue("local:w1")
        assertEquals("local", restored.source)
        assertEquals("w1", restored.workId)
        assertEquals(3, restored.request?.chapterIdx)
        assertEquals(0.42, restored.request?.pct ?: 0.0, 0.0)
        assertEquals(1_000L, restored.effectiveUpdatedAt)
    }

    @Test
    fun newAo3EntryRoundTripsWithSourceAo3() {
        val ao3 = Ao3ProgressUpdateRequest(chapterIdx = 5, blockIdx = 2, charOffset = 10, pct = 0.9)
        val entry = PendingProgressEntry(
            workId = "ao3:42",
            source = PendingProgressEntry.SOURCE_AO3,
            ao3Request = ao3,
            updatedAt = 2_000L,
        )
        assertTrue(entry.isAo3)
        assertTrue(entry.isWellFormed)
        assertNull(entry.request)

        val encoded = json.encodeToString(serializer, mapOf("ao3:ao3:42" to entry))
        val restored = json.decodeFromString(serializer, encoded).getValue("ao3:ao3:42")
        assertEquals("ao3", restored.source)
        assertEquals("ao3:42", restored.workId)
        assertEquals(5, restored.ao3Request?.chapterIdx)
        assertEquals(0.9, restored.ao3Request?.pct ?: 0.0, 0.0)
        assertNull(restored.request)
        assertEquals(2_000L, restored.effectiveUpdatedAt)
    }

    @Test
    fun legacyWorkIdKeyedEntryDecodesAsLocal() {
        // Pre-W0-M4 outbox format: map keyed by workId, no source/updatedAt/ao3Request fields.
        val legacy = """
            {"w1":{"workId":"w1","request":{"chapter_idx":2,"page_idx":0,"block_idx":4,"char_offset":9,"pct":0.5,"completed":false,"updated_at":12345}}}
        """.trimIndent()
        val decoded = json.decodeFromString(serializer, legacy)
        val entry = decoded.getValue("w1")
        assertEquals("local", entry.source)
        assertFalse(entry.isAo3)
        assertTrue(entry.isWellFormed)
        assertEquals("local", entry.source)
        // Effective updatedAt falls back to the embedded request timestamp for legacy rows.
        assertEquals(12_345L, entry.effectiveUpdatedAt)
        assertEquals(2, entry.request?.chapterIdx)
    }

    @Test
    fun malformedEntryIsNotWellFormed() {
        assertFalse(PendingProgressEntry(workId = "w1", source = "local", request = null).isWellFormed)
        assertFalse(PendingProgressEntry(workId = "w1", source = "ao3", ao3Request = null).isWellFormed)
        assertFalse(PendingProgressEntry(workId = " ", request = ProgressUpdateRequest()).isWellFormed)
    }
}
