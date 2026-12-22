package dev.luthesca.mobile.feature.ao3

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.Translate
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.luthesca.mobile.core.auth.AppUiPrefs
import dev.luthesca.mobile.core.network.dto.Ao3ChapterSummaryDto
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpandableDescription
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import dev.luthesca.mobile.ui.components.InlineErrorRow
import dev.luthesca.mobile.ui.components.ReadableWidthBox
import dev.luthesca.mobile.ui.components.TagChipRow
import dev.luthesca.mobile.ui.components.TranslatedReadSplitButton
import dev.luthesca.mobile.ui.theme.CoverThemedContent
import java.util.Locale

/**
 * AO3 work detail: metadata, read/continue actions, social actions (kudos, subscribe,
 * mark-for-later/read, bookmarks), machine translation trigger, comments, tags, and chapters.
 *
 * The summary and comment bodies are parsed off the main thread in [Ao3WorkDetailViewModel];
 * the UI only renders cached plain text. Destructive actions (bookmark removal, comment deletion,
 * AO3 sign-out) are confirmed via dialogs.
 */
@Composable
fun Ao3WorkDetailScreen(
    workId: String,
    onBack: () -> Unit,
    onOpenAo3Reader: (String, Int, Boolean) -> Unit,
    onBrowseAo3Tag: (String) -> Unit = {},
    viewModel: Ao3WorkDetailViewModel = hiltViewModel(),
    sessionViewModel: Ao3SessionViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val uiPrefs by viewModel.uiPrefsFlow.collectAsStateWithLifecycle(initialValue = AppUiPrefs())
    val sessionState by sessionViewModel.state.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }

    var showBookmarkDialog by remember { mutableStateOf(false) }
    var bookmarkDialogSeenVersion by remember { mutableIntStateOf(0) }
    var showRemoveBookmarkConfirm by remember { mutableStateOf(false) }
    var pendingCommentDelete by remember { mutableStateOf<Ao3CommentUi?>(null) }
    var showSessionDialog by remember { mutableStateOf(false) }
    var commentDraft by rememberSaveable(workId) { mutableStateOf("") }
    var commentDraftSeenVersion by remember { mutableIntStateOf(0) }
    var replyTarget by remember(workId) { mutableStateOf<Ao3CommentUi?>(null) }

    LaunchedEffect(workId) { viewModel.load(workId) }

    LaunchedEffect(state.message) {
        val msg = state.message ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.consumeMessage()
    }

    // Close the bookmark editor once a save succeeds; keep it open (with inline error) on failure.
    LaunchedEffect(state.bookmarkSavedVersion) {
        if (state.bookmarkSavedVersion > bookmarkDialogSeenVersion) {
            bookmarkDialogSeenVersion = state.bookmarkSavedVersion
            showBookmarkDialog = false
        }
    }

    // Clear the composer and reply target only after the comment/reply was accepted.
    LaunchedEffect(state.commentPostedVersion) {
        if (state.commentPostedVersion > commentDraftSeenVersion) {
            commentDraftSeenVersion = state.commentPostedVersion
            commentDraft = ""
            replyTarget = null
        }
    }

    val sessionUsable = sessionState.status?.isUsable == true
    val currentUsername = sessionState.status?.ao3Username?.takeIf { it.isNotBlank() }

    CoverThemedContent(
        uiPrefs = uiPrefs,
        coverSeed = null,
    ) {
        Scaffold(
            snackbarHost = { SnackbarHost(snackbarHostState) },
            topBar = {
                TopAppBar(
                    title = {
                        Text(
                            state.work?.title ?: "AO3 Work",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    navigationIcon = {
                        IconButton(onClick = onBack) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
                        }
                    },
                )
            },
        ) { innerPadding ->
            when {
                state.isLoading -> ExpressiveLoadingState(modifier = Modifier.padding(innerPadding))
                state.error != null -> ErrorRetryState(
                    message = state.error.orEmpty(),
                    onRetry = { viewModel.load(workId) },
                    modifier = Modifier.padding(innerPadding),
                )

                state.work != null -> {
                    val work = state.work!!
                    val totalChapters = work.chapterCount.coerceAtLeast(work.chapters.size).coerceAtLeast(1)
                    val allTags = remember(work) {
                        (work.fandoms + work.relationships + work.characters + work.additionalTags).distinct()
                    }
                    val chapters = remember(work.chapters, totalChapters) {
                        if (work.chapters.isNotEmpty()) {
                            work.chapters
                        } else {
                            (1..totalChapters).map { Ao3ChapterSummaryDto(index = it) }
                        }
                    }
                    ReadableWidthBox(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    ) { contentModifier ->
                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                            modifier = contentModifier.imePadding(),
                        ) {
                            item(key = "ao3_header", contentType = "header") {
                                val tr = state.translation
                                val displayTitle = tr?.title?.takeIf { it.isNotBlank() } ?: work.title
                                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    Text(displayTitle, style = MaterialTheme.typography.headlineSmall)
                                    if (tr?.title != null && tr.title != work.title) {
                                        Text(
                                            text = work.title,
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    if (tr?.hasTranslation == true) {
                                        Text(
                                            text = "Translated (${tr.targetLang.uppercase()}) • ${tr.translatedChapters.size} ch.",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.tertiary,
                                        )
                                    }
                                    Text(
                                        work.authorLabel,
                                        style = MaterialTheme.typography.titleSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    val stats = buildList {
                                        work.rating?.let { add(it) }
                                        work.wordCount?.let { add("${String.format(Locale.ROOT, "%,d", it)} words") }
                                        add("$totalChapters ch.")
                                        work.kudos?.let { add("$it kudos") }
                                        work.commentCount?.let { add("$it comments") }
                                    }.joinToString(" • ")
                                    Text(
                                        stats,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                }
                            }

                            item(key = "ao3_actions", contentType = "actions") {
                                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        val tr = state.translation
                                        val targetId = work.ao3Id.ifBlank { workId }
                                        val targetCh = state.progress?.chapterIdx ?: 1
                                        TranslatedReadSplitButton(
                                            label = if (state.progress != null) "Continue (Ch. $targetCh)" else "Start reading",
                                            isTranslated = tr?.hasTranslation == true,
                                            targetLang = tr?.targetLang,
                                            onReadPrimary = { onOpenAo3Reader(targetId, targetCh, false) },
                                            onReadOriginal = { onOpenAo3Reader(targetId, targetCh, true) },
                                            modifier = Modifier.weight(1f),
                                        )
                                        FilledTonalIconButton(
                                            onClick = viewModel::leaveKudos,
                                            enabled = sessionUsable,
                                        ) {
                                            Icon(
                                                imageVector = if (state.kudosed) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder,
                                                contentDescription = if (state.kudosed) "Kudos left" else "Leave kudos",
                                            )
                                        }
                                    }
                                    Ao3SocialActionChips(
                                        subscribed = state.subscribed,
                                        markedForLater = state.markedForLater,
                                        bookmark = state.bookmark,
                                        enabled = sessionUsable,
                                        onToggleSubscribe = viewModel::toggleSubscribe,
                                        onToggleMarkForLater = viewModel::toggleMarkForLater,
                                        onMarkAsRead = viewModel::markAsRead,
                                        onEditBookmark = {
                                            viewModel.clearBookmarkError()
                                            showBookmarkDialog = true
                                        },
                                        onRemoveBookmark = { showRemoveBookmarkConfirm = true },
                                    )
                                    FlowRow(
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        verticalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        AssistChip(
                                            onClick = viewModel::startTranslation,
                                            leadingIcon = { Icon(Icons.Rounded.Translate, contentDescription = null) },
                                            label = { Text("Translate") },
                                        )
                                    }
                                }
                            }

                            if (!sessionState.loading && !sessionUsable) {
                                item(key = "ao3_signin_hint", contentType = "hint") {
                                    Ao3SignInHint(onSignIn = { showSessionDialog = true })
                                }
                            }

                            state.summaryText?.takeIf { it.isNotBlank() }?.let { summary ->
                                item(key = "ao3_summary", contentType = "summary") {
                                    ExpandableDescription(text = summary)
                                }
                            }

                            if (allTags.isNotEmpty()) {
                                item(key = "ao3_tags", contentType = "tags") {
                                    TagChipRow(
                                        tags = allTags.take(24),
                                        onTagClick = onBrowseAo3Tag,
                                    )
                                }
                            }

                            // ── Comments (loaded on demand to avoid an AO3 request per detail view) ──
                            item(key = "ao3_comments_header", contentType = "header") {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    val countLabel = state.commentsTotal
                                        ?.takeIf { state.commentsLoaded }
                                        ?.let { "Comments ($it)" }
                                        ?: "Comments"
                                    Text(countLabel, style = MaterialTheme.typography.titleLarge)
                                    when {
                                        state.commentsLoading -> LoadingIndicator(modifier = Modifier.size(22.dp))
                                        !state.commentsLoaded -> TextButton(
                                            onClick = { viewModel.loadComments(refresh = false) },
                                        ) { Text("Load comments") }

                                        else -> TextButton(
                                            onClick = { viewModel.loadComments(refresh = true) },
                                        ) { Text("Refresh") }
                                    }
                                }
                            }

                            state.commentsError?.let { err ->
                                item(key = "ao3_comments_error", contentType = "error") {
                                    InlineErrorRow(
                                        message = err,
                                        onRetry = { viewModel.loadComments(refresh = false) },
                                    )
                                }
                            }

                            if (state.commentsLoaded) {
                                if (state.comments.isEmpty()) {
                                    item(key = "ao3_comments_empty", contentType = "empty") {
                                        Text(
                                            text = "No comments yet.",
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                } else {
                                    items(
                                        items = state.comments,
                                        key = { it.commentId },
                                        contentType = { "comment" },
                                    ) { comment ->
                                        val canDelete = comment.authorLogin != null &&
                                            (currentUsername == null ||
                                                comment.authorLogin.equals(currentUsername, ignoreCase = true))
                                        Ao3CommentRow(
                                            comment = comment,
                                            canDelete = canDelete,
                                            onReply = {
                                                replyTarget = comment
                                                commentDraft = ""
                                            },
                                            onDelete = { pendingCommentDelete = comment },
                                        )
                                    }
                                    if (state.commentsHasMore) {
                                        item(key = "ao3_comments_more", contentType = "hint") {
                                            Text(
                                                text = "Showing the first page of comments. Open the work on AO3 for older threads.",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                    }
                                }
                                if (sessionUsable) {
                                    item(key = "ao3_comment_composer", contentType = "composer") {
                                        Ao3CommentComposer(
                                            draft = commentDraft,
                                            onDraftChange = { commentDraft = it },
                                            replyingTo = replyTarget,
                                            posting = state.commentPosting,
                                            onCancelReply = { replyTarget = null },
                                            onPost = { viewModel.postComment(commentDraft, replyTarget?.commentId) },
                                        )
                                    }
                                }
                            }

                            item(key = "ao3_ch_header", contentType = "header") {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Text("Chapters ($totalChapters)", style = MaterialTheme.typography.titleLarge)
                                    TextButton(onClick = { viewModel.load(workId, refresh = true) }) {
                                        Text("Refresh")
                                    }
                                }
                            }

                            items(
                                items = chapters,
                                key = { it.index },
                                contentType = { "chapter-row" },
                            ) { ch ->
                                ListItem(
                                    headlineContent = { Text(ch.displayTitle) },
                                    modifier = Modifier.clickable(role = Role.Button) {
                                        onOpenAo3Reader(work.ao3Id.ifBlank { workId }, ch.index, false)
                                    },
                                )
                                HorizontalDivider()
                            }
                        }
                    }
                }
            }
        }

        if (showBookmarkDialog) {
            Ao3BookmarkDialog(
                existing = state.bookmark,
                saving = state.bookmarkSaving,
                error = state.bookmarkError,
                onDismiss = { showBookmarkDialog = false },
                onSave = viewModel::saveBookmark,
                onRemove = if (state.bookmarkId != null) {
                    {
                        showBookmarkDialog = false
                        showRemoveBookmarkConfirm = true
                    }
                } else {
                    null
                },
            )
        }

        if (showRemoveBookmarkConfirm) {
            AlertDialog(
                onDismissRequest = { showRemoveBookmarkConfirm = false },
                title = { Text("Remove AO3 bookmark?") },
                text = {
                    Text("This deletes your AO3 bookmark, including its notes and tags, from AO3.")
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            showRemoveBookmarkConfirm = false
                            viewModel.deleteBookmark()
                        },
                    ) { Text("Remove", color = MaterialTheme.colorScheme.error) }
                },
                dismissButton = {
                    TextButton(onClick = { showRemoveBookmarkConfirm = false }) { Text("Cancel") }
                },
            )
        }

        pendingCommentDelete?.let { comment ->
            AlertDialog(
                onDismissRequest = { pendingCommentDelete = null },
                title = { Text("Delete comment?") },
                text = {
                    Text("This removes your comment from AO3. This cannot be undone.")
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            pendingCommentDelete = null
                            viewModel.deleteComment(comment)
                        },
                    ) { Text("Delete", color = MaterialTheme.colorScheme.error) }
                },
                dismissButton = {
                    TextButton(onClick = { pendingCommentDelete = null }) { Text("Cancel") }
                },
            )
        }

        if (showSessionDialog) {
            Ao3SessionDialog(
                viewModel = sessionViewModel,
                onDismiss = { showSessionDialog = false },
            )
        }
    }
}
