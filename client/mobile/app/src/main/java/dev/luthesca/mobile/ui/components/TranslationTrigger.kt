package dev.luthesca.mobile.ui.components

import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.translation.TranslationMonitor
import kotlinx.coroutines.CancellationException

/**
 * Shared machine-translation trigger flow for Work, Series, and AO3 detail screens.
 *
 * Starts the translation request, registers it with [TranslationMonitor] on success, and returns
 * the user-facing Snackbar message (success or `repository.formatError`). [CancellationException]
 * is rethrown so cancelling a superseded job never surfaces a spurious error.
 */
suspend fun runTranslationTrigger(
    repository: LuthescaRepository,
    translationMonitor: TranslationMonitor,
    title: String,
    successMessage: String = "Translation started",
    request: suspend () -> Unit,
): String = try {
    request()
    translationMonitor.trackStarted(title)
    successMessage
} catch (c: CancellationException) {
    throw c
} catch (err: Exception) {
    repository.formatError(err)
}
