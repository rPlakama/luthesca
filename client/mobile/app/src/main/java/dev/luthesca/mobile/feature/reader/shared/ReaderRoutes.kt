package dev.luthesca.mobile.feature.reader.shared

import android.net.Uri

/**
 * Single source of truth for the mobile reader navigation graph (`LuthescaNavHost`):
 *
 * - Every dynamic route parameter is URL-encoded with [Uri.encode] before it is interpolated into
 *   a route, so work/series IDs containing `/`, `?`, `#`, `%` or spaces can never corrupt the
 *   route or inject query parameters.
 * - Neighbor hand-off parameters are explicit and lossless:
 *   - Novel: `?pos=end` (and `chapter=-1` meaning "last readable chapter of the work").
 *   - Manga: `?page=last` (also accepts legacy `-1`); numeric `?page=N` still jumps to page N.
 * - Pure parsing helpers ([parseInitialPage], [parseFromEnd]) are JVM-unit-testable without
 *   Android framework calls; only the route builders touch `android.net.Uri`.
 */
object ReaderRoutes {
    const val MANGA_ROUTE = "reader/manga/{workId}?page={page}"
    const val NOVEL_ROUTE = "reader/novel/{workId}?chapter={chapter}&original={original}&pos={pos}"
    const val AO3_ROUTE = "reader/ao3/{workId}?chapter={chapter}&original={original}"

    const val PAGE_LAST = "last"
    const val POS_START = "start"
    const val POS_END = "end"

    /** Builds `reader/manga/{workId}?page={page}` for a numeric landing page. */
    fun manga(workId: String, page: Int = 0): String {
        val safePage = page.coerceAtLeast(0)
        return "reader/manga/${Uri.encode(workId)}?page=$safePage"
    }

    /** Builds `reader/manga/{workId}?page=last` for a backward edge-pull into the previous volume. */
    fun mangaFromEnd(workId: String): String =
        "reader/manga/${Uri.encode(workId)}?page=$PAGE_LAST"

    /**
     * Builds `reader/novel/{workId}?chapter={chapter}&original={original}&pos={pos}`.
     * When [fromEnd] is true the reader lands on the last readable chapter and at the bottom /
     * last page of that chapter (backward edge-pull hand-off).
     */
    fun novel(
        workId: String,
        chapter: Int = 1,
        original: Boolean = false,
        fromEnd: Boolean = false,
    ): String {
        val targetChapter = if (fromEnd) -1 else chapter.coerceAtLeast(1)
        val targetPos = posParam(fromEnd)
        return "reader/novel/${Uri.encode(workId)}?chapter=$targetChapter&original=$original&pos=$targetPos"
    }

    /** Builds `reader/ao3/{workId}?chapter={chapter}&original={original}`. */
    fun ao3(workId: String, chapter: Int = 1, original: Boolean = false): String =
        "reader/ao3/${Uri.encode(workId)}?chapter=${chapter.coerceAtLeast(1)}&original=$original"

    /**
     * Parses the `page` query argument for the manga reader.
     * `"last"` (case-insensitive) maps to `-1` (land on the final page); numeric values are
     * clamped at `0`; anything malformed falls back to the first page.
     */
    fun parseInitialPage(raw: String?): Int {
        val token = raw?.trim().orEmpty()
        if (token.equals(PAGE_LAST, ignoreCase = true)) return -1
        val parsed = token.toIntOrNull() ?: return 0
        // Legacy/negative hand-off (`?page=-1`) means "last page", same as `?page=last`.
        return if (parsed < 0) -1 else parsed
    }

    /** Parses the novel hand-off `pos` query argument; only `"end"` lands at the bottom of a chapter. */
    fun parseFromEnd(raw: String?): Boolean =
        raw?.trim().equals(POS_END, ignoreCase = true)

    fun pageParam(fromEnd: Boolean): String = if (fromEnd) PAGE_LAST else "0"

    fun posParam(fromEnd: Boolean): String = if (fromEnd) POS_END else POS_START
}
