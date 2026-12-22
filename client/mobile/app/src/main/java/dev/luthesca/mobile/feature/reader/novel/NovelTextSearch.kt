package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPage
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPaginator
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import java.util.Locale
import kotlin.math.max
import kotlin.math.min

/**
 * One in-chapter search hit. [start]/[end] are UTF-16 char offsets into the *full* text of the
 * block at [blockListIndex] (matching `NovelBlock.text.text`), independent of pagination slices.
 */
@Immutable
data class NovelTextMatch(
    val index: Int,
    val blockIdx: Int,
    val blockListIndex: Int,
    val start: Int,
    val end: Int,
) {
    val length: Int get() = end - start
}

/**
 * Pure in-chapter search over parsed [NovelBlock]s:
 * - Case-insensitive (locale-stable via [Locale.ROOT]), non-overlapping literal matches.
 * - Queries shorter than [MIN_QUERY_LENGTH] produce no hits (avoids highlighting single letters).
 * - Ignores non-text blocks (images / horizontal rules).
 */
object NovelTextSearch {
    const val MIN_QUERY_LENGTH = 2

    fun searchableText(block: NovelBlock): String? = when (block) {
        is NovelBlock.Heading -> block.text.text
        is NovelBlock.Paragraph -> block.text.text
        is NovelBlock.BlockQuote -> block.text.text
        is NovelBlock.ListItem -> block.text.text
        is NovelBlock.ImageBlock -> null
        is NovelBlock.HorizontalRule -> null
    }

    fun fullTextLength(block: NovelBlock): Int = searchableText(block)?.length ?: 0

    fun findMatches(blocks: List<NovelBlock>, query: String): List<NovelTextMatch> {
        val needle = query.trim()
        if (needle.length < MIN_QUERY_LENGTH) return emptyList()
        val lowerNeedle = needle.lowercase(Locale.ROOT)
        val out = mutableListOf<NovelTextMatch>()
        blocks.forEachIndexed { listIdx, block ->
            val text = searchableText(block) ?: return@forEachIndexed
            val haystack = text.lowercase(Locale.ROOT)
            // Guard: lowercase() can change length for exotic characters; fall back to direct scan
            // in that case so offsets always stay valid for the original block text.
            if (haystack.length != text.length) {
                val needleLower = lowerNeedle
                var from = 0
                while (from <= text.length - needle.length) {
                    val candidate = text.substring(from, from + needle.length).lowercase(Locale.ROOT)
                    if (candidate == needleLower) {
                        out += NovelTextMatch(out.size, block.blockIdx, listIdx, from, from + needle.length)
                        from += needle.length
                    } else {
                        from += 1
                    }
                }
                return@forEachIndexed
            }
            var from = 0
            while (from <= haystack.length - lowerNeedle.length) {
                val at = haystack.indexOf(lowerNeedle, from)
                if (at < 0) break
                out += NovelTextMatch(out.size, block.blockIdx, listIdx, at, at + needle.length)
                from = at + needle.length
            }
        }
        return out
    }

    fun matchesByBlock(matches: List<NovelTextMatch>): Map<Int, List<NovelTextMatch>> =
        if (matches.isEmpty()) emptyMap() else matches.groupBy { it.blockIdx }

    /**
     * Resolves which paginated page contains [match]. A block may be split across several pages, so
     * each [NovelPage] item is checked by its `(blockIdx, charOffsetInBlock .. +sliceLength)` window.
     */
    fun findPageIndex(pages: List<NovelPage>, match: NovelTextMatch): Int {
        if (pages.isEmpty()) return 0
        pages.forEachIndexed { pageIdx, page ->
            val hit = page.items.any { item ->
                if (item.block.blockIdx != match.blockIdx) return@any false
                val sliceStart = item.charOffsetInBlock
                val sliceLen = item.textSlice?.length ?: fullTextLength(item.block)
                val sliceEnd = sliceStart + sliceLen
                match.start < sliceEnd && match.end > sliceStart
            }
            if (hit) return pageIdx
        }
        return NovelPaginator.findPageForAnchor(pages, match.blockIdx, match.start)
            .coerceIn(0, pages.lastIndex)
    }

    /** Cycles [current] by [delta] within `0 until total`, wrapping around; `-1` when empty. */
    fun cycleIndex(current: Int, total: Int, delta: Int): Int {
        if (total <= 0) return -1
        if (current !in 0 until total) return if (delta >= 0) 0 else total - 1
        return ((current + delta) % total + total) % total
    }
}

/**
 * Overlays search-hit backgrounds onto an already-highlighted [AnnotatedString] slice.
 * Existing [AnnotatedString.spanStyles] are preserved; [activeMatch] is applied last so the
 * currently jumped-to hit stays visually dominant even when hits overlap annotations.
 */
object NovelSearchHighlighter {
    fun apply(
        content: AnnotatedString,
        sliceOffsetInBlock: Int,
        matchesForBlock: List<NovelTextMatch>?,
        activeMatch: NovelTextMatch?,
        normalStyle: SpanStyle,
        activeStyle: SpanStyle,
    ): AnnotatedString {
        if (matchesForBlock.isNullOrEmpty()) return content
        val sliceStart = sliceOffsetInBlock
        val sliceEnd = sliceStart + content.length
        val inSlice = matchesForBlock.filter { it.end > sliceStart && it.start < sliceEnd }
        if (inSlice.isEmpty()) return content
        return buildAnnotatedString {
            append(content)
            inSlice.forEach { match ->
                val isActive = activeMatch != null && match.start == activeMatch.start && match.end == activeMatch.end
                if (!isActive) addHighlight(match, sliceStart, sliceEnd, normalStyle)
            }
            activeMatch?.let { match ->
                if (inSlice.any { it.start == match.start && it.end == match.end }) {
                    addHighlight(match, sliceStart, sliceEnd, activeStyle)
                }
            }
        }
    }

    private fun androidx.compose.ui.text.AnnotatedString.Builder.addHighlight(
        match: NovelTextMatch,
        sliceStart: Int,
        sliceEnd: Int,
        style: SpanStyle,
    ) {
        val start = max(match.start, sliceStart)
        val end = min(match.end, sliceEnd)
        if (end > start) {
            addStyle(style, start - sliceStart, end - sliceStart)
        }
    }
}
