package dev.luthesca.mobile.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SseFrameParserTest {

    @Test
    fun parsesSimpleEventFrame() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine("event: hello"))
        assertNull(parser.feedLine("data: {\"type\":\"hello\",\"version\":\"0.1.6\"}"))
        val frame = parser.feedLine("")
        assertEquals(SseFrame("hello", "{\"type\":\"hello\",\"version\":\"0.1.6\"}", null), frame)
    }

    @Test
    fun defaultsEventNameToMessageAndJoinsMultilineData() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine("data: first line"))
        assertNull(parser.feedLine("data:second line"))
        val frame = parser.feedLine("")
        assertEquals("message", frame?.event)
        assertEquals("first line\nsecond line", frame?.data)
    }

    @Test
    fun ignoresCommentsAndKeepAlivesAndBlankLinesWithoutData() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine(": keep-alive"))
        assertNull(parser.feedLine(""))
        assertNull(parser.feedLine("event: ignored-without-data"))
        assertNull(parser.feedLine(""))
        assertNull(parser.feedLine("data: real"))
        assertEquals(SseFrame("message", "real", null), parser.feedLine(""))
    }

    @Test
    fun tracksLastEventIdAcrossFrames() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine("id: 42"))
        assertNull(parser.feedLine("event: ao3_translation"))
        assertNull(parser.feedLine("data: {\"type\":\"ao3_translation\"}"))
        val first = parser.feedLine("")
        assertEquals("42", first?.id)
        assertEquals("42", parser.currentEventId)

        // A following frame without an id inherits the last seen id.
        assertNull(parser.feedLine("data: second"))
        val second = parser.feedLine("")
        assertEquals("42", second?.id)
    }

    @Test
    fun toleratesCrlfAndMissingSpaceAfterColon() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine("event:scan\r"))
        assertNull(parser.feedLine("data:{\"type\":\"scan_completed\"}\r"))
        val frame = parser.feedLine("\r")
        assertEquals(SseFrame("scan", "{\"type\":\"scan_completed\"}", null), frame)
    }

    @Test
    fun unknownFieldsAreIgnored() {
        val parser = SseFrameParser()
        assertNull(parser.feedLine("retry: 5000"))
        assertNull(parser.feedLine("custom: value"))
        assertNull(parser.feedLine("data: payload"))
        assertEquals(SseFrame("message", "payload", null), parser.feedLine(""))
    }
}
