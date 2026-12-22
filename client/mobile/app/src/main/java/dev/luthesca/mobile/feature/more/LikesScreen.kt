package dev.luthesca.mobile.feature.more

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.ui.components.CoverCard
import dev.luthesca.mobile.ui.components.EmptyState
import dev.luthesca.mobile.ui.components.ErrorRetryState
import dev.luthesca.mobile.ui.components.ExpressiveLoadingState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import javax.inject.Inject

@Immutable
data class LikesUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val works: ImmutableList<WorkSummaryDto> = persistentListOf(),
)

@HiltViewModel
class LikesViewModel @Inject constructor(
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
) : ViewModel() {
    private val _state = MutableStateFlow(LikesUiState())
    val state: StateFlow<LikesUiState> = _state.asStateFlow()
    val baseUrl: String get() = store.cachedUrl.orEmpty()
    private var loadJob: Job? = null

    init { load() }

    fun load() {
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            _state.update { it.copy(loading = it.works.isEmpty(), error = null) }
            try {
                val list = repository.likes()
                _state.update { it.copy(loading = false, works = list.toImmutableList()) }
            } catch (c: CancellationException) {
                throw c
            } catch (e: Exception) {
                _state.update { it.copy(loading = false, error = repository.formatError(e)) }
            }
        }
    }
}

@Composable
fun LikesScreen(
    onBack: () -> Unit,
    onOpenWork: (String) -> Unit,
    viewModel: LikesViewModel = hiltViewModel(),
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Likes") },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        when {
            state.loading -> ExpressiveLoadingState(Modifier.padding(pad))
            state.error != null -> ErrorRetryState(state.error.orEmpty(), viewModel::load, Modifier.padding(pad))
            state.works.isEmpty() -> EmptyState(
                icon = Icons.Rounded.Favorite,
                title = "No likes yet",
                subtitle = "Tap the heart on any work to save it here.",
                modifier = Modifier.padding(pad),
            )

            else -> LazyVerticalGrid(
                columns = GridCells.Adaptive(132.dp),
                contentPadding = PaddingValues(16.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier
                    .fillMaxSize()
                    .padding(pad),
            ) {
                items(
                    items = state.works,
                    key = { it.effectiveId },
                    contentType = { "liked-work" },
                ) { work ->
                    CoverCard(
                        title = work.title,
                        subtitle = work.author,
                        coverUrl = work.resolveCoverUrl(viewModel.baseUrl),
                        badgeText = work.mediaType,
                        progressFraction = work.progress?.displayFraction,
                        onClick = { onOpenWork(work.effectiveId) },
                    )
                }
            }
        }
    }
}
