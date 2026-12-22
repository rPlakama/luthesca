package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPage
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPageItem
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NovelTextSearchTest {

    private fun paragraph(idx: Int, text: String): NovelBlock =
        NovelBlock.Paragraph(idx, AnnotatedString(text))

    @Test
    fun findMatchesIsCaseInsensitiveAndNonOverlapping() {
        val blocks = listOf(
            paragraph(0, "The lantern glows. The LANTERN fades."),
            paragraph(1, "No match here"),
            NovelBlock.ImageBlock(2, "http://x/y.png", "lantern"),
            paragraph(3, "lantern again"),
        )
        val matches = NovelTextSearch.findMatches(blocks, "lantern")

        assertEquals(3, matches.size)
        assertEquals(listOf(0, 0, 3), matches.map { it.blockIdx })
        assertEquals(listOf(0, 0, 3), matches.map { it.blockListIndex })
        assertEquals("lantern", blocks[0].let { (it as NovelBlock.Paragraph).text.text.substring(matches[0].start, matches[0].end) })
        assertEquals("LANTERN", (blocks[0] as NovelBlock.Paragraph).text.text.substring(matches[1].start, matches[1].end))
        // Image alt text is never searchable.
        assertTrue(matches.none { it.blockIdx == 2 })

        // Overlapping occurrences are non-overlapping.
        val repeated = NovelTextSearch.findMatches(listOf(paragraph(0, "aaaa")), "aa")
        assertEquals(listOf(0, 2), repeated.map { it.start })

        // Short / whitespace-only queries never match.
        assertTrue(NovelTextSearch.findMatches(blocks, "a").isEmpty())
        assertTrue(NovelTextSearch.findMatches(blocks, "  a  ").isEmpty())
        assertTrue(NovelTextSearch.findMatches(blocks, "   ").isEmpty())
    }

    @Test
    fun findPageIndexLocatesTheSliceContainingTheMatch() {
        val block = paragraph(5, "0123456789abcdef")
        val pages = listOf(
            NovelPage(0, listOf(NovelPageItem(block, AnnotatedString("01234567"), 0)), 5, 0, 0.5),
            NovelPage(1, listOf(NovelPageItem(block, AnnotatedString("89abcdef"), 8)), 5, 8, 1.0),
        )
        assertEquals(0, NovelTextSearch.findPageIndex(pages, NovelTextMatch(0, 5, 0, 2, 4)))
        assertEquals(1, NovelTextSearch.findPageIndex(pages, NovelTextMatch(1, 5, 0, 9, 12)))
        // A hit straddling the split resolves to the first matching slice.
        assertEquals(0, NovelTextSearch.findPageIndex(pages, NovelTextMatch(2, 5, 0, 7, 9)))
        // Unknown block falls back to anchor search and never crashes.
        assertEquals(1, NovelTextSearch.findPageIndex(pages, NovelTextMatch(3, 99, 9, 0, 2)))
    }

    @Test
    fun cycleIndexWrapsBothDirections() {
        assertEquals(0, NovelTextSearch.cycleIndex(current = -1, total = 3, delta = 1))
        assertEquals(2, NovelTextSearch.cycleIndex(current = -1, total = 3, delta = -1))
        assertEquals(0, NovelTextSearch.cycleIndex(current = 2, total = 3, delta = 1))
        assertEquals(2, NovelTextSearch.cycleIndex(current = 0, total = 3, delta = -1))
        assertEquals(1, NovelTextSearch.cycleIndex(current = 1, total = 3, delta = 0))
        assertEquals(-1, NovelTextSearch.cycleIndex(current = 0, total = 0, delta = 1))
    }

    @Test
    fun searchHighlighterOffsetsBySliceAndPrioritizesActiveMatch() {
        val normal = SpanStyle(background = Color(0x33000000))
        val active = SpanStyle(background = Color(0x88000000))
        val content = buildAnnotatedString {
            append("3456789")
            addStyle(SpanStyle(fontWeight = FontWeight.Bold), 0, 2)
        }
        val matches = listOf(
            NovelTextMatch(0, 0, 0, 4, 7), // local 1..4 (active)
            NovelTextMatch(1, 0, 0, 8, 10), // local 5..7 (normal)
        )
        val result = NovelSearchHighlighter.apply(
            content = content,
            sliceOffsetInBlock = 3,
            matchesForBlock = matches,
            activeMatch = matches[0],
            normalStyle = normal,
            activeStyle = active,
        )
        assertEquals("3456789", result.text)
        assertTrue(result.spanStyles.any { it.item == SpanStyle(fontWeight = FontWeight.Bold) && it.start == 0 && it.end == 2 })
        assertTrue(result.spanStyles.any { it.item == active && it.start == 1 && it.end == 4 })
        assertTrue(result.spanStyles.any { it.item == normal && it.start == 5 && it.end == 7 })
        // No leftover copy of the active hit in the normal style.
        assertFalse(result.spanStyles.any { it.item == normal && it.start == 1 && it.end == 4 })
    }

    @Test
    fun searchHighlighterClipsMatchesAtSliceBoundariesAndNoOpsWhenEmpty() {
        val normal = SpanStyle(background = Color(0x33000000))
        val active = SpanStyle(background = Color(0x88000000))
        val content = AnnotatedString("3456")
        val match = NovelTextMatch(0, 0, 0, 2, 5) // overlaps slice start
        val result = NovelSearchHighlighter.apply(
            content = content,
            sliceOffsetInBlock = 3,
            matchesForBlock = listOf(match),
            activeMatch = null,
            normalStyle = normal,
            activeStyle = active,
        )
        assertTrue(result.spanStyles.any { it.item == normal && it.start == 0 && it.end == 2 })

        val untouched = NovelSearchHighlighter.apply(
            content = content,
            sliceOffsetInBlock = 100,
            matchesForBlock = listOf(match),
            activeMatch = match,
            normalStyle = normal,
            activeStyle = active,
        )
        assertTrue(untouched.spanStyles.isEmpty())
    }

    @Test
    fun matchesByBlockGroupsCorrectly() {
        val matches = listOf(
            NovelTextMatch(0, 1, 0, 0, 2),
            NovelTextMatch(1, 1, 0, 5, 7),
            NovelTextMatch(2, 4, 3, 0, 2),
        )
        val grouped = NovelTextSearch.matchesByBlock(matches)
        assertEquals(listOf(0, 1), grouped[1]?.map { it.index })
        assertEquals(listOf(2), grouped[4]?.map { it.index })
        assertTrue(NovelTextSearch.matchesByBlock(emptyList()).isEmpty())
        assertNull(grouped[9])
    }
}

class NovelAnnotationsTest {

    private fun range(
        id: String = "a",
        chapter: Int = 1,
        startBlock: Int = 1,
        startOffset: Int = 2,
        endBlock: Int = 1,
        endOffset: Int = 5,
        colorSlot: Int = 0,
    ) = NovelAnnotationRange(
        id = id,
        chapterIdx = chapter,
        startBlock = startBlock,
        startOffset = startOffset,
        endBlock = endBlock,
        endOffset = endOffset,
        selectedText = "text",
        noteMd = "",
        colorSlot = colorSlot,
    )

    @Test
    fun singleBlockRangeClampsToBlockLength() {
        val ann = range(startOffset = 2, endOffset = 9)
        val spans = NovelAnnotationHighlighter.rangesForBlock(listOf(ann), blockIdx = 1, blockTextLength = 6)
        assertEquals(1, spans.size)
        assertEquals(2, spans[0].start)
        assertEquals(6, spans[0].end)

        // Different block -> no span.
        assertTrue(NovelAnnotationHighlighter.rangesForBlock(listOf(ann), blockIdx = 2, blockTextLength = 6).isEmpty())
        // Empty/degenerate range -> no span.
        val empty = range(startOffset = 4, endOffset = 4)
        assertTrue(NovelAnnotationHighlighter.rangesForBlock(listOf(empty), blockIdx = 1, blockTextLength = 6).isEmpty())
        // Out-of-bounds offsets clamp away.
        val past = range(startOffset = 20, endOffset = 30)
        assertTrue(NovelAnnotationHighlighter.rangesForBlock(listOf(past), blockIdx = 1, blockTextLength = 6).isEmpty())
    }

    @Test
    fun crossBlockRangeCoversStartTailMiddleWholeAndEndHead() {
        val ann = range(startBlock = 1, startOffset = 6, endBlock = 3, endOffset = 4)
        val blocks = mapOf(0 to 10, 1 to 10, 2 to 8, 3 to 10, 4 to 10)
        val byBlock = blocks.mapValues { (blockIdx, len) ->
            NovelAnnotationHighlighter.rangesForBlock(listOf(ann), blockIdx, len)
        }
        assertTrue(byBlock.getValue(0).isEmpty())
        assertEquals(6, byBlock.getValue(1).single().start)
        assertEquals(10, byBlock.getValue(1).single().end)
        assertEquals(0, byBlock.getValue(2).single().start)
        assertEquals(8, byBlock.getValue(2).single().end)
        assertEquals(0, byBlock.getValue(3).single().start)
        assertEquals(4, byBlock.getValue(3).single().end)
        assertTrue(byBlock.getValue(4).isEmpty())
    }

    @Test
    fun annotationHighlighterPreservesInlineSpansAndOffsetsBySlice() {
        val ann = range(id = "x", startBlock = 1, startOffset = 3, endOffset = 5, colorSlot = 1)
        val slotColors = listOf(Color.Red, Color.Green, Color.Blue)
        val spans = NovelAnnotationHighlighter.rangesForBlock(listOf(ann), blockIdx = 1, blockTextLength = 10)
        val content = buildAnnotatedString {
            append("234567")
            addStyle(SpanStyle(fontWeight = FontWeight.Bold), 0, 1)
        }
        val result = NovelAnnotationHighlighter.apply(
            content = content,
            sliceOffsetInBlock = 2,
            spans = spans,
            slotColors = slotColors,
            fallbackColor = Color.Gray,
        )
        assertEquals("234567", result.text)
        assertTrue(result.spanStyles.any { it.item == SpanStyle(fontWeight = FontWeight.Bold) && it.start == 0 && it.end == 1 })
        // Annotation 3..5 in block coords, slice starts at 2 -> local 1..3, slot 1 color.
        assertTrue(result.spanStyles.any { it.item == SpanStyle(background = Color.Green) && it.start == 1 && it.end == 3 })
    }

    @Test
    fun annotationHighlighterFallsBackWhenSlotIsOutOfRange() {
        val ann = range(colorSlot = 9)
        val spans = NovelAnnotationHighlighter.rangesForBlock(listOf(ann), blockIdx = 1, blockTextLength = 6)
        val result = NovelAnnotationHighlighter.apply(
            content = AnnotatedString("123456"),
            sliceOffsetInBlock = 0,
            spans = spans,
            slotColors = listOf(Color.Red),
            fallbackColor = Color.Gray,
        )
        assertTrue(result.spanStyles.any { it.item == SpanStyle(background = Color.Gray) })
    }

    @Test
    fun buildAnnotationDraftTrimsSelectionAndOffsets() {
        val source = "  hello world  "
        val full = buildAnnotationDraft(source, 0, source.length, "  a note  ", colorSlot = 9)
        assertNotNull(full)
        assertEquals("hello world", full!!.selectedText)
        assertEquals(2, full.startOffset)
        assertEquals(2 + "hello world".length, full.endOffset)
        assertEquals("a note", full.noteMd)
        assertEquals(NOVEL_ANNOTATION_COLOR_SLOTS - 1, full.colorSlot)

        // "  hello world  ": indices 2..6 = "hello", 8..12 = "world".
        val word = buildAnnotationDraft(source, 8, 13, "", 0)
        assertNotNull(word)
        assertEquals("world", word!!.selectedText)
        assertEquals(8, word.startOffset)
        assertEquals(13, word.endOffset)

        // Selection including trailing whitespace shrinks offsets to the stored text.
        val trailing = buildAnnotationDraft(source, 10, source.length, "", 0)
        assertEquals("rld", trailing?.selectedText)
        assertEquals(10, trailing?.startOffset)
        assertEquals(13, trailing?.endOffset)

        // Reversed selection is normalized.
        val reversed = buildAnnotationDraft(source, 13, 8, "", 0)
        assertEquals("world", reversed?.selectedText)
        assertEquals(8, reversed?.startOffset)
        assertEquals(13, reversed?.endOffset)

        // Whitespace-only and empty selections are rejected.
        assertNull(buildAnnotationDraft(source, 0, 2, "note", 0))
        assertNull(buildAnnotationDraft(source, 5, 5, "note", 0))
        assertNull(buildAnnotationDraft(source, 7, 8, "note", 0))
        // Out-of-range selections are clamped to the source bounds before trimming.
        val clamped = buildAnnotationDraft("abc", 0, 99, "", 0)
        assertEquals("abc", clamped?.selectedText)
        assertEquals(0, clamped?.startOffset)
        assertEquals(3, clamped?.endOffset)
        assertNull(buildAnnotationDraft("", 0, 5, "", 0))
    }

    @Test
    fun createAndEditStatesExposeCorrectMode() {
        val create = novelCreateAnnotationState(chapterIdx = 3, blockIdx = 7, blockText = "Some chapter text")
        assertNull(create.annotationId)
        assertTrue(create.adjustable)
        assertFalse(create.isEditing)
        assertTrue(create.canSave)
        assertEquals(0, create.startOffset)
        assertEquals("Some chapter text".length, create.endOffset)
        assertEquals("Some chapter text", create.selectedText)

        val edit = novelEditAnnotationState(
            NovelAnnotationRange(
                id = "ann-1",
                chapterIdx = 2,
                startBlock = 4,
                startOffset = 1,
                endBlock = 5,
                endOffset = 3,
                selectedText = "quoted",
                noteMd = "my note",
                colorSlot = 7,
            ),
        )
        assertEquals("ann-1", edit.annotationId)
        assertTrue(edit.isEditing)
        assertFalse(edit.adjustable)
        assertTrue(edit.canSave)
        assertEquals("quoted", edit.selectedText)
        assertEquals("my note", edit.noteMd)
        assertEquals(NOVEL_ANNOTATION_COLOR_SLOTS - 1, edit.colorSlot)
    }
}
