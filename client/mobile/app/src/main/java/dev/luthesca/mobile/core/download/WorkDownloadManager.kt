package dev.luthesca.mobile.core.download

import android.content.Context
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.core.notifications.NotificationPermissionCoordinator
import dev.luthesca.mobile.core.rust.RustBackend
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import okhttp3.Call
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Request
import java.io.File
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import javax.inject.Inject
import javax.inject.Named
import javax.inject.Singleton

sealed interface WorkDownloadState {
    data object Idle : WorkDownloadState
    data object Queued : WorkDownloadState
    data class Downloading(val completed: Int, val total: Int) : WorkDownloadState {
        val fraction: Float
            get() = if (total > 0) (completed.toFloat() / total.toFloat()).coerceIn(0f, 1f) else 0f
    }
    data class Downloaded(val sizeBytes: Long) : WorkDownloadState
    data class Error(val message: String) : WorkDownloadState
}

/**
 * Offline download manager for Luthesca works (both fixed-page manga and reflowable novels).
 *
 * Storage respects the user's configured location from [ServerCredentialsStore.uiPrefsFlow]:
 * - `EXTERNAL` / `INTERNAL`: a single local app directory (`work_<sanitized>_<hash>/`).
 * - `CUSTOM` (SAF tree URI): files are written **only** to the chosen folder; no duplicate
 *   local `work_*` copy is created (the old `resolveBaseDir()` fallback duplicated every
 *   file into external storage).
 *
 * Novel chapters are persisted as structured JSON (`RustParsedChapterDto`, see
 * [RustBackend.encodeParsedChapter]) instead of `block.toString()` text so the repository
 * can decode them back into styled `NovelBlock`s for offline reading.
 */
@Singleton
class WorkDownloadManager @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    private val downloadStore: WorkDownloadStore,
    private val rustBackend: RustBackend,
    private val notificationPermission: NotificationPermissionCoordinator,
    @Named("image-calls") private val imageCallFactory: Call.Factory,
    private val appScope: CoroutineScope,
) {
    private val _downloads = MutableStateFlow<Map<String, WorkDownloadState>>(emptyMap())
    val downloads: StateFlow<Map<String, WorkDownloadState>> = _downloads.asStateFlow()

    private val activeJobs = ConcurrentHashMap<String, Job>()
    private val concurrency = Semaphore(2)

    /** Resolves the active storage target (local base dir or SAF tree URI). */
    suspend fun resolveLocation(): DownloadLocation = downloadStore.resolveLocation()

    fun refreshDownloadedState(workIds: List<String>) {
        if (workIds.isEmpty()) return
        appScope.launch(Dispatchers.IO) {
            val updates = mutableMapOf<String, WorkDownloadState>()
            for (id in workIds) {
                if (activeJobs[id]?.isActive == true) continue
                val size = downloadStore.completedSizeBytes(id)
                updates[id] = if (size != null) {
                    WorkDownloadState.Downloaded(size)
                } else {
                    WorkDownloadState.Idle
                }
            }
            if (updates.isNotEmpty()) {
                _downloads.update { current -> current + updates }
            }
        }
    }

    fun downloadWork(work: WorkSummaryDto) {
        val workId = work.effectiveId
        if (workId.isBlank()) return
        if (activeJobs[workId]?.isActive == true) return
        if (_downloads.value[workId] is WorkDownloadState.Downloaded) return

        // Defer POST_NOTIFICATIONS until the user actually starts their first download.
        notificationPermission.ensureRequested()
        _downloads.update { it + (workId to WorkDownloadState.Queued) }
        val job = appScope.launch(Dispatchers.IO) {
            try {
                concurrency.withPermit {
                    performDownload(work)
                }
            } catch (c: CancellationException) {
                _downloads.update { it + (workId to WorkDownloadState.Idle) }
                throw c
            } catch (err: Throwable) {
                _downloads.update {
                    it + (workId to WorkDownloadState.Error(repository.formatError(err)))
                }
            } finally {
                activeJobs.remove(workId)
            }
        }
        activeJobs[workId] = job
    }

    fun downloadSeriesWorks(works: List<WorkSummaryDto>) {
        works.forEach { work ->
            val state = _downloads.value[work.effectiveId]
            if (state == null || state is WorkDownloadState.Idle || state is WorkDownloadState.Error) {
                downloadWork(work)
            }
        }
    }

    fun cancelDownload(workId: String) {
        activeJobs.remove(workId)?.cancel()
        _downloads.update { it + (workId to WorkDownloadState.Idle) }
    }

    fun deleteDownload(workId: String) {
        activeJobs.remove(workId)?.cancel()
        appScope.launch(Dispatchers.IO) {
            downloadStore.deleteDownload(workId)
            _downloads.update { it + (workId to WorkDownloadState.Idle) }
        }
    }

    private suspend fun performDownload(work: WorkSummaryDto) = withContext(Dispatchers.IO) {
        val workId = work.effectiveId
        val location = downloadStore.resolveLocation()
        val baseUrl = store.cachedUrl?.trimEnd('/')
            ?: error("Server disconnected")
        val localWorkDir: File? = when (location) {
            is DownloadLocation.Local -> downloadStore.workDir(location.baseDir, workId).apply { mkdirs() }
            is DownloadLocation.Saf -> null
        }
        val safTreeUri = (location as? DownloadLocation.Saf)?.treeUri
        val safDirUri = safTreeUri?.let { treeUri ->
            downloadStore.ensureSafWorkDir(treeUri, workId)
                ?: error("Custom download folder is unavailable")
        }

        if (work.isFixedPage) {
            val manifest = repository.pageManifest(workId)
            val total = manifest.pages.size.coerceAtLeast(manifest.pageCount).coerceAtLeast(1)
            _downloads.update { it + (workId to WorkDownloadState.Downloading(0, total)) }
            val pageCacheDir = File(context.cacheDir, "manga_pages").apply { mkdirs() }
            val baseHttpUrl = baseUrl.toHttpUrlOrNull() ?: error("Invalid server URL")
            for (idx in 0 until total) {
                if (!isActive) throw CancellationException("Download cancelled")
                val outFile = localWorkDir?.let { downloadStore.pageFile(it, workId, idx) }
                val alreadyLocal = outFile != null && outFile.isFile && outFile.length() > 0L
                if (!alreadyLocal) {
                    val url = baseHttpUrl.newBuilder()
                        .addPathSegments("api/v1/works")
                        .addPathSegment(workId)
                        .addPathSegments("pages")
                        .addPathSegment(idx.toString())
                        .build()
                    val req = Request.Builder().url(url).get().build()
                    imageCallFactory.newCall(req).execute().use { resp ->
                        if (!resp.isSuccessful) error("HTTP ${resp.code} on page ${idx + 1}")
                        val body = resp.body ?: error("Empty response on page ${idx + 1}")
                        val bytes = body.bytes()
                        // Seed reader cache so MangaReaderScreen opens offline instantly.
                        runCatching {
                            downloadStore.pageMirrorFile(pageCacheDir, workId, idx).writeBytes(bytes)
                        }
                        if (outFile != null) {
                            outFile.writeBytes(bytes)
                        } else if (safTreeUri != null && safDirUri != null) {
                            val mime = resp.header("Content-Type") ?: "image/jpeg"
                            val written = downloadStore.writeSafFile(
                                treeUri = safTreeUri,
                                dirUri = safDirUri,
                                name = WorkDownloadStore.pageFileName(workId, idx),
                                mime = mime,
                                bytes = bytes,
                            )
                            if (!written) throw IOException("Could not write page ${idx + 1} to custom folder")
                        }
                    }
                }
                _downloads.update { it + (workId to WorkDownloadState.Downloading(idx + 1, total)) }
            }
        } else {
            val detail = repository.workDetail(workId)
            val total = detail.chapters.size.coerceAtLeast(detail.chapterCount).coerceAtLeast(1)
            _downloads.update { it + (workId to WorkDownloadState.Downloading(0, total)) }
            for (idx in 1..total) {
                if (!isActive) throw CancellationException("Download cancelled")
                val parsed = repository.parsedChapter(workId, idx)
                val chapterJson = rustBackend.encodeParsedChapter(parsed)
                if (localWorkDir != null) {
                    downloadStore.chapterFile(localWorkDir, idx).writeText(chapterJson)
                } else if (safTreeUri != null && safDirUri != null) {
                    val written = downloadStore.writeSafFile(
                        treeUri = safTreeUri,
                        dirUri = safDirUri,
                        name = WorkDownloadStore.chapterFileName(idx),
                        mime = "application/json",
                        bytes = chapterJson.toByteArray(Charsets.UTF_8),
                    )
                    if (!written) throw IOException("Could not write chapter $idx to custom folder")
                }
                _downloads.update { it + (workId to WorkDownloadState.Downloading(idx, total)) }
            }
        }

        // Completion marker is written last so partial downloads are never reported complete.
        val markerBytes = System.currentTimeMillis().toString().toByteArray(Charsets.UTF_8)
        if (localWorkDir != null) {
            downloadStore.completeMarker(localWorkDir).writeBytes(markerBytes)
        } else if (safTreeUri != null && safDirUri != null) {
            val marked = downloadStore.writeSafFile(
                treeUri = safTreeUri,
                dirUri = safDirUri,
                name = WorkDownloadStore.COMPLETE_MARKER,
                mime = "text/plain",
                bytes = markerBytes,
            )
            if (!marked) throw IOException("Could not finalize custom folder download")
        }

        val totalBytes = localWorkDir?.walkTopDown()?.filter { it.isFile }?.sumOf { it.length() }
            ?: downloadStore.completedSizeBytes(workId)
            ?: 0L
        _downloads.update { it + (workId to WorkDownloadState.Downloaded(totalBytes)) }
    }
}
