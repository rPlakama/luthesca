package dev.luthesca.mobile.feature.reader.novel

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.automirrored.rounded.NavigateBefore
import androidx.compose.material.icons.automirrored.rounded.NavigateNext
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.PictureAsPdf
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.TextFields
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.luthesca.mobile.core.auth.NovelReaderPrefs
import dev.luthesca.mobile.core.network.dto.AnnotationDto
import dev.luthesca.mobile.core.network.dto.BookmarkDto
import java.util.Locale

/** Top HUD bar: solid M3 `surfaceContainer` (no translucent overlay), 48dp icon buttons. */
@Composable
internal fun NovelTopHud(
    state: NovelReaderUiState,
    onBack: () -> Unit,
    onTranslate: () -> Unit,
    onAddBookmark: () -> Unit,
    onOpenSearch: () -> Unit,
    onOpenDrawer: () -> Unit,
) {
    TopAppBar(
        title = {
            Column {
                Text(
                    text = state.workTitle.ifBlank { "Reader" },
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = state.chapterTitle,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        },
        navigationIcon = {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
            }
        },
        actions = {
            IconButton(onClick = onTranslate) {
                Icon(Icons.Rounded.Translate, contentDescription = "Translate chapter")
            }
            if (state.source == "local") {
                IconButton(onClick = onAddBookmark) {
                    Icon(Icons.Rounded.BookmarkAdd, contentDescription = "Bookmark this position")
                }
            }
            IconButton(onClick = onOpenSearch) {
                Icon(Icons.Rounded.Search, contentDescription = "Search in chapter")
            }
            IconButton(onClick = onOpenDrawer) {
                Icon(
                    Icons.AutoMirrored.Rounded.FormatListBulleted,
                    contentDescription = "Chapters, bookmarks and highlights",
                )
            }
        },
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainer,
            scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
        ),
        modifier = Modifier
            .displayCutoutPadding()
            .statusBarsPadding(),
    )
}

/**
 * Bottom HUD: solid M3 `surfaceContainer` with navigation-bar + display-cutout padding.
 * For PDF works read as reflowable text, an extra tonal row switches back to the fixed-page
 * reader at the first page of the current `Pages X–Y` group (PDF `pages` ↔ `text` toggle).
 */
@Composable
internal fun NovelBottomHud(
    state: NovelReaderUiState,
    prefs: NovelReaderPrefs,
    prevEnabled: Boolean,
    nextEnabled: Boolean,
    onPrev: () -> Unit,
    onNext: () -> Unit,
    onToggleLayout: () -> Unit,
    onOpenSettings: () -> Unit,
    onSwitchToFixedPages: (() -> Unit)? = null,
) {
    val isVertical = prefs.layoutMode == "SCROLL"
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        tonalElevation = 6.dp,
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .displayCutoutPadding(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            if (onSwitchToFixedPages != null) {
                FilledTonalButton(
                    onClick = onSwitchToFixedPages,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 12.dp, end = 12.dp, top = 8.dp),
                ) {
                    Icon(Icons.Rounded.PictureAsPdf, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text("Fixed pages")
                }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(enabled = prevEnabled, onClick = onPrev) {
                    Icon(Icons.AutoMirrored.Rounded.NavigateBefore, contentDescription = "Previous chapter")
                }
                Text(
                    text = "Ch. ${state.chapterIdx}/${state.chapters.size.coerceAtLeast(1)} • ${(state.chapterPct * 100).toInt()}%",
                    style = MaterialTheme.typography.labelLarge,
                )
                Row {
                    IconButton(onClick = onToggleLayout) {
                        Icon(
                            imageVector = if (isVertical) Icons.Rounded.SwapVert else Icons.Rounded.SwapHoriz,
                            contentDescription = if (isVertical) {
                                "Vertical reading (tap for Horizontal)"
                            } else {
                                "Horizontal reading (tap for Vertical)"
                            },
                        )
                    }
                    IconButton(onClick = onOpenSettings) {
                        Icon(Icons.Rounded.TextFields, contentDescription = "Typography and theme")
                    }
                    IconButton(enabled = nextEnabled, onClick = onNext) {
                        Icon(Icons.AutoMirrored.Rounded.NavigateNext, contentDescription = "Next chapter")
                    }
                }
            }
        }
    }
}

/**
 * Drawer content: Chapters / in-reader Bookmarks / Highlights (annotations) tabs for local works;
 * AO3 keeps a chapters-only list. All lazy lists use stable keys + content types.
 */
@Composable
internal fun NovelChapterDrawerContent(
    state: NovelReaderUiState,
    drawerTab: Int,
    onSelectTab: (Int) -> Unit,
    onSelectChapter: (Int) -> Unit,
    onSelectBookmark: (BookmarkDto) -> Unit,
    onDeleteBookmark: (String) -> Unit,
    onJumpAnnotation: (AnnotationDto) -> Unit,
    onEditAnnotation: (String) -> Unit,
    onDeleteAnnotation: (String) -> Unit,
    slotColors: List<Color>,
) {
    if (state.source == "local") {
        PrimaryTabRow(selectedTabIndex = drawerTab.coerceIn(0, 2)) {
            Tab(selected = drawerTab == 0, onClick = { onSelectTab(0) }, text = { Text("Chapters") })
            Tab(selected = drawerTab == 1, onClick = { onSelectTab(1) }, text = { Text("Bookmarks") })
            Tab(selected = drawerTab == 2, onClick = { onSelectTab(2) }, text = { Text("Highlights") })
        }
    } else {
        Text(
            text = "Chapters (${state.chapters.size})",
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.padding(16.dp),
        )
        HorizontalDivider()
    }

    when {
        state.source == "ao3" || drawerTab == 0 -> LazyColumn {
            items(
                items = state.chapters,
                key = { it.idx },
                contentType = { "chapter" },
            ) { ch ->
                val selected = ch.idx == state.chapterIdx
                ListItem(
                    headlineContent = {
                        Text(
                            text = ch.displayTitle,
                            fontWeight = if (selected) androidx.compose.ui.text.font.FontWeight.Bold else androidx.compose.ui.text.font.FontWeight.Normal,
                            color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                        )
                    },
                    modifier = Modifier.clickable(role = Role.Button) { onSelectChapter(ch.idx) },
                )
                HorizontalDivider()
            }
        }

        drawerTab == 1 -> {
            if (state.bookmarks.isEmpty()) {
                Box(Modifier.padding(24.dp)) {
                    Text("No in-reader bookmarks yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            } else {
                LazyColumn {
                    items(
                        items = state.bookmarks,
                        key = { it.id },
                        contentType = { "bookmark" },
                    ) { bm ->
                        ListItem(
                            headlineContent = { Text(bm.label ?: "Chapter ${bm.chapterIdx}") },
                            supportingContent = { Text("Chapter ${bm.chapterIdx} • Block ${bm.blockIdx}") },
                            trailingContent = {
                                IconButton(onClick = { onDeleteBookmark(bm.id) }) {
                                    Icon(Icons.Rounded.Delete, contentDescription = "Delete bookmark")
                                }
                            },
                            modifier = Modifier.clickable(role = Role.Button) { onSelectBookmark(bm) },
                        )
                        HorizontalDivider()
                    }
                }
            }
        }

        else -> {
            if (state.annotations.isEmpty()) {
                Box(Modifier.padding(24.dp)) {
                    Text(
                        text = "No highlights yet. Long-press a paragraph in the reader to highlight it and add a note.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else {
                LazyColumn {
                    items(
                        items = state.annotations,
                        key = { it.id },
                        contentType = { "annotation" },
                    ) { ann ->
                        ListItem(
                            leadingContent = {
                                Box(
                                    Modifier
                                        .size(12.dp)
                                        .background(
                                            slotColors.getOrElse(ann.colorSlot) { MaterialTheme.colorScheme.primary },
                                            CircleShape,
                                        )
                                        .semantics {
                                            contentDescription = "Highlight color ${ann.colorSlot + 1}"
                                        },
                                )
                            },
                            headlineContent = {
                                Text(
                                    text = ann.selectedText.ifBlank { "Highlight" },
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            },
                            supportingContent = {
                                Column {
                                    if (ann.noteMd.isNotBlank()) {
                                        Text(ann.noteMd, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    }
                                    Text("Chapter ${ann.chapterIdx}")
                                }
                            },
                            trailingContent = {
                                Row {
                                    IconButton(onClick = { onEditAnnotation(ann.id) }) {
                                        Icon(Icons.Rounded.Edit, contentDescription = "Edit highlight")
                                    }
                                    IconButton(onClick = { onDeleteAnnotation(ann.id) }) {
                                        Icon(Icons.Rounded.Delete, contentDescription = "Delete highlight")
                                    }
                                }
                            },
                            modifier = Modifier.clickable(role = Role.Button) { onJumpAnnotation(ann) },
                        )
                        HorizontalDivider()
                    }
                }
            }
        }
    }
}

/** Bottom-anchored in-chapter find bar; lifts above the IME via `imePadding()`. */
@Composable
internal fun NovelSearchBar(
    query: String,
    matchCount: Int,
    activeMatchPosition: Int,
    onQueryChange: (String) -> Unit,
    onNext: () -> Unit,
    onPrevious: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        tonalElevation = 3.dp,
        shape = RoundedCornerShape(28.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            OutlinedTextField(
                value = query,
                onValueChange = onQueryChange,
                singleLine = true,
                placeholder = { Text("Search in chapter") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { onNext() }),
                modifier = Modifier.weight(1f),
            )
            if (query.isNotBlank()) {
                Text(
                    text = if (matchCount == 0) "0/0" else "$activeMatchPosition/$matchCount",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
            IconButton(onClick = onPrevious, enabled = matchCount > 0) {
                Icon(Icons.Rounded.KeyboardArrowUp, contentDescription = "Previous match")
            }
            IconButton(onClick = onNext, enabled = matchCount > 0) {
                Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = "Next match")
            }
            IconButton(onClick = onClose) {
                Icon(Icons.Rounded.Close, contentDescription = "Close search")
            }
        }
    }
}

/**
 * Create / edit highlight sheet.
 * - Create: read-only [BasicTextField] exposes the block text with native selection handles so the
 *   exact `start_offset`/`end_offset` + `selected_text` can be captured (server offsets are char
 *   offsets within the block text), plus note and M3-role color slot.
 * - Edit: the server PATCH only updates `note_md`/`color_slot`, so the selected passage is shown
 *   read-only and only note/color are editable; delete is available here and in the drawer.
 */
@Composable
internal fun NovelAnnotationEditorSheet(
    editor: NovelAnnotationEditorState,
    slotColors: List<Color>,
    bodyStyle: TextStyle,
    onDismiss: () -> Unit,
    onSave: (NovelAnnotationDraft) -> Unit,
    onDelete: (() -> Unit)?,
) {
    val scheme = MaterialTheme.colorScheme
    val sourceText = editor.sourceText
    var selection by remember(editor.annotationId, editor.startBlock, sourceText) {
        mutableStateOf(TextRange(0, sourceText?.length ?: 0))
    }
    var noteMd by remember(editor.annotationId, editor.startBlock, editor.selectedText) {
        mutableStateOf(editor.noteMd)
    }
    var colorSlot by remember(editor.annotationId, editor.startBlock) {
        mutableStateOf(editor.colorSlot.coerceIn(0, NOVEL_ANNOTATION_COLOR_SLOTS - 1))
    }
    val draft = remember(sourceText, selection, noteMd, colorSlot) {
        sourceText?.let { buildAnnotationDraft(it, selection.start, selection.end, noteMd, colorSlot) }
    }
    val canSubmit = !editor.isSaving && if (editor.isEditing) true else draft != null

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = if (editor.isEditing) "Edit highlight" else "New highlight",
                style = MaterialTheme.typography.titleLarge,
            )

            if (sourceText != null && editor.adjustable) {
                Text(
                    text = "Drag the selection handles to choose the passage to highlight.",
                    style = MaterialTheme.typography.bodySmall,
                    color = scheme.onSurfaceVariant,
                )
                Surface(
                    color = scheme.surfaceContainerHigh,
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    BasicTextField(
                        value = TextFieldValue(text = sourceText, selection = selection),
                        onValueChange = { value ->
                            val len = sourceText.length
                            selection = TextRange(
                                value.selection.start.coerceIn(0, len),
                                value.selection.end.coerceIn(0, len),
                            )
                        },
                        readOnly = true,
                        textStyle = bodyStyle.copy(color = scheme.onSurface),
                        cursorBrush = SolidColor(Color.Transparent),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                    )
                }
                Text(
                    text = if (draft == null) "Select some text to highlight" else "Selected: ${draft.selectedText.length} characters",
                    style = MaterialTheme.typography.labelMedium,
                    color = if (draft == null) scheme.error else scheme.onSurfaceVariant,
                )
            } else {
                Surface(
                    color = scheme.surfaceContainerHigh,
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = editor.selectedText,
                        style = bodyStyle.copy(color = scheme.onSurface),
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }

            Text("Highlight color", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                for (slot in 0 until NOVEL_ANNOTATION_COLOR_SLOTS) {
                    FilterChip(
                        selected = colorSlot == slot,
                        onClick = { colorSlot = slot },
                        label = { Text("Color ${slot + 1}") },
                        leadingIcon = {
                            Box(
                                Modifier
                                    .size(14.dp)
                                    .background(slotColors.getOrElse(slot) { scheme.primary }, CircleShape),
                            )
                        },
                    )
                }
            }

            OutlinedTextField(
                value = noteMd,
                onValueChange = { noteMd = it },
                label = { Text("Note (optional)") },
                minLines = 2,
                maxLines = 5,
                modifier = Modifier.fillMaxWidth(),
            )

            editor.error?.let { message ->
                Text(
                    text = message,
                    color = scheme.error,
                    style = MaterialTheme.typography.bodySmall,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (onDelete != null) {
                    OutlinedButton(onClick = onDelete, enabled = !editor.isSaving) {
                        Icon(Icons.Rounded.Delete, contentDescription = null)
                        Spacer(Modifier.width(8.dp))
                        Text("Delete")
                    }
                }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = onDismiss, enabled = !editor.isSaving) {
                    Text("Cancel")
                }
                Button(
                    onClick = {
                        if (editor.isEditing) {
                            onSave(
                                NovelAnnotationDraft(
                                    startOffset = editor.startOffset,
                                    endOffset = editor.endOffset,
                                    selectedText = editor.selectedText,
                                    noteMd = noteMd.trim(),
                                    colorSlot = colorSlot,
                                ),
                            )
                        } else {
                            draft?.let(onSave)
                        }
                    },
                    enabled = canSubmit,
                ) {
                    Text(if (editor.isSaving) "Saving…" else "Save")
                }
            }
        }
    }
}

@Composable
internal fun NovelSettingsSheet(
    prefs: NovelReaderPrefs,
    showOriginal: Boolean,
    onSetShowOriginal: (Boolean) -> Unit,
    onTranslateChapter: () -> Unit,
    onDismiss: () -> Unit,
    onUpdate: ((NovelReaderPrefs) -> NovelReaderPrefs) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .displayCutoutPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Novel Reader Settings", style = MaterialTheme.typography.titleLarge)

            Text("Translation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = !showOriginal,
                    onClick = { onSetShowOriginal(false) },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text("Translated") }
                SegmentedButton(
                    selected = showOriginal,
                    onClick = { onSetShowOriginal(true) },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text("Original") }
            }
            OutlinedButton(
                onClick = onTranslateChapter,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Rounded.Translate, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text("Translate this chapter")
            }

            Text("Reading Orientation", style = MaterialTheme.typography.labelLarge)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                listOf("PAGINATED" to "Horizontal", "SCROLL" to "Vertical").forEachIndexed { idx, (id, label) ->
                    SegmentedButton(
                        selected = prefs.layoutMode == id,
                        onClick = { onUpdate { it.copy(layoutMode = id) } },
                        shape = SegmentedButtonDefaults.itemShape(idx, 2),
                    ) { Text(label) }
                }
            }

            Text("Theme", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                NOVEL_THEME_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.theme == id || (id == "DEEP_SLATE" && prefs.theme == "DARK"),
                        onClick = { onUpdate { it.copy(theme = id) } },
                        label = { Text(label) },
                    )
                }
            }

            Text("Font Family", style = MaterialTheme.typography.labelLarge)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                NOVEL_FONT_OPTIONS.forEach { (id, label) ->
                    FilterChip(
                        selected = prefs.fontFamily == id,
                        onClick = { onUpdate { it.copy(fontFamily = id) } },
                        label = { Text(label) },
                    )
                }
            }

            var fontSizeDraft by remember(prefs.fontSizeSp) { mutableStateOf(prefs.fontSizeSp) }
            Text("Font Size (${fontSizeDraft.toInt()} sp)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = fontSizeDraft,
                onValueChange = { fontSizeDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(fontSizeSp = fontSizeDraft) } },
                valueRange = 13f..28f,
            )

            var lineHeightDraft by remember(prefs.lineHeightMultiplier) { mutableStateOf(prefs.lineHeightMultiplier) }
            Text(
                text = "Line Height (${String.format(Locale.ROOT, "%.2f", lineHeightDraft)}x)",
                style = MaterialTheme.typography.labelLarge,
            )
            Slider(
                value = lineHeightDraft,
                onValueChange = { lineHeightDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(lineHeightMultiplier = lineHeightDraft) } },
                valueRange = 1.2f..2.2f,
            )

            var marginDraft by remember(prefs.horizontalMarginDp) { mutableStateOf(prefs.horizontalMarginDp) }
            Text("Margins (${marginDraft.toInt()} dp)", style = MaterialTheme.typography.labelLarge)
            Slider(
                value = marginDraft,
                onValueChange = { marginDraft = it },
                onValueChangeFinished = { onUpdate { it.copy(horizontalMarginDp = marginDraft) } },
                valueRange = 8f..40f,
            )

            ListItem(
                headlineContent = { Text("Justify text") },
                trailingContent = {
                    Switch(checked = prefs.justifyText, onCheckedChange = { v -> onUpdate { it.copy(justifyText = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Volume key page turns") },
                trailingContent = {
                    Switch(checked = prefs.volumeKeysEnabled, onCheckedChange = { v -> onUpdate { it.copy(volumeKeysEnabled = v) } })
                },
            )
            ListItem(
                headlineContent = { Text("Keep screen on") },
                trailingContent = {
                    Switch(checked = prefs.keepScreenOn, onCheckedChange = { v -> onUpdate { it.copy(keepScreenOn = v) } })
                },
            )
        }
    }
}

internal val NOVEL_THEME_OPTIONS = listOf(
    "MATERIAL_YOU" to "Material You",
    "WARM_PAPER" to "Warm Paper",
    "SEPIA" to "Sepia",
    "SOFT_SAGE" to "Soft Sage",
    "DEEP_SLATE" to "Deep Slate",
    "OLED" to "OLED Black",
)

internal val NOVEL_FONT_OPTIONS = listOf(
    "SERIF" to "Serif",
    "SANS" to "Sans",
    "MONO" to "Mono",
    "SYSTEM" to "System",
)
