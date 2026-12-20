package dev.luthesca.mobile

import dev.luthesca.mobile.core.network.dto.BlockAnchorDto
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPage
import dev.luthesca.mobile.feature.reader.novel.layout.NovelPaginator
import dev.luthesca.mobile.feature.reader.novel.parser.ChapterHtmlParser
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class NovelReaderLogicTest {

    @Test
    fun parsesSanitizedChapterHtmlWithAnchorsAndResources() {
        val html = """
            <h2>Prologue</h2>
            <p>A <strong>bright</strong> and <em>quiet</em> morning.</p>
            <blockquote>Remember the lantern.</blockquote>
            <hr/>
            <p><img src="/api/v1/works/w1/resources/img/map.png" alt="Map"/></p>
        """.trimIndent()
        val anchors = listOf(
            BlockAnchorDto(0, 0),
            BlockAnchorDto(1, 20),
            BlockAnchorDto(2, 80),
            BlockAnchorDto(3, 120),
            BlockAnchorDto(4, 130),
        )
        val blocks = ChapterHtmlParser.parse(html, anchors, "http://192.168.1.5:8088")

        assertEquals(5, blocks.size)
        assertTrue(blocks[0] is NovelBlock.Heading)
        assertEquals("Prologue", (blocks[0] as NovelBlock.Heading).text.text)
        assertTrue(blocks[1] is NovelBlock.Paragraph)
        assertEquals("A bright and quiet morning.", (blocks[1] as NovelBlock.Paragraph).text.text)
        assertTrue((blocks[1] as NovelBlock.Paragraph).text.spanStyles.size >= 2)
        assertTrue(blocks[2] is NovelBlock.BlockQuote)
        assertTrue(blocks[3] is NovelBlock.HorizontalRule)
        val img = blocks[4] as NovelBlock.ImageBlock
        assertEquals("http://192.168.1.5:8088/api/v1/works/w1/resources/img/map.png", img.imageUrl)
        assertEquals(4, img.blockIdx)
    }

    @Test
    fun paginatorFindsNearestPageForAnchor() {
        val pages = listOf(
            NovelPage(0, emptyList(), startBlockIdx = 0, startCharOffset = 0, chapterFraction = 0.25),
            NovelPage(1, emptyList(), startBlockIdx = 3, startCharOffset = 0, chapterFraction = 0.50),
            NovelPage(2, emptyList(), startBlockIdx = 3, startCharOffset = 140, chapterFraction = 0.75),
            NovelPage(3, emptyList(), startBlockIdx = 6, startCharOffset = 0, chapterFraction = 1.00),
        )
        assertEquals(0, NovelPaginator.findPageForAnchor(pages, blockIdx = 1, charOffset = 0))
        assertEquals(1, NovelPaginator.findPageForAnchor(pages, blockIdx = 3, charOffset = 50))
        assertEquals(2, NovelPaginator.findPageForAnchor(pages, blockIdx = 3, charOffset = 200))
        assertEquals(3, NovelPaginator.findPageForAnchor(pages, blockIdx = 9, charOffset = 0))
    }
}
