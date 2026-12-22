package dev.luthesca.mobile.feature.ao3

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Bookmark
import androidx.compose.material.icons.rounded.BookmarkAdd
import androidx.compose.material.icons.rounded.BookmarkBorder
import androidx.compose.material.icons.rounded.BookmarkRemove
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.NotificationsOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.luthesca.mobile.core.network.dto.Ao3BookmarkDto

/**
 * AO3 social action chips (subscribe, mark-for-later/read, bookmark) shown on work detail.
 * All toggles are stateful chips so TalkBack announces the selected state; destructive bookmark
 * removal is routed through a confirmation dialog in the screen.
 */
@Composable
fun Ao3SocialActionChips(
    subscribed: Boolean,
    markedForLater: Boolean,
    bookmark: Ao3BookmarkDto?,
    enabled: Boolean,
    onToggleSubscribe: () -> Unit,
    onToggleMarkForLater: () -> Unit,
    onMarkAsRead: () -> Unit,
    onEditBookmark: () -> Unit,
    onRemoveBookmark: () -> Unit,
) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Ao3ToggleChip(
            label = if (subscribed) "Subscribed" else "Subscribe",
            selected = subscribed,
            onClick = onToggleSubscribe,
            enabled = enabled,
            leadingIcon = {
                Icon(
                    imageVector = if (subscribed) Icons.Rounded.Notifications else Icons.Rounded.NotificationsOff,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
            },
        )
        Ao3ToggleChip(
            label = "Mark for later",
            selected = markedForLater,
            onClick = onToggleMarkForLater,
            enabled = enabled,
            leadingIcon = {
                Icon(
                    imageVector = if (markedForLater) Icons.Rounded.Bookmark else Icons.Rounded.BookmarkBorder,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
            },
        )
        if (markedForLater) {
            AssistChip(
                onClick = onMarkAsRead,
                enabled = enabled,
                leadingIcon = { Icon(Icons.Rounded.DoneAll, contentDescription = null, modifier = Modifier.size(18.dp)) },
                label = { Text("Mark as read") },
            )
        }
        if (bookmark != null) {
            AssistChip(
                onClick = onEditBookmark,
                enabled = enabled,
                leadingIcon = { Icon(Icons.Rounded.BookmarkAdd, contentDescription = null, modifier = Modifier.size(18.dp)) },
                label = { Text("Edit bookmark") },
            )
            AssistChip(
                onClick = onRemoveBookmark,
                enabled = enabled,
                leadingIcon = { Icon(Icons.Rounded.BookmarkRemove, contentDescription = null, modifier = Modifier.size(18.dp)) },
                label = { Text("Remove bookmark") },
            )
        } else {
            AssistChip(
                onClick = onEditBookmark,
                enabled = enabled,
                leadingIcon = { Icon(Icons.Rounded.BookmarkAdd, contentDescription = null, modifier = Modifier.size(18.dp)) },
                label = { Text("Bookmark") },
            )
        }
    }
}

/**
 * Bookmark editor for AO3's bookmark fields: notes, comma-separated tags, private flag, and
 * recommendation flag. When editing an existing bookmark the Remove action is available and
 * routes to the screen's confirmation dialog.
 */
@Composable
fun Ao3BookmarkDialog(
    existing: Ao3BookmarkDto?,
    saving: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onSave: (notes: String, tags: List<String>, isPrivate: Boolean, rec: Boolean) -> Unit,
    onRemove: (() -> Unit)?,
) {
    val stateKey = existing?.id
    var notes by rememberSaveable(stateKey) { mutableStateOf(existing?.notes.orEmpty()) }
    var tagsInput by rememberSaveable(stateKey) { mutableStateOf(existing?.tags.orEmpty()) }
    var isPrivate by rememberSaveable(stateKey) { mutableStateOf(existing?.isPrivate == true) }
    var rec by rememberSaveable(stateKey) { mutableStateOf(existing?.rec == true) }

    AlertDialog(
        onDismissRequest = { if (!saving) onDismiss() },
        title = { Text(if (existing != null) "Edit AO3 bookmark" else "Bookmark on AO3") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .imePadding(),
            ) {
                OutlinedTextField(
                    value = notes,
                    onValueChange = { notes = it },
                    label = { Text("Notes (optional)") },
                    minLines = 2,
                    maxLines = 4,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = tagsInput,
                    onValueChange = { tagsInput = it },
                    label = { Text("Tags (comma separated)") },
                    placeholder = { Text("fluff, slow burn") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(
                        selected = isPrivate,
                        onClick = { isPrivate = !isPrivate },
                        label = { Text("Private") },
                        leadingIcon = if (isPrivate) {
                            { Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                        } else {
                            null
                        },
                    )
                    FilterChip(
                        selected = rec,
                        onClick = { rec = !rec },
                        label = { Text("Recommend") },
                        leadingIcon = if (rec) {
                            { Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                        } else {
                            null
                        },
                    )
                }
                error?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val tags = tagsInput.split(',')
                        .map { it.trim() }
                        .filter { it.isNotEmpty() }
                        .distinct()
                    onSave(notes, tags, isPrivate, rec)
                },
                enabled = !saving,
            ) {
                Text(if (saving) "Saving…" else "Save")
            }
        },
        dismissButton = {
            Row {
                if (existing != null && onRemove != null) {
                    TextButton(onClick = onRemove, enabled = !saving) {
                        Text("Remove", color = MaterialTheme.colorScheme.error)
                    }
                }
                TextButton(onClick = onDismiss, enabled = !saving) { Text("Cancel") }
            }
        },
    )
}

/** Comment composer with optional reply target; supports top-level comments and replies. */
@Composable
fun Ao3CommentComposer(
    draft: String,
    onDraftChange: (String) -> Unit,
    replyingTo: Ao3CommentUi?,
    posting: Boolean,
    onCancelReply: () -> Unit,
    onPost: () -> Unit,
) {
    Column(
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        if (replyingTo != null) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = "Replying to ${replyingTo.author}",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onCancelReply, enabled = !posting) { Text("Cancel") }
            }
        }
        OutlinedTextField(
            value = draft,
            onValueChange = onDraftChange,
            placeholder = { Text(if (replyingTo != null) "Write a reply…" else "Add a comment…") },
            minLines = 2,
            maxLines = 5,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(
            horizontalArrangement = Arrangement.End,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Button(
                onClick = onPost,
                enabled = draft.isNotBlank() && !posting,
            ) {
                Text(
                    when {
                        posting -> "Posting…"
                        replyingTo != null -> "Post reply"
                        else -> "Post comment"
                    },
                )
            }
        }
    }
}

/** Single AO3 comment card with optional reply and delete actions. */
@Composable
fun Ao3CommentRow(
    comment: Ao3CommentUi,
    canDelete: Boolean,
    onReply: () -> Unit,
    onDelete: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = (comment.depth.coerceIn(0, 4) * 12).dp),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = comment.author,
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                comment.postedAt?.takeIf { it.isNotBlank() }?.let { posted ->
                    Text(
                        text = posted,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (comment.bodyText.isNotBlank()) {
                Text(
                    text = comment.bodyText,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(onClick = onReply) { Text("Reply") }
                if (canDelete) {
                    TextButton(onClick = onDelete) {
                        Text("Delete", color = MaterialTheme.colorScheme.error)
                    }
                }
            }
        }
    }
}
