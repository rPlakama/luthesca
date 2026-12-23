package dev.luthesca.mobile.feature.ao3

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.InputChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.luthesca.mobile.core.network.dto.Ao3AutocompleteHitDto
import dev.luthesca.mobile.core.network.dto.Ao3KnownTagDto
import dev.luthesca.mobile.core.network.dto.Ao3SearchFilters
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.coroutines.delay

private val AO3_SORT_OPTIONS = listOf(
    "best_match" to "Best match",
    "revised_at" to "Date updated",
    "kudos" to "Kudos",
    "hits" to "Hits",
    "bookmarks" to "Bookmarks",
    "comments" to "Comments",
    "words" to "Words",
)

private val AO3_RATING_OPTIONS = listOf(
    null to "Any",
    "10" to "General",
    "11" to "Teen",
    "12" to "Mature",
    "13" to "Explicit",
    "9" to "Not Rated",
)

private val AO3_CATEGORY_OPTIONS = listOf(
    null to "Any",
    "21" to "Gen",
    "22" to "F/M",
    "23" to "M/M",
    "116" to "F/F",
    "2246" to "Multi",
    "24" to "Other",
)

private val AO3_COMPLETE_OPTIONS = listOf(
    null to "Any",
    "T" to "Complete",
    "F" to "In progress",
)

private val AO3_CROSSOVER_OPTIONS = listOf(
    null to "Any",
    "F" to "Exclude",
    "T" to "Only",
)

@Composable
fun Ao3RetractableFilterMenu(
    filters: Ao3SearchFilters,
    expanded: Boolean,
    tagSuggestions: List<Ao3AutocompleteHitDto>,
    tagSuggestionsSource: String? = null,
    isLoadingTagSuggestions: Boolean = false,
    knownTags: ImmutableList<Ao3KnownTagDto> = persistentListOf(),
    onToggleExpanded: () -> Unit,
    onUpdateFilters: ((Ao3SearchFilters) -> Ao3SearchFilters) -> Unit,
    onResetFilters: () -> Unit,
    onRequestTagAutocomplete: (String, Boolean) -> Unit,
    onApplyAndSearch: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val activeCount = filters.activeCount

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
    ) {
        // Retractable header bar
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            FilterChip(
                selected = expanded || activeCount > 0,
                onClick = onToggleExpanded,
                label = {
                    Text(if (activeCount > 0) "Filters ($activeCount)" else "Filters & Tags")
                },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Rounded.FilterList,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
                trailingIcon = {
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                        contentDescription = if (expanded) "Collapse filters" else "Expand filters",
                        modifier = Modifier.size(18.dp),
                    )
                },
            )
            if (activeCount > 0) {
                TextButton(onClick = onResetFilters) {
                    Text("Clear")
                }
            }
        }

        // Compact active tag/filter summary row while retracted
        if (!expanded && activeCount > 0) {
            LazyRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 6.dp),
            ) {
                filters.tag?.takeIf { it.isNotBlank() }?.let { activeTag ->
                    item(key = "active_tag", contentType = "active-tag") {
                        InputChip(
                            selected = true,
                            onClick = {
                                onUpdateFilters { f -> f.copy(tag = null) }
                            },
                            colors = InputChipDefaults.inputChipColors(
                                selectedContainerColor = MaterialTheme.colorScheme.primaryContainer,
                                selectedLabelColor = MaterialTheme.colorScheme.onPrimaryContainer,
                                selectedTrailingIconColor = MaterialTheme.colorScheme.onPrimaryContainer,
                            ),
                            label = { Text("Tag: $activeTag", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                            trailingIcon = {
                                Icon(Icons.Rounded.Close, contentDescription = "Clear tag", modifier = Modifier.size(16.dp))
                            },
                        )
                    }
                }
                items(filters.includeTags, key = { "inc_$it" }, contentType = { "active-include-chip" }) { tag ->
                    InputChip(
                        selected = true,
                        onClick = {
                            onUpdateFilters { f -> f.copy(includeTags = f.includeTags - tag) }
                        },
                        label = { Text("+ $tag", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        trailingIcon = {
                            Icon(Icons.Rounded.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                        },
                    )
                }
                items(filters.excludeTags, key = { "exc_$it" }, contentType = { "active-exclude-chip" }) { tag ->
                    InputChip(
                        selected = true,
                        onClick = {
                            onUpdateFilters { f -> f.copy(excludeTags = f.excludeTags - tag) }
                        },
                        colors = InputChipDefaults.inputChipColors(
                            selectedContainerColor = MaterialTheme.colorScheme.errorContainer,
                            selectedLabelColor = MaterialTheme.colorScheme.onErrorContainer,
                            selectedTrailingIconColor = MaterialTheme.colorScheme.onErrorContainer,
                        ),
                        label = { Text("− $tag", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        trailingIcon = {
                            Icon(Icons.Rounded.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                        },
                    )
                }
            }
        }

        // Expandable full filter & tag panel
        AnimatedVisibility(
            visible = expanded,
            enter = expandVertically() + fadeIn(),
            exit = shrinkVertically() + fadeOut(),
        ) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = RoundedCornerShape(16.dp),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 4.dp, bottom = 8.dp),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 420.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    // Include / Exclude Tag Builder with known-tag-first autocomplete
                    TagFilterInputSection(
                        includeTags = filters.includeTags,
                        excludeTags = filters.excludeTags,
                        suggestions = tagSuggestions,
                        suggestionsSource = tagSuggestionsSource,
                        isLoadingSuggestions = isLoadingTagSuggestions,
                        knownTags = knownTags,
                        onRequestAutocomplete = onRequestTagAutocomplete,
                        onAddInclude = { tag ->
                            val clean = tag.trim()
                            if (clean.isNotEmpty() && clean !in filters.includeTags) {
                                onUpdateFilters { it.copy(includeTags = it.includeTags + clean) }
                            }
                        },
                        onRemoveInclude = { tag ->
                            onUpdateFilters { it.copy(includeTags = it.includeTags - tag) }
                        },
                        onAddExclude = { tag ->
                            val clean = tag.trim()
                            if (clean.isNotEmpty() && clean !in filters.excludeTags) {
                                onUpdateFilters { it.copy(excludeTags = it.excludeTags + clean) }
                            }
                        },
                        onRemoveExclude = { tag ->
                            onUpdateFilters { it.copy(excludeTags = it.excludeTags - tag) }
                        },
                    )

                    HorizontalDivider()

                    // Fandom, Relationships, Characters
                    Text("Fandom & Cast", style = MaterialTheme.typography.labelLarge)
                    OutlinedTextField(
                        value = filters.fandom,
                        onValueChange = { v -> onUpdateFilters { it.copy(fandom = v) } },
                        label = { Text("Fandom") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                        OutlinedTextField(
                            value = filters.relationships,
                            onValueChange = { v -> onUpdateFilters { it.copy(relationships = v) } },
                            label = { Text("Relationships") },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = filters.characters,
                            onValueChange = { v -> onUpdateFilters { it.copy(characters = v) } },
                            label = { Text("Characters") },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                    }

                    HorizontalDivider()

                    // Sort
                    Text("Sort by", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AO3_SORT_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filters.sort == value,
                                onClick = { onUpdateFilters { it.copy(sort = value) } },
                                label = { Text(label) },
                            )
                        }
                    }

                    // Rating
                    Text("Rating", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AO3_RATING_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filters.rating == value,
                                onClick = { onUpdateFilters { it.copy(rating = value) } },
                                label = { Text(label) },
                            )
                        }
                    }

                    // Category
                    Text("Category", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AO3_CATEGORY_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filters.category == value,
                                onClick = { onUpdateFilters { it.copy(category = value) } },
                                label = { Text(label) },
                            )
                        }
                    }

                    // Completion & Crossovers
                    Text("Completion & Crossovers", style = MaterialTheme.typography.labelLarge)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AO3_COMPLETE_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filters.complete == value,
                                onClick = { onUpdateFilters { it.copy(complete = value) } },
                                label = { Text(label) },
                            )
                        }
                        FilterChip(
                            selected = filters.singleChapter,
                            onClick = { onUpdateFilters { it.copy(singleChapter = !it.singleChapter) } },
                            label = { Text("Single chapter") },
                        )
                    }
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AO3_CROSSOVER_OPTIONS.forEach { (value, label) ->
                            FilterChip(
                                selected = filters.crossover == value,
                                onClick = { onUpdateFilters { it.copy(crossover = value) } },
                                label = { Text("Crossovers: $label") },
                            )
                        }
                    }

                    // Word count & language
                    Text("Length & Language", style = MaterialTheme.typography.labelLarge)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                        OutlinedTextField(
                            value = filters.wordsFrom,
                            onValueChange = { v -> onUpdateFilters { it.copy(wordsFrom = v.filter(Char::isDigit)) } },
                            label = { Text("Min words") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = filters.wordsTo,
                            onValueChange = { v -> onUpdateFilters { it.copy(wordsTo = v.filter(Char::isDigit)) } },
                            label = { Text("Max words") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = filters.language,
                            onValueChange = { v -> onUpdateFilters { it.copy(language = v) } },
                            label = { Text("Lang") },
                            placeholder = { Text("en") },
                            singleLine = true,
                            modifier = Modifier.weight(0.8f),
                        )
                    }

                    // Apply / Reset buttons
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        OutlinedButton(
                            onClick = onResetFilters,
                            modifier = Modifier.weight(1f),
                        ) {
                            Text("Reset")
                        }
                        Button(
                            onClick = onApplyAndSearch,
                            modifier = Modifier.weight(1.4f),
                        ) {
                            Text("Apply & Search")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TagFilterInputSection(
    includeTags: List<String>,
    excludeTags: List<String>,
    suggestions: List<Ao3AutocompleteHitDto>,
    suggestionsSource: String?,
    isLoadingSuggestions: Boolean,
    knownTags: ImmutableList<Ao3KnownTagDto>,
    onRequestAutocomplete: (String, Boolean) -> Unit,
    onAddInclude: (String) -> Unit,
    onRemoveInclude: (String) -> Unit,
    onAddExclude: (String) -> Unit,
    onRemoveExclude: (String) -> Unit,
) {
    var tagInput by remember { mutableStateOf("") }
    var excludeMode by remember { mutableStateOf(false) }

    LaunchedEffect(tagInput) {
        if (tagInput.trim().length >= 2) {
            delay(250)
            onRequestAutocomplete(tagInput.trim(), false)
        } else {
            onRequestAutocomplete("", false)
        }
    }

    fun commitTag(raw: String) {
        val clean = raw.trim()
        if (clean.isEmpty()) return
        if (excludeMode) onAddExclude(clean) else onAddInclude(clean)
        tagInput = ""
    }

    val trimmedInput = tagInput.trim()
    val availableKnownTags = remember(knownTags, includeTags, excludeTags) {
        val selected = (includeTags + excludeTags).map { it.lowercase() }.toSet()
        knownTags.filter { it.name.isNotBlank() && it.name.lowercase() !in selected }.take(16)
    }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Tags", style = MaterialTheme.typography.labelLarge)
            Spacer(Modifier.weight(1f))
            FilterChip(
                selected = !excludeMode,
                onClick = { excludeMode = false },
                label = { Text("Include (+)") },
            )
            FilterChip(
                selected = excludeMode,
                onClick = { excludeMode = true },
                colors = FilterChipDefaults.filterChipColors(
                    selectedContainerColor = MaterialTheme.colorScheme.errorContainer,
                    selectedLabelColor = MaterialTheme.colorScheme.onErrorContainer,
                ),
                label = { Text("Exclude (−)") },
            )
        }

        OutlinedTextField(
            value = tagInput,
            onValueChange = { tagInput = it },
            placeholder = {
                Text(if (excludeMode) "Add tag to exclude…" else "Add tag to include…")
            },
            singleLine = true,
            trailingIcon = {
                IconButton(
                    enabled = tagInput.isNotBlank(),
                    onClick = { commitTag(tagInput) },
                ) {
                    Icon(
                        imageVector = if (excludeMode) Icons.Rounded.Remove else Icons.Rounded.Add,
                        contentDescription = if (excludeMode) "Exclude tag" else "Include tag",
                    )
                }
            },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { commitTag(tagInput) }),
            modifier = Modifier.fillMaxWidth(),
        )

        if (trimmedInput.length >= 2 && (suggestions.isNotEmpty() || suggestionsSource == "known")) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    suggestions.take(6).forEach { hit ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clickable(role = Role.Button) { commitTag(hit.name) }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                        ) {
                            Icon(
                                imageVector = if (excludeMode) Icons.Rounded.Remove else Icons.Rounded.Add,
                                contentDescription = null,
                                tint = if (excludeMode) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(8.dp))
                            Text(
                                text = hit.name,
                                style = MaterialTheme.typography.bodySmall,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (suggestionsSource == "known") {
                        HorizontalDivider()
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clickable(enabled = !isLoadingSuggestions, role = Role.Button) {
                                    onRequestAutocomplete(trimmedInput, true)
                                }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.weight(1f),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Search,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = if (isLoadingSuggestions) {
                                        "Searching AO3…"
                                    } else {
                                        "Search AO3 for “$trimmedInput”"
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Text(
                                text = "Known tags",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        } else if (trimmedInput.isEmpty() && availableKnownTags.isNotEmpty()) {
            Text(
                text = "Known tags",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            LazyRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                items(
                    items = availableKnownTags,
                    key = { "known_${it.kind}_${it.name}" },
                    contentType = { "known-tag-chip" },
                ) { known ->
                    SuggestionChip(
                        onClick = { commitTag(known.name) },
                        label = {
                            Text(
                                text = known.name,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                    )
                }
            }
        }

        if (includeTags.isNotEmpty() || excludeTags.isNotEmpty()) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                includeTags.forEach { tag ->
                    InputChip(
                        selected = true,
                        onClick = { onRemoveInclude(tag) },
                        label = { Text("+ $tag") },
                        trailingIcon = {
                            Icon(Icons.Rounded.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                        },
                    )
                }
                excludeTags.forEach { tag ->
                    InputChip(
                        selected = true,
                        onClick = { onRemoveExclude(tag) },
                        colors = InputChipDefaults.inputChipColors(
                            selectedContainerColor = MaterialTheme.colorScheme.errorContainer,
                            selectedLabelColor = MaterialTheme.colorScheme.onErrorContainer,
                            selectedTrailingIconColor = MaterialTheme.colorScheme.onErrorContainer,
                        ),
                        label = { Text("− $tag") },
                        trailingIcon = {
                            Icon(Icons.Rounded.Close, contentDescription = "Remove", modifier = Modifier.size(16.dp))
                        },
                    )
                }
            }
        }
    }
}
