package dev.luthesca.mobile

import android.app.Application
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import dagger.hilt.android.HiltAndroidApp
import dev.luthesca.mobile.core.rust.RustBackend
import dev.luthesca.mobile.core.sync.ProgressSyncManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import javax.inject.Inject

@HiltAndroidApp
class LuthescaApp : Application(), SingletonImageLoader.Factory {

    @Inject
    lateinit var imageLoader: ImageLoader

    @Inject
    lateinit var progressSyncManager: ProgressSyncManager

    @Inject
    lateinit var rustBackend: RustBackend

    @Inject
    lateinit var appScope: CoroutineScope

    override fun onCreate() {
        super.onCreate()
        progressSyncManager.startConnectivityObserver()
        // Mihon cold-start pattern: warm Rust SQLite cache & Dispatchers.Main off the UI thread
        appScope.launch(Dispatchers.IO) {
            rustBackend.ensureInitialized()
            rustBackend.pruneCache()
        }
    }

    override fun newImageLoader(context: PlatformContext): ImageLoader = imageLoader
}
