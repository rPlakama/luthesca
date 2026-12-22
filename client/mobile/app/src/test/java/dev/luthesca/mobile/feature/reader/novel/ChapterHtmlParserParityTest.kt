package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextDecoration
import dev.luthesca.mobile.core.network.dto.BlockAnchorDto
import dev.luthesca.mobile.feature.reader.novel.parser.ChapterHtmlParser
import dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Parity tests for the JVM `ChapterHtmlParser` fallback against `client/mobile/rust-core/src/parser.rs`
 * (`parse_chapter_html`): `<pre>`, `<table>`, `<svg><image>`, `data:` URLs, `<figcaption>`, ordered
 * list numbering, whitespace normalization and skipped script/style content.
 */
class ChapterHtmlParserParityTest {

    private val baseUrl = "http://192.168.1.5:8088"

    @Test
    fun preBlockBecomesMonospaceParagraphPreservingWhitespace() {
        val blocks = ChapterHtmlParser.parse("<pre>line 1\n  line 2\n</pre>", emptyList(), baseUrl)
        assertEquals(1, blocks.size)
        val para = blocks[0] as NovelBlock.Paragraph
        assertEquals("line 1\n  line 2", para.text.text)
        assertTrue(para.text.spanStyles.any { it.item.fontFamily == FontFamily.Monospace })
    }

    @Test
    fun tableRowsBecomeASingleInlineParagraphLikeRustParser() {
        // Verified against rust-core `parse_chapter_html`: the HTML5 tree builder wraps rows in
        // `<tbody>`, which is not a block tag, so both parsers inline the table into one paragraph.
        val html = """
            <table>
              <tbody>
                <tr><td>Alpha</td><td>Beta</td></tr>
                <tr><td>Gamma</td><td>Delta</td></tr>
              </tbody>
            </table>
        """.trimIndent()
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(1, blocks.size)
        assertEquals("AlphaBeta GammaDelta", (blocks[0] as NovelBlock.Paragraph).text.text)

        // Direct `<tr>` children (Jsoup keeps them; html5ever inserts `<tbody>`): same inline result.
        val compact = ChapterHtmlParser.parse(
            "<table><tr><td>Alpha</td><td>Beta</td></tr><tr><td>Gamma</td><td>Delta</td></tr></table>",
            emptyList(),
            baseUrl,
        )
        assertEquals(1, compact.size)
        assertEquals("AlphaBetaGammaDelta", (compact[0] as NovelBlock.Paragraph).text.text)
    }

    @Test
    fun tableCellParagraphsInlineLikeRustParserAndKeepIndexOrder() {
        val blocks = ChapterHtmlParser.parse(
            "<table><tbody><tr><td><p>one</p></td><td><p>two</p></td></tr></tbody></table>",
            emptyList(),
            baseUrl,
        )
        assertEquals(1, blocks.size)
        assertEquals("onetwo", (blocks[0] as NovelBlock.Paragraph).text.text)
    }

    @Test
    fun svgImageAndXlinkImageBecomeImageBlocksWithResolvedUrls() {
        // Rust parser reads `<image href>` (and `<img>` inside svg); the JVM fallback additionally
        // accepts legacy SVG `xlink:href` (documented strict superset), which EPub2-era SVGs use.
        val html = """
            <svg viewBox="0 0 10 10">
              <image href="/api/v1/works/w1/resources/img/a.png"/>
              <image xlink:href="data:image/png;base64,AAAA"/>
            </svg>
        """.trimIndent()
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(2, blocks.size)
        val first = blocks[0] as NovelBlock.ImageBlock
        val second = blocks[1] as NovelBlock.ImageBlock
        assertEquals("$baseUrl/api/v1/works/w1/resources/img/a.png", first.imageUrl)
        assertEquals("data:image/png;base64,AAAA", second.imageUrl)
    }

    @Test
    fun dataUrlImagesPassThroughUnchanged() {
        val html = """<p><img src="data:image/gif;base64,R0lGOD" alt="pixel"/></p>"""
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(1, blocks.size)
        val img = blocks[0] as NovelBlock.ImageBlock
        assertEquals("data:image/gif;base64,R0lGOD", img.imageUrl)
        assertEquals("pixel", img.alt)
    }

    @Test
    fun figcaptionBecomesParagraphAfterFigureImage() {
        val html = """<figure><img src="/c.png" alt="cover"/><figcaption>Caption text</figcaption></figure>"""
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(2, blocks.size)
        assertEquals("$baseUrl/c.png", (blocks[0] as NovelBlock.ImageBlock).imageUrl)
        assertEquals("Caption text", (blocks[1] as NovelBlock.Paragraph).text.text)
    }

    @Test
    fun orderedListNumberingSkipsBlankItemsLikeRustParser() {
        val html = """<ol><li>One</li><li>   </li><li>Two</li></ol>"""
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(2, blocks.size)
        assertEquals("1.", (blocks[0] as NovelBlock.ListItem).bullet)
        assertEquals("One", (blocks[0] as NovelBlock.ListItem).text.text)
        assertEquals("2.", (blocks[1] as NovelBlock.ListItem).bullet)
        assertEquals("Two", (blocks[1] as NovelBlock.ListItem).text.text)

        val unordered = ChapterHtmlParser.parse("<ul><li>A</li><li>B</li></ul>", emptyList(), baseUrl)
        assertEquals(listOf("•", "•"), unordered.map { (it as NovelBlock.ListItem).bullet })
    }

    @Test
    fun whitespaceCollapsesAcrossInlineNodesAndTrimRebasesSpans() {
        val blocks = ChapterHtmlParser.parse(
            "<p>  Hello <em> world</em>  <strong>again</strong>  </p>",
            emptyList(),
            baseUrl,
        )
        assertEquals(1, blocks.size)
        val para = blocks[0] as NovelBlock.Paragraph
        assertEquals("Hello world again", para.text.text)
        assertTrue(para.text.spanStyles.any { it.item.fontStyle != null })
        assertTrue(para.text.spanStyles.any { it.item.fontWeight != null })
    }

    @Test
    fun brBecomesNewlineAndScriptStyleAreSkipped() {
        val html = """
            <p>line1<br/>line2</p>
            <script>alert('x')</script>
            <style>p { color: red }</style>
            <p>tail</p>
        """.trimIndent()
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(2, blocks.size)
        assertEquals("line1\nline2", (blocks[0] as NovelBlock.Paragraph).text.text)
        assertEquals("tail", (blocks[1] as NovelBlock.Paragraph).text.text)
    }

    @Test
    fun serverAnchorsDriveBlockIndices() {
        val anchors = listOf(BlockAnchorDto(10, 0), BlockAnchorDto(20, 15), BlockAnchorDto(30, 40))
        val blocks = ChapterHtmlParser.parse(
            "<h2>Title</h2><p>Body text</p><hr/>",
            anchors,
            baseUrl,
        )
        assertEquals(listOf(10, 20, 30), blocks.map { it.blockIdx })
        assertTrue(blocks[0] is NovelBlock.Heading)
        assertEquals(2, (blocks[0] as NovelBlock.Heading).level)
    }

    @Test
    fun inlineStylesComposeAndMatchRustParserOutput() {
        val html = "<p>A <strong>bold <em>both</em></strong> and <code>code</code> and <sup>2</sup> and <sub>3</sub> and <u>u</u> <s>s</s>.</p>"
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(1, blocks.size)
        val text = (blocks[0] as NovelBlock.Paragraph).text
        // Verified against rust-core `parse_chapter_html`: identical plain text.
        assertEquals("A bold both and code and 2 and 3 and u s.", text.text)
        val styles = text.spanStyles
        // Bold covers "bold both"; italic covers only "both".
        assertTrue(styles.any { it.item.fontWeight != null && it.start == 2 && it.end == 11 })
        assertTrue(styles.any { it.item.fontStyle != null && it.start == 7 && it.end == 11 })
        assertTrue(styles.any { it.item.fontFamily == FontFamily.Monospace && it.start == 16 && it.end == 20 })
        assertTrue(styles.any { it.item.textDecoration == TextDecoration.Underline })
        assertTrue(styles.any { it.item.textDecoration == TextDecoration.LineThrough })
        assertTrue(styles.any { it.item.baselineShift != null })
    }

    @Test
    fun rubyRtBecomesSubscriptParenthesizedGloss() {
        val blocks = ChapterHtmlParser.parse("<p><ruby>漢<rt>kan</rt></ruby></p>", emptyList(), baseUrl)
        assertEquals(1, blocks.size)
        val text = (blocks[0] as NovelBlock.Paragraph).text
        assertEquals("漢(kan)", text.text)
        assertTrue(text.spanStyles.any { it.item.baselineShift != null && it.start == 1 && it.end == 6 })
    }

    @Test
    fun paragraphWithInlineSvgKeepsTextAndCollectsSvgImageAfterIt() {
        val blocks = ChapterHtmlParser.parse(
            """<p>caption<svg><image href="/a.png"/></svg></p>""",
            emptyList(),
            baseUrl,
        )
        assertEquals(2, blocks.size)
        assertEquals("caption", (blocks[0] as NovelBlock.Paragraph).text.text)
        assertEquals("$baseUrl/a.png", (blocks[1] as NovelBlock.ImageBlock).imageUrl)
        assertEquals(1, blocks[1].blockIdx)
    }

    @Test
    fun blockContainerWithMixedInlineAndBlockChildrenMatchesRustTraversal() {
        // Verified against rust-core: direct text children of a block container are trimmed into
        // their own paragraphs around nested block children.
        val blocks = ChapterHtmlParser.parse("<div>outer <div>inner</div> tail</div>", emptyList(), baseUrl)
        assertEquals(listOf("outer", "inner", "tail"), blocks.map { (it as NovelBlock.Paragraph).text.text })
    }

    @Test
    fun linkTextInsideParagraphFlowsInlineAndNestedImagesAreCollected() {
        val html = """<p>Read <a href="/x">this</a> now <img src="rel/pic.png" alt="pic"/></p>"""
        val blocks = ChapterHtmlParser.parse(html, emptyList(), baseUrl)
        assertEquals(2, blocks.size)
        assertEquals("Read this now", (blocks[0] as NovelBlock.Paragraph).text.text)
        assertEquals("$baseUrl/rel/pic.png", (blocks[1] as NovelBlock.ImageBlock).imageUrl)
        assertEquals(1, blocks[1].blockIdx)
    }
}
