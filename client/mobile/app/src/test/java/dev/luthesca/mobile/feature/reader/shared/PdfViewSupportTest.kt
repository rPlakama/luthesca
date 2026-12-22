package dev.luthesca.mobile.feature.reader.shared

import dev.luthesca.mobile.core.network.dto.ChapterSummaryDto
import dev.luthesca.mobile.core.network.dto.PdfViewSupport
import dev.luthesca.mobile.core.network.dto.ProgressDto
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Unit tests for the pure PDF `pages` ↔ `text` helper (TASKS W3-M1):
 * format detection, Web-parity 15-page `Pages X–Y` synthetic chapters, page ↔ chapter mapping and
 * resume-position derivation from either view's progress payload.
 */
class PdfViewSupportTest {

    private fun pdfWork(
        pageCount: Int,
        progress: ProgressDto? = null,
        chapters: List<ChapterSummaryDto> = emptyList(),
        chapterCount: Int = 0,
    ) = WorkSummaryDto(
        id = "pdf-1",
        format = "pdf",
        mediaType = "book",
        renderPipeline = "pages",
        pageCount = pageCount,
        chapterCount = chapterCount,
        chapters = chapters,
        progress = progress,
    )

    private fun textWork(
        chapters: List<ChapterSummaryDto> = emptyList(),
        chapterCount: Int = 0,
        progress: ProgressDto? = null,
    ) = WorkSummaryDto(
        id = "book-1",
        format = "epub",
        mediaType = "book",
        renderPipeline = "text",
        pageCount = 0,
        chapterCount = chapterCount,
        chapters = chapters,
        progress = progress,
    )

    private fun pageProgress(pageIdx: Int, pct: Double = 0.5) = ProgressDto(
        chapterIdx = 1,
        pageIdx = pageIdx,
        pct = pct,
    )

    private fun textProgress(chapterIdx: Int, blockIdx: Int = 0, charOffset: Int = 0, pct: Double = 0.5) = ProgressDto(
        chapterIdx = chapterIdx,
        pageIdx = 0,
        blockIdx = blockIdx,
        charOffset = charOffset,
        pct = pct,
    )

    @Test
    fun isPdfMatchesFormatCaseInsensitively() {
        assertTrue(PdfViewSupport.isPdf(pdfWork(10)))
        assertTrue(pdfWork(10).isPdf)
        assertTrue(PdfViewSupport.isPdf(WorkSummaryDto(id = "x", format = "PDF")))
        assertTrue(PdfViewSupport.isPdf(WorkSummaryDto(id = "x", format = "Pdf")))
        assertFalse(PdfViewSupport.isPdf(textWork()))
        assertFalse(PdfViewSupport.isPdf(WorkSummaryDto(id = "x", format = "epub")))
        assertFalse(PdfViewSupport.isPdf(WorkSummaryDto(id = "x", format = "")))
        assertFalse(textWork().isPdf)
    }

    @Test
    fun syntheticChapterCountMatchesCeilPagesOver15() {
        assertEquals(1, PdfViewSupport.syntheticChapterCount(0))
        assertEquals(1, PdfViewSupport.syntheticChapterCount(-5))
        assertEquals(1, PdfViewSupport.syntheticChapterCount(1))
        assertEquals(1, PdfViewSupport.syntheticChapterCount(14))
        assertEquals(1, PdfViewSupport.syntheticChapterCount(15))
        assertEquals(2, PdfViewSupport.syntheticChapterCount(16))
        assertEquals(2, PdfViewSupport.syntheticChapterCount(30))
        assertEquals(3, PdfViewSupport.syntheticChapterCount(31))
        assertEquals(7, PdfViewSupport.syntheticChapterCount(100))
        assertEquals(7, PdfViewSupport.syntheticChapterCount(105))
        assertEquals(8, PdfViewSupport.syntheticChapterCount(106))
        assertEquals(67, PdfViewSupport.syntheticChapterCount(999))
    }

    @Test
    fun syntheticChaptersUsePagesXToYtitlesAndWordWeights() {
        val thirty = PdfViewSupport.syntheticChapters(30)
        assertEquals(2, thirty.size)
        assertEquals(1, thirty[0].idx)
        assertEquals("Pages 1–15", thirty[0].title)
        assertEquals(2, thirty[1].idx)
        assertEquals("Pages 16–30", thirty[1].title)
        assertTrue(thirty.all { it.wordCount == PdfViewSupport.SYNTHETIC_WORD_COUNT })

        // Last group is partially filled.
        val thirtyOne = PdfViewSupport.syntheticChapters(31)
        assertEquals(listOf("Pages 1–15", "Pages 16–30", "Pages 31–31"), thirtyOne.map { it.title })

        // Degenerate page counts still produce one navigable chapter (matches Web's Math.max(1, ...)).
        assertEquals(listOf("Pages 1–1"), PdfViewSupport.syntheticChapters(0).map { it.title })
        assertEquals(listOf("Pages 1–1"), PdfViewSupport.syntheticChapters(1).map { it.title })

        // Page count 100: 7 groups, last covers 91–100.
        val hundred = PdfViewSupport.syntheticChapters(100)
        assertEquals(7, hundred.size)
        assertEquals("Pages 91–100", hundred.last().title)
        assertEquals((1..7).toList(), hundred.map { it.idx })
    }

    @Test
    fun chaptersForUsesRealChaptersWhenPresentElseSynthesizesOnlyForPdf() {
        val real = listOf(ChapterSummaryDto(idx = 1, title = "Ch 1", wordCount = 10))
        assertEquals(PdfViewSupport.syntheticChapters(30), PdfViewSupport.chaptersFor(pdfWork(30)))
        assertEquals(real, PdfViewSupport.chaptersFor(pdfWork(30, chapters = real, chapterCount = 1)))
        assertTrue(PdfViewSupport.chaptersFor(textWork()).isEmpty())
        assertEquals(real, PdfViewSupport.chaptersFor(textWork(chapters = real, chapterCount = 1)))
    }

    @Test
    fun chapterCountForHandlesPdfSynthesisAndLegacyRules() {
        assertEquals(7, PdfViewSupport.chapterCountFor(pdfWork(100)))
        // PDF with explicit chapters keeps the existing max(chapter_count, chapters.size, 1) rule.
        val twoChapters = listOf(ChapterSummaryDto(idx = 1), ChapterSummaryDto(idx = 2))
        assertEquals(2, PdfViewSupport.chapterCountFor(pdfWork(100, chapters = twoChapters)))
        assertEquals(3, PdfViewSupport.chapterCountFor(pdfWork(100, chapters = twoChapters, chapterCount = 3)))
        // Non-PDF works keep the existing rule (no synthesis).
        assertEquals(5, PdfViewSupport.chapterCountFor(textWork(chapterCount = 5)))
        assertEquals(3, PdfViewSupport.chapterCountFor(textWork(chapters = twoChapters, chapterCount = 3)))
        assertEquals(1, PdfViewSupport.chapterCountFor(textWork()))
    }

    @Test
    fun pageToChapterMappingCoversEveryPageWithFifteenPageGroups() {
        val pages = 100
        assertEquals(1, PdfViewSupport.chapterForPage(0, pages))
        assertEquals(1, PdfViewSupport.chapterForPage(14, pages))
        assertEquals(2, PdfViewSupport.chapterForPage(15, pages))
        assertEquals(2, PdfViewSupport.chapterForPage(29, pages))
        assertEquals(3, PdfViewSupport.chapterForPage(30, pages))
        assertEquals(7, PdfViewSupport.chapterForPage(90, pages))
        assertEquals(7, PdfViewSupport.chapterForPage(99, pages))
        // Clamping for out-of-range / degenerate inputs.
        assertEquals(1, PdfViewSupport.chapterForPage(-5, pages))
        assertEquals(7, PdfViewSupport.chapterForPage(999, pages))
        assertEquals(1, PdfViewSupport.chapterForPage(5, 0))

        assertEquals(0, PdfViewSupport.firstPageForChapter(1, pages))
        assertEquals(15, PdfViewSupport.firstPageForChapter(2, pages))
        assertEquals(90, PdfViewSupport.firstPageForChapter(7, pages))
        // Chapter beyond the page count clamps to the last page.
        assertEquals(99, PdfViewSupport.firstPageForChapter(8, pages))
        assertEquals(0, PdfViewSupport.firstPageForChapter(0, pages))
        assertEquals(0, PdfViewSupport.firstPageForChapter(1, 0))

        // Every page maps into its chapter's 15-page window and the inverse round-trips.
        for (page in 0 until pages) {
            val chapter = PdfViewSupport.chapterForPage(page, pages)
            val first = PdfViewSupport.firstPageForChapter(chapter, pages)
            assertTrue("page $page in chapter $chapter", page in first until (first + 15))
            assertEquals(chapter, PdfViewSupport.chapterForPage(first, pages))
        }
    }

    @Test
    fun initialPageForResumesPagesFromEitherViewProgress() {
        // No progress -> first page.
        assertEquals(0, PdfViewSupport.initialPageFor(pdfWork(100)))
        // Pages-view progress stores the real page.
        assertEquals(30, PdfViewSupport.initialPageFor(pdfWork(100, progress = pageProgress(30))))
        assertEquals(0, PdfViewSupport.initialPageFor(pdfWork(100, progress = pageProgress(0))))
        // Out-of-range page clamps to the last page.
        assertEquals(99, PdfViewSupport.initialPageFor(pdfWork(100, progress = pageProgress(500))))
        // Text-view progress stores chapter_idx > 1 and page_idx = 0 -> first page of that group.
        assertEquals(15, PdfViewSupport.initialPageFor(pdfWork(100, progress = textProgress(2))))
        assertEquals(90, PdfViewSupport.initialPageFor(pdfWork(100, progress = textProgress(7))))
        // Text chapter 1 starts at page 0.
        assertEquals(0, PdfViewSupport.initialPageFor(pdfWork(100, progress = textProgress(1))))
        // Non-PDF fixed-page works keep using the stored page index.
        val manga = WorkSummaryDto(id = "m", format = "cbz", renderPipeline = "pages", mediaType = "manga", pageCount = 40, progress = pageProgress(5))
        assertEquals(5, PdfViewSupport.initialPageFor(manga))
        // A text-view chapter beyond the page count clamps to the last page.
        assertEquals(99, PdfViewSupport.initialPageFor(pdfWork(100, progress = textProgress(99))))
    }

    @Test
    fun initialChapterForResumesTextFromEitherViewProgress() {
        // No progress -> chapter 1.
        assertEquals(1, PdfViewSupport.initialChapterFor(pdfWork(100)))
        // Text-view progress stores the synthetic chapter directly.
        assertEquals(2, PdfViewSupport.initialChapterFor(pdfWork(100, progress = textProgress(2))))
        assertEquals(7, PdfViewSupport.initialChapterFor(pdfWork(100, progress = textProgress(7))))
        assertEquals(1, PdfViewSupport.initialChapterFor(pdfWork(100, progress = textProgress(1))))
        // Out-of-range chapter clamps to the last synthetic chapter.
        assertEquals(7, PdfViewSupport.initialChapterFor(pdfWork(100, progress = textProgress(99))))
        // Pages-view progress stores chapter_idx = 1 + the real page -> map the page to its group.
        assertEquals(1, PdfViewSupport.initialChapterFor(pdfWork(100, progress = pageProgress(0))))
        assertEquals(1, PdfViewSupport.initialChapterFor(pdfWork(100, progress = pageProgress(14))))
        assertEquals(2, PdfViewSupport.initialChapterFor(pdfWork(100, progress = pageProgress(15))))
        assertEquals(3, PdfViewSupport.initialChapterFor(pdfWork(100, progress = pageProgress(30))))
        assertEquals(7, PdfViewSupport.initialChapterFor(pdfWork(100, progress = pageProgress(99))))
        // Real chapters on a PDF clamp the mapped chapter to the actual chapter count.
        val twoChapters = listOf(ChapterSummaryDto(idx = 1), ChapterSummaryDto(idx = 2))
        assertEquals(2, PdfViewSupport.initialChapterFor(pdfWork(100, chapters = twoChapters, progress = pageProgress(30))))
        // Non-PDF works never map page_idx onto a chapter.
        val novel = textWork(chapterCount = 5, progress = textProgress(3))
        assertEquals(3, PdfViewSupport.initialChapterFor(novel))
        assertEquals(1, PdfViewSupport.initialChapterFor(textWork(chapterCount = 5, progress = pageProgress(30))))
    }

    @Test
    fun resumeMappingRoundTripsBetweenViews() {
        // Switching pages -> text -> pages keeps the reader inside the same 15-page group.
        val workWithPage = pdfWork(100, progress = pageProgress(32))
        val chapter = PdfViewSupport.initialChapterFor(workWithPage)
        assertEquals(3, chapter)
        val backToPage = PdfViewSupport.firstPageForChapter(chapter, 100)
        assertEquals(30, backToPage)
        assertEquals(chapter, PdfViewSupport.chapterForPage(backToPage, 100))
    }
}
