package dev.luthesca.mobile.core.network

/**
 * One dispatched Server-Sent Event frame.
 *
 * @property event SSE `event:` field (defaults to `"message"`).
 * @property data concatenated `data:` lines (multi-line payloads joined with `\n`).
 * @property id last event id seen (`id:` field or the last id from an earlier frame).
 */
data class SseFrame(
    val event: String,
    val data: String,
    val id: String?,
)

/**
 * Incremental SSE line parser (WHATWG EventSource wire format).
 *
 * Feed it one line at a time (without the trailing newline); it returns a completed frame
 * when a blank line terminates a non-empty data buffer, or `null` otherwise. Comments
 * (`:` prefix, including the server's `: keep-alive`) are ignored. Pure Kotlin so the wire
 * parsing is JVM-unit-testable without network or Android dependencies.
 */
class SseFrameParser {
    private var eventName: String? = null
    private val dataLines = ArrayList<String>()
    private var frameId: String? = null
    private var lastEventId: String? = null

    /** Last event id across frames (used for `Last-Event-ID` on reconnect). */
    val currentEventId: String? get() = lastEventId

    fun reset() {
        eventName = null
        dataLines.clear()
        frameId = null
    }

    /** Feeds one raw line (with or without a trailing `\r`/`\n`). */
    fun feedLine(rawLine: String): SseFrame? {
        val line = rawLine.trimEnd('\r')
        if (line.isEmpty()) {
            if (dataLines.isEmpty()) {
                // Blank line without data: ignore per spec (comments/keep-alives).
                eventName = null
                frameId = null
                return null
            }
            val frame = SseFrame(
                event = eventName?.takeIf { it.isNotEmpty() } ?: "message",
                data = dataLines.joinToString("\n"),
                id = frameId ?: lastEventId,
            )
            eventName = null
            dataLines.clear()
            frameId = null
            return frame
        }
        if (line.startsWith(":")) return null
        val colon = line.indexOf(':')
        val field: String
        val rawValue: String
        if (colon < 0) {
            field = line
            rawValue = ""
        } else {
            field = line.substring(0, colon)
            rawValue = line.substring(colon + 1)
        }
        // A single leading space after the colon is part of the framing, not the value.
        val value = if (rawValue.startsWith(" ")) rawValue.substring(1) else rawValue
        when (field) {
            "event" -> eventName = value
            "data" -> dataLines.add(value)
            "id" -> if (!value.contains('\u0000')) {
                lastEventId = value
                frameId = value
            }
            // `retry` (reconnection time) is intentionally ignored: the client owns backoff.
            else -> Unit
        }
        return null
    }
}
