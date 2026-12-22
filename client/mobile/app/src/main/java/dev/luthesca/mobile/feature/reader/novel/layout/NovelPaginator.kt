package dev.luthesca.mobile.feature.reader.novel.layout

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.Constraints
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock

/**
 * One rendered slice of a [NovelBlock] on a paginated [NovelPage].
 */
@Immutable
data class NovelPageItem(
    val block: NovelBlock,
    val textSlice: AnnotatedString? = null,
    val charOffsetInBlock: Int = 0,
)

/**
 * One viewport-fitted page produced by [NovelPaginator], tagged with its exact
 * `(startBlockIdx, startCharOffset)` anchor so toggling Scroll ↔ Paginated or resizing fonts
 * always lands on the exact same sentence.
 */
@Immutable
data class NovelPage(
    val pageIndex: Int,
    val items: List<NovelPageItem>,
    val startBlockIdx: Int,
    val startCharOffset: Int,
    val chapterFraction: Double,
)

/**
 * Pure Compose [TextMeasurer]-based dynamic paginator for the in-house Novel Reader.
 */
object NovelPaginator {

    fun paginate(
        blocks: List<NovelBlock>,
        textMeasurer: TextMeasurer,
        bodyStyle: TextStyle,
        headingStyle: TextStyle,
        maxWidthPx: Int,
        maxHeightPx: Int,
        paragraphSpacingPx: Int,
    ): List<NovelPage> {
        if (blocks.isEmpty() || maxWidthPx <= 0 || maxHeightPx <= 0) {
            return emptyList()
        }

        val pages = mutableListOf<MutableList<NovelPageItem>>()
        var currentItems = mutableListOf<NovelPageItem>()
        var usedHeight = 0

        fun flushPage() {
            if (currentItems.isNotEmpty()) {
                pages += currentItems
                currentItems = mutableListOf()
                usedHeight = 0
            }
        }

        val constraints = Constraints(maxWidth = maxWidthPx)

        for (block in blocks) {
            when (block) {
                is NovelBlock.HorizontalRule -> {
                    val hrHeight = 24 + paragraphSpacingPx
                    if (usedHeight + hrHeight > maxHeightPx && currentItems.isNotEmpty()) {
                        flushPage()
                    }
                    currentItems += NovelPageItem(block)
                    usedHeight += hrHeight
                }

                is NovelBlock.ImageBlock -> {
                    val imgHeight = (maxHeightPx * 0.45f).toInt().coerceAtLeast(160) + paragraphSpacingPx
                    if (usedHeight + imgHeight > maxHeightPx && currentItems.isNotEmpty()) {
                        flushPage()
                    }
                    currentItems += NovelPageItem(block)
                    usedHeight += imgHeight
                }

                is NovelBlock.Heading,
                is NovelBlock.Paragraph,
                is NovelBlock.BlockQuote,
                is NovelBlock.ListItem,
                -> {
                    val style = if (block is NovelBlock.Heading) headingStyle else bodyStyle
                    val fullText = when (block) {
                        is NovelBlock.Heading -> block.text
                        is NovelBlock.Paragraph -> block.text
                        is NovelBlock.BlockQuote -> block.text
                        is NovelBlock.ListItem -> block.text
                    }
                    if (fullText.isEmpty()) continue

                    val layout = textMeasurer.measure(
                        text = fullText,
                        style = style,
                        constraints = constraints,
                    )

                    var startLine = 0
                    while (startLine < layout.lineCount) {
                        val available = (maxHeightPx - usedHeight).coerceAtLeast(0)
                        val firstLineHeight = (layout.getLineBottom(startLine) - layout.getLineTop(startLine)).toInt()

                        if (firstLineHeight > available && currentItems.isNotEmpty()) {
                            flushPage()
                            continue
                        }

                        var endLine = startLine
                        val baseTop = layout.getLineTop(startLine)
                        while (endLine + 1 < layout.lineCount) {
                            val nextHeight = (layout.getLineBottom(endLine + 1) - baseTop).toInt()
                            if (nextHeight <= (maxHeightPx - usedHeight)) {
                                endLine++
                            } else {
                                break
                            }
                        }

                        val maxLen = fullText.length
                        val startChar = layout.getLineStart(startLine).coerceIn(0, maxLen)
                        val endChar = layout.getLineEnd(endLine, visibleEnd = true).coerceIn(startChar, maxLen)
                        val slice = if (endChar > startChar) fullText.subSequence(startChar, endChar) else AnnotatedString("")
                        val sliceHeight = (layout.getLineBottom(endLine) - baseTop).toInt().coerceAtLeast(1)

                        if (slice.isNotEmpty()) {
                            currentItems += NovelPageItem(
                                block = block,
                                textSlice = slice,
                                charOffsetInBlock = startChar,
                            )
                            usedHeight += sliceHeight
                        }

                        startLine = endLine + 1
                        if (startLine < layout.lineCount) {
                            flushPage()
                        } else {
                            usedHeight += paragraphSpacingPx
                        }
                    }
                }
            }
        }

        flushPage()

        val total = pages.size.coerceAtLeast(1)
        return pages.mapIndexed { idx, items ->
            val first = items.first()
            NovelPage(
                pageIndex = idx,
                items = items,
                startBlockIdx = first.block.blockIdx,
                startCharOffset = first.charOffsetInBlock,
                chapterFraction = (idx + 1).toDouble() / total.toDouble(),
            )
        }
    }

    /**
     * Finds the page index containing `(blockIdx, charOffset)` so anchor round-trips across
     * font-size changes and Scroll ↔ Paginated mode switches stay locked to the reader's spot.
     */
    fun findPageForAnchor(pages: List<NovelPage>, blockIdx: Int, charOffset: Int): Int {
        if (pages.isEmpty()) return 0
        var bestIdx = 0
        for (i in pages.indices) {
            val p = pages[i]
            val beforeOrAt = p.startBlockIdx < blockIdx ||
                (p.startBlockIdx == blockIdx && p.startCharOffset <= charOffset)
            if (beforeOrAt) {
                bestIdx = i
            } else {
                break
            }
        }
        return bestIdx
    }
}
