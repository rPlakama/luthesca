package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlin.math.max
import kotlin.math.min

/**
 * Reader-side projection of an account's highlight/annotation (`/api/v1/works/{id}/annotations`)
 * decoupled from the wire DTO so highlight math stays pure and unit-testable.
 *
 * `startBlock`/`endBlock` are [dev.luthesca.mobile.feature.reader.novel.parser.NovelBlock.blockIdx]
 * values; `startOffset`/`endOffset` are UTF-16 char offsets within the block's full text.
 */
@Immutable
data class NovelAnnotationRange(
    val id: String,
    val chapterIdx: Int,
    val startBlock: Int,
    val startOffset: Int,
    val endBlock: Int,
    val endOffset: Int,
    val selectedText: String,
    val noteMd: String,
    val colorSlot: Int,
)

/** A resolved highlight span within a single block's text. */
@Immutable
data class NovelBlockAnnotationSpan(
    val range: NovelAnnotationRange,
    val start: Int,
    val end: Int,
)

/**
 * Maps work-level annotations onto per-block highlight spans, supporting both single-block
 * highlights (the common case) and cross-block ranges (start block tail → middle blocks → end
 * block head), mirroring the Web reader's `rangeBetween(startNode, ann.start_offset, endNode, ...)`.
 */
object NovelAnnotationHighlighter {

    fun rangesForBlock(
        annotations: List<NovelAnnotationRange>,
        blockIdx: Int,
        blockTextLength: Int,
    ): List<NovelBlockAnnotationSpan> {
        if (annotations.isEmpty() || blockTextLength <= 0) return emptyList()
        val out = mutableListOf<NovelBlockAnnotationSpan>()
        for (ann in annotations) {
            if (ann.startBlock > ann.endBlock) continue
            val start: Int
            val end: Int
            when {
                ann.startBlock == ann.endBlock -> {
                    if (blockIdx != ann.startBlock) continue
                    start = ann.startOffset
                    end = ann.endOffset
                }

                blockIdx == ann.startBlock -> {
                    start = ann.startOffset
                    end = blockTextLength
                }

                blockIdx == ann.endBlock -> {
                    start = 0
                    end = ann.endOffset
                }

                blockIdx > ann.startBlock && blockIdx < ann.endBlock -> {
                    start = 0
                    end = blockTextLength
                }

                else -> continue
            }
            val clampedStart = start.coerceIn(0, blockTextLength)
            val clampedEnd = end.coerceIn(clampedStart, blockTextLength)
            if (clampedEnd > clampedStart) {
                out += NovelBlockAnnotationSpan(ann, clampedStart, clampedEnd)
            }
        }
        return out.sortedWith(compareBy({ it.start }, { it.end }))
    }

    /**
     * Overlays annotation highlight backgrounds onto [content] (a slice of the block starting at
     * [sliceOffsetInBlock]). Existing inline span styles (bold/italic/mono/…) are preserved.
     */
    fun apply(
        content: AnnotatedString,
        sliceOffsetInBlock: Int,
        spans: List<NovelBlockAnnotationSpan>,
        slotColors: List<Color>,
        fallbackColor: Color,
    ): AnnotatedString {
        if (spans.isEmpty()) return content
        val sliceStart = sliceOffsetInBlock
        val sliceEnd = sliceStart + content.length
        val visible = spans.filter { it.end > sliceStart && it.start < sliceEnd }
        if (visible.isEmpty()) return content
        return buildAnnotatedString {
            append(content)
            visible.forEach { span ->
                val start = max(span.start, sliceStart)
                val end = min(span.end, sliceEnd)
                if (end > start) {
                    val color = slotColors.getOrElse(span.range.colorSlot) { fallbackColor }
                    addStyle(SpanStyle(background = color), start - sliceStart, end - sliceStart)
                }
            }
        }
    }
}

/** Payload produced by the annotation editor sheet when the user saves. */
@Immutable
data class NovelAnnotationDraft(
    val startOffset: Int,
    val endOffset: Int,
    val selectedText: String,
    val noteMd: String,
    val colorSlot: Int,
)

/**
 * State for the create/edit highlight bottom sheet.
 * - Create mode: [annotationId] is null, [sourceText] holds the block's text so the sheet can show
 *   a selectable read-only field; offsets are chosen by the user's selection handles.
 * - Edit mode: [annotationId] is set; the server PATCH endpoint only accepts note/color updates, so
 *   [sourceText] is null and the existing [selectedText] is shown read-only.
 */
@Immutable
data class NovelAnnotationEditorState(
    val annotationId: String? = null,
    val chapterIdx: Int = 1,
    val startBlock: Int = 0,
    val endBlock: Int = 0,
    val startOffset: Int = 0,
    val endOffset: Int = 0,
    val sourceText: String? = null,
    val selectedText: String = "",
    val noteMd: String = "",
    val colorSlot: Int = 0,
    val isSaving: Boolean = false,
    val error: String? = null,
) {
    val isEditing: Boolean get() = annotationId != null
    val adjustable: Boolean get() = annotationId == null && !sourceText.isNullOrEmpty()
    val canSave: Boolean get() = !isSaving && (isEditing || adjustable)
}

/** Number of highlight color slots supported by the server (`color_slot` is clamped to `0..4`). */
const val NOVEL_ANNOTATION_COLOR_SLOTS = 5

/** Builds the create-mode editor state for a tapped text block. */
fun novelCreateAnnotationState(
    chapterIdx: Int,
    blockIdx: Int,
    blockText: String,
): NovelAnnotationEditorState = NovelAnnotationEditorState(
    annotationId = null,
    chapterIdx = chapterIdx,
    startBlock = blockIdx,
    endBlock = blockIdx,
    startOffset = 0,
    endOffset = blockText.length,
    sourceText = blockText,
    selectedText = blockText,
    noteMd = "",
    colorSlot = 0,
)

/** Builds the edit-mode editor state from an existing annotation. */
fun novelEditAnnotationState(range: NovelAnnotationRange): NovelAnnotationEditorState =
    NovelAnnotationEditorState(
        annotationId = range.id,
        chapterIdx = range.chapterIdx,
        startBlock = range.startBlock,
        endBlock = range.endBlock,
        startOffset = range.startOffset,
        endOffset = range.endOffset,
        sourceText = null,
        selectedText = range.selectedText,
        noteMd = range.noteMd,
        colorSlot = range.colorSlot.coerceIn(0, NOVEL_ANNOTATION_COLOR_SLOTS - 1),
    )

/**
 * Produces a normalized [NovelAnnotationDraft] from a raw selection in [sourceText]; returns null
 * when the selection is empty or only whitespace so the UI can keep the save button disabled.
 * Leading/trailing whitespace is trimmed by shrinking the offsets so the persisted offsets always
 * point at the exact stored `selected_text`.
 */
fun buildAnnotationDraft(
    sourceText: String,
    selectionStart: Int,
    selectionEnd: Int,
    noteMd: String,
    colorSlot: Int,
): NovelAnnotationDraft? {
    val low = min(selectionStart, selectionEnd).coerceIn(0, sourceText.length)
    val high = max(selectionStart, selectionEnd).coerceIn(0, sourceText.length)
    if (high <= low) return null
    var start = low
    var end = high
    while (start < end && sourceText[start].isWhitespace()) start++
    while (end > start && sourceText[end - 1].isWhitespace()) end--
    if (end <= start) return null
    return NovelAnnotationDraft(
        startOffset = start,
        endOffset = end,
        selectedText = sourceText.substring(start, end),
        noteMd = noteMd.trim(),
        colorSlot = colorSlot.coerceIn(0, NOVEL_ANNOTATION_COLOR_SLOTS - 1),
    )
}
