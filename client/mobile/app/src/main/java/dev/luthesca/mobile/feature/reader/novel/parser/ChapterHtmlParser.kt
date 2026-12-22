package dev.luthesca.mobile.feature.reader.novel.parser

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.em
import dev.luthesca.mobile.core.network.dto.BlockAnchorDto
import org.jsoup.Jsoup
import org.jsoup.nodes.Element
import org.jsoup.nodes.Node
import org.jsoup.nodes.TextNode

@Immutable
sealed interface NovelBlock {
    val blockIdx: Int

    data class Heading(
        override val blockIdx: Int,
        val level: Int,
        val text: AnnotatedString,
    ) : NovelBlock

    data class Paragraph(
        override val blockIdx: Int,
        val text: AnnotatedString,
    ) : NovelBlock

    data class BlockQuote(
        override val blockIdx: Int,
        val text: AnnotatedString,
    ) : NovelBlock

    data class ListItem(
        override val blockIdx: Int,
        val bullet: String,
        val text: AnnotatedString,
    ) : NovelBlock

    data class ImageBlock(
        override val blockIdx: Int,
        val imageUrl: String,
        val alt: String,
    ) : NovelBlock

    data class HorizontalRule(
        override val blockIdx: Int,
    ) : NovelBlock
}

/**
 * In-house HTML-to-Compose block parser for Luthesca's `ammonia`-sanitized chapter HTML.
 *
 * **Fallback contract:** this is the JVM fallback used only when the native Rust parser
 * (`client/mobile/rust-core/src/parser.rs`, `parse_chapter_html`) is unavailable or fails. It
 * mirrors the Rust parser's block decisions so the Web/Android/iOS reading anchors agree whichever
 * parser runs:
 * - Block tags: `p`, `div`, `section`, `article`, `main`, `header`, `footer`, `figure`,
 *   `figcaption`, `h1..h6`, `blockquote`, `ul`, `ol`, `pre`, `hr`, `img`, `table`, `tr`.
 * - `<pre>` → monospace paragraph preserving raw whitespace; `<table>` → inline paragraph like the
 *   Rust parser (rows are inlined; table cells are not separate blocks in either parser); `<svg>` →
 *   image blocks from descendant `<img src>` and `<image href>` (the fallback additionally accepts
 *   legacy `xlink:href`, a strict superset of the Rust parser's `href` lookup); `data:` URLs pass
 *   through untouched.
 * - Inline: `strong`/`b`, `em`/`i`/`cite`, `u`, `s`/`del`/`strike`, `code`/`kbd`/`tt`, `sup`,
 *   `sub`, `rt` (subscript ruby parens), `br`; `img`/`rp`/`script`/`style`/`svg` are skipped inline.
 * - Text nodes normalize runs of whitespace to a single space while tracking trailing whitespace
 *   across inline nodes; block text is trimmed at both ends with span offsets adjusted.
 * - Ordered-list numbering only increments for emitted items; descendant images are collected in
 *   document order after the block's text.
 * - Deterministic `block_idx` anchors come from the server's `blocks` anchor list so progress syncs
 *   with the Web reader.
 */
object ChapterHtmlParser {
    private const val SPACE = ' '

    fun parse(
        html: String,
        serverBlocks: List<BlockAnchorDto>,
        baseUrl: String,
    ): List<NovelBlock> {
        val doc = Jsoup.parseBodyFragment(html)
        val body = doc.body()
        val out = mutableListOf<NovelBlock>()
        var nextBlockIdx = 0

        fun claimBlockIdx(): Int {
            val anchor = serverBlocks.getOrNull(nextBlockIdx)?.blockIdx ?: nextBlockIdx
            nextBlockIdx++
            return anchor
        }

        fun resolveUrl(src: String): String {
            val clean = src.trim()
            if (clean.startsWith("http://") || clean.startsWith("https://") || clean.startsWith("data:")) {
                return clean
            }
            val base = baseUrl.trimEnd('/')
            return if (clean.startsWith("/")) "$base$clean" else "$base/$clean"
        }

        // Mirrors rust-core `collect_descendant_images`: <img src> and SVG <image href|xlink:href>.
        fun collectDescendantImages(el: Element, into: MutableList<Pair<String, String>>) {
            for (child in el.children()) {
                when (child.tagName().lowercase()) {
                    "img" -> {
                        val src = child.attr("src").trim()
                        if (src.isNotEmpty()) {
                            into += resolveUrl(src) to child.attr("alt")
                        }
                    }

                    "image" -> {
                        val href = child.attr("href").ifBlank { child.attr("xlink:href") }.trim()
                        if (href.isNotEmpty()) {
                            into += resolveUrl(href) to ""
                        }
                    }

                    else -> collectDescendantImages(child, into)
                }
            }
        }

        fun emitImages(images: List<Pair<String, String>>) {
            images.forEach { (url, alt) ->
                out += NovelBlock.ImageBlock(claimBlockIdx(), url, alt)
            }
        }

        fun emitBlockText(tag: String, el: Element) {
            when (tag) {
                "p", "figcaption" -> {
                    val images = mutableListOf<Pair<String, String>>()
                    collectDescendantImages(el, images)
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Paragraph(claimBlockIdx(), text)
                    }
                    emitImages(images)
                }

                "blockquote" -> {
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.BlockQuote(claimBlockIdx(), text)
                    }
                }

                "pre" -> {
                    // Raw whitespace is preserved (Jsoup `wholeText`), unlike inline normalization.
                    val raw = el.wholeText().trim()
                    if (raw.isNotEmpty()) {
                        out += NovelBlock.Paragraph(
                            claimBlockIdx(),
                            buildAnnotatedString {
                                pushStyle(SpanStyle(fontFamily = FontFamily.Monospace))
                                append(raw)
                                pop()
                            },
                        )
                    }
                }

                "svg" -> {
                    val images = mutableListOf<Pair<String, String>>()
                    collectDescendantImages(el, images)
                    emitImages(images)
                }

                "img" -> {
                    val src = el.attr("src").trim()
                    if (src.isNotEmpty()) {
                        out += NovelBlock.ImageBlock(claimBlockIdx(), resolveUrl(src), el.attr("alt"))
                    }
                }

                else -> {
                    // Generic inline container: text first, then descendant images in document order.
                    val images = mutableListOf<Pair<String, String>>()
                    collectDescendantImages(el, images)
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Paragraph(claimBlockIdx(), text)
                    }
                    emitImages(images)
                }
            }
        }

        fun visitElement(el: Element) {
            val tag = el.tagName().lowercase()
            when (tag) {
                "script", "style", "head", "meta", "link", "title" -> Unit

                "h1", "h2", "h3", "h4", "h5", "h6" -> {
                    val level = tag.removePrefix("h").toIntOrNull() ?: 2
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Heading(claimBlockIdx(), level, text)
                    }
                }

                "ul", "ol" -> {
                    val ordered = tag == "ol"
                    var itemNumber = 1
                    el.children().forEach { li ->
                        if (li.tagName().equals("li", ignoreCase = true)) {
                            val text = buildInlineAnnotatedString(li)
                            if (text.text.isNotBlank()) {
                                val bullet = if (ordered) "${itemNumber}." else "•"
                                itemNumber++
                                out += NovelBlock.ListItem(claimBlockIdx(), bullet, text)
                            }
                        }
                    }
                }

                "hr" -> out += NovelBlock.HorizontalRule(claimBlockIdx())

                // Exact container set of rust-core `parser.rs`; `<table>`/`<th>`/`<tfoot>`/
                // `<caption>` fall through to the generic inline arm. With the HTML5 tree builder
                // (html5ever and Jsoup alike) table rows live under `<tbody>`, which is not a
                // block tag, so the Rust parser renders tables as inline paragraphs; the fallback
                // matches that contract (see `ChapterHtmlParserParityTest`).
                "html", "body", "div", "section", "article", "main", "header", "footer",
                "figure", "tbody", "thead", "tr", "td",
                -> {
                    val hasBlockChildren = el.children().any { it.tagName().lowercase() in BLOCK_TAGS }
                    if (hasBlockChildren || tag == "html" || tag == "body") {
                        el.childNodes().forEach { child ->
                            when (child) {
                                is Element -> visitElement(child)
                                is TextNode -> {
                                    val t = child.text().trim()
                                    if (t.isNotEmpty()) {
                                        out += NovelBlock.Paragraph(claimBlockIdx(), AnnotatedString(t))
                                    }
                                }
                            }
                        }
                    } else {
                        emitBlockText(tag, el)
                    }
                }

                else -> emitBlockText(tag, el)
            }
        }

        body.childNodes().forEach { node ->
            when (node) {
                is Element -> visitElement(node)
                is TextNode -> {
                    val trimmed = node.text().trim()
                    if (trimmed.isNotEmpty()) {
                        trimmed.split("\n\n").forEach { para ->
                            val p = para.trim()
                            if (p.isNotEmpty()) {
                                out += NovelBlock.Paragraph(claimBlockIdx(), AnnotatedString(p))
                            }
                        }
                    }
                }
            }
        }

        return out
    }

    /**
     * Builds an [AnnotatedString] for the inline content of [root], matching the Rust parser's
     * `InlineBuilder`: whitespace runs collapse to a single space across text nodes, span styles
     * compose (e.g. bold+italic), and the result is trimmed with span offsets re-based.
     */
    private fun buildInlineAnnotatedString(root: Element): AnnotatedString = buildAnnotatedString {
        var prevWhitespace = false

        fun appendNormalized(raw: String) {
            if (raw.isEmpty()) return
            val chunk = StringBuilder(raw.length)
            var prev = prevWhitespace
            for (ch in raw) {
                if (ch.isWhitespace()) {
                    if (!prev) {
                        chunk.append(SPACE)
                        prev = true
                    }
                } else {
                    chunk.append(ch)
                    prev = false
                }
            }
            if (chunk.isNotEmpty()) {
                append(chunk.toString())
            }
            prevWhitespace = prev
        }

        fun appendRaw(text: String) {
            if (text.isEmpty()) return
            append(text)
            prevWhitespace = text.last().isWhitespace()
        }

        fun walk(node: Node) {
            when (node) {
                is TextNode -> appendNormalized(node.text())

                is Element -> {
                    val tag = node.tagName().lowercase()
                    when (tag) {
                        "br" -> appendRaw("\n")
                        "img", "rp", "script", "style", "svg" -> Unit

                        "strong", "b" -> {
                            pushStyle(SpanStyle(fontWeight = FontWeight.Bold))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "em", "i", "cite" -> {
                            pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "u" -> {
                            pushStyle(SpanStyle(textDecoration = TextDecoration.Underline))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "s", "del", "strike" -> {
                            pushStyle(SpanStyle(textDecoration = TextDecoration.LineThrough))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "code", "kbd", "tt" -> {
                            pushStyle(SpanStyle(fontFamily = FontFamily.Monospace))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "sup" -> {
                            pushStyle(SpanStyle(fontSize = 0.75.em, baselineShift = BaselineShift.Superscript))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "sub" -> {
                            pushStyle(SpanStyle(fontSize = 0.75.em, baselineShift = BaselineShift.Subscript))
                            node.childNodes().forEach(::walk)
                            pop()
                        }

                        "rt" -> {
                            // Ruby annotation: rendered as a small subscript parenthesized gloss,
                            // matching the Rust parser's sub-styled "(...)" wrapper.
                            pushStyle(SpanStyle(fontSize = 0.75.em, baselineShift = BaselineShift.Subscript))
                            appendRaw("(")
                            node.childNodes().forEach(::walk)
                            appendRaw(")")
                            pop()
                        }

                        else -> node.childNodes().forEach(::walk)
                    }
                }
            }
        }

        root.childNodes().forEach(::walk)
    }.let { built ->
        val trimmed = built.text.trim()
        if (trimmed.length == built.text.length) {
            built
        } else {
            val start = built.text.indexOfFirst { !it.isWhitespace() }.coerceAtLeast(0)
            val end = (built.text.indexOfLast { !it.isWhitespace() } + 1).coerceAtLeast(start)
            built.subSequence(start, end)
        }
    }

    private val BLOCK_TAGS = setOf(
        "p", "div", "section", "article", "main", "header", "footer", "figure", "figcaption",
        "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "ul", "ol", "pre", "hr", "img",
        "table", "tr",
    )
}
