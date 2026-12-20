package dev.luthesca.mobile.feature.reader.novel.parser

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
 * Preserves deterministic `block_idx` anchors so progress syncs cleanly with the web reader.
 */
object ChapterHtmlParser {
    private val WHITESPACE_REGEX = Regex("\\s+")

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
            if (clean.startsWith("http://") || clean.startsWith("https://")) return clean
            val base = baseUrl.trimEnd('/')
            return if (clean.startsWith("/")) "$base$clean" else "$base/$clean"
        }

        fun visitElement(el: Element) {
            val tag = el.tagName().lowercase()
            when (tag) {
                "h1", "h2", "h3", "h4", "h5", "h6" -> {
                    val level = tag.removePrefix("h").toIntOrNull() ?: 2
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Heading(claimBlockIdx(), level, text)
                    }
                }

                "p" -> {
                    val imgs = el.select("img")
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Paragraph(claimBlockIdx(), text)
                    }
                    imgs.forEach { img ->
                        val src = img.attr("src")
                        if (src.isNotBlank()) {
                            out += NovelBlock.ImageBlock(claimBlockIdx(), resolveUrl(src), img.attr("alt"))
                        }
                    }
                }

                "blockquote" -> {
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.BlockQuote(claimBlockIdx(), text)
                    }
                }

                "ul", "ol" -> {
                    val ordered = tag == "ol"
                    el.children().forEachIndexed { idx, li ->
                        if (li.tagName().equals("li", ignoreCase = true)) {
                            val text = buildInlineAnnotatedString(li)
                            if (text.text.isNotBlank()) {
                                val bullet = if (ordered) "${idx + 1}." else "•"
                                out += NovelBlock.ListItem(claimBlockIdx(), bullet, text)
                            }
                        }
                    }
                }

                "hr" -> out += NovelBlock.HorizontalRule(claimBlockIdx())

                "img" -> {
                    val src = el.attr("src")
                    if (src.isNotBlank()) {
                        out += NovelBlock.ImageBlock(claimBlockIdx(), resolveUrl(src), el.attr("alt"))
                    }
                }

                "div", "section", "article", "main", "header", "figure" -> {
                    val hasBlockChildren = el.children().any {
                        it.tagName().lowercase() in BLOCK_TAGS
                    }
                    if (hasBlockChildren) {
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
                        val text = buildInlineAnnotatedString(el)
                        if (text.text.isNotBlank()) {
                            out += NovelBlock.Paragraph(claimBlockIdx(), text)
                        }
                    }
                }

                else -> {
                    val text = buildInlineAnnotatedString(el)
                    if (text.text.isNotBlank()) {
                        out += NovelBlock.Paragraph(claimBlockIdx(), text)
                    }
                }
            }
        }

        body.childNodes().forEach { node ->
            when (node) {
                is Element -> visitElement(node)
                is TextNode -> {
                    val t = node.text().trim()
                    if (t.isNotEmpty()) {
                        out += NovelBlock.Paragraph(claimBlockIdx(), AnnotatedString(t))
                    }
                }
            }
        }

        return out
    }

    private fun buildInlineAnnotatedString(root: Element): AnnotatedString = buildAnnotatedString {
        fun walk(node: Node) {
            when (node) {
                is TextNode -> {
                    val normalized = node.text().replace(WHITESPACE_REGEX, " ")
                    append(normalized)
                }

                is Element -> {
                    val tag = node.tagName().lowercase()
                    when (tag) {
                        "br" -> append("\n")
                        "img" -> Unit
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
                            pushStyle(SpanStyle(fontSize = 0.72.em))
                            append("(")
                            node.childNodes().forEach(::walk)
                            append(")")
                            pop()
                        }

                        "rp" -> Unit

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
        "p", "div", "section", "article", "main", "header", "figure",
        "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "ul", "ol", "hr", "img",
    )
}
