package dev.luthesca.mobile.feature.ao3

import org.jsoup.Jsoup

/**
 * Converts AO3 summary HTML into plain text for the expandable description.
 *
 * AO3 summaries are untrusted rich-text HTML, so they are always parsed through Jsoup (never
 * rendered as raw HTML) and the callers run this on `Dispatchers.Default` because parsing is
 * CPU-bound and must never block the Android main thread.
 */
internal fun parseAo3SummaryText(html: String?): String? {
    val raw = html?.takeIf { it.isNotBlank() } ?: return null
    return runCatching { Jsoup.parseBodyFragment(raw).text() }
        .getOrDefault("")
        .takeIf { it.isNotBlank() }
}
