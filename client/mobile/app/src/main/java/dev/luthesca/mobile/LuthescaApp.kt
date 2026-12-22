package dev.luthesca.mobile

import android.app.Application
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import dagger.Lazy
import dagger.hilt.android.HiltAndroidApp
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.EventStreamClient
import dev.luthesca.mobile.core.prefs.PrefsSyncManager
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import dev.luthesca.mobile.core.translation.TranslationMonitor
import dev.luthesca.mobile.feature.reader.manga.loader.LuthescaPageLoader
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.File
import javax.inject.Inject

@HiltAndroidApp
class LuthescaApp : Application(), SingletonImageLoader.Factory {

    @Inject
    lateinit var imageLoader: Lazy<ImageLoader>

    @Inject
    lateinit var progressSyncManager: Lazy<ProgressSyncManager>

    @Inject
    lateinit var rustBackend: Lazy<RustBackend>

    @Inject
    lateinit var credentialsStore: Lazy<ServerCredentialsStore>

    @Inject
    lateinit var eventStreamClient: Lazy<EventStreamClient>

    @Inject
    lateinit var translationMonitor: Lazy<TranslationMonitor>

    @Inject
    lateinit var prefsSyncManager: Lazy<PrefsSyncManager>

    @Inject
    lateinit var appScope: CoroutineScope

    override fun onCreate() {
        super.onCreate()
        // Mihon cold-start pattern: defer heavy Hilt singletons & cache pruning off the main thread.
        appScope.launch(Dispatchers.IO) {
            // Prime stored credentials first so the native backend initializes with the
            // persisted (server, account) scope and never seeds an empty scope / wipes cache.
            credentialsStore.get().primeCache()
            // Live /api/v1/events SSE (translation progress, scan progress, checkpoints).
            eventStreamClient.get().start()
            // Eager singleton: subscribes to SSE translation events + creates notification channels.
            translationMonitor.get()
            // Server prefs sync (/api/v1/prefs): fetch remote then push local diffs.
            prefsSyncManager.get().start()
            progressSyncManager.get().startConnectivityObserver()
            rustBackend.get().ensureInitialized()
            rustBackend.get().pruneCache()
            LuthescaPageLoader.pruneCacheDir(File(cacheDir, "manga_pages"))
        }
    }

    override fun newImageLoader(context: PlatformContext): ImageLoader = imageLoader.get()
}
