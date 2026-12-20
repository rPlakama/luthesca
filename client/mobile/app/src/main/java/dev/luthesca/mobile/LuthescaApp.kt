package dev.luthesca.mobile

import android.app.Application
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import dagger.Lazy
import dagger.hilt.android.HiltAndroidApp
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.core.sync.ProgressSyncManager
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
    lateinit var appScope: CoroutineScope

    override fun onCreate() {
        super.onCreate()
        // Mihon cold-start pattern: defer heavy Hilt singletons & cache pruning off the main thread.
        appScope.launch(Dispatchers.IO) {
            progressSyncManager.get().startConnectivityObserver()
            rustBackend.get().ensureInitialized()
            rustBackend.get().pruneCache()
            LuthescaPageLoader.pruneCacheDir(File(cacheDir, "manga_pages"))
        }
    }

    override fun newImageLoader(context: PlatformContext): ImageLoader = imageLoader.get()
}
