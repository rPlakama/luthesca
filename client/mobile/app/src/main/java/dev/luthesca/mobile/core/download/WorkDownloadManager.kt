package dev.luthesca.mobile.core.download

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.LuthescaRepository
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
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
 * Respects the user's configured storage location from [ServerCredentialsStore.uiPrefsFlow]
 * (`EXTERNAL`, `INTERNAL`, or SAF `CUSTOM` folder).
 */
@Singleton
class WorkDownloadManager @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LuthescaRepository,
    private val store: ServerCredentialsStore,
    @Named("image") private val imageHttpClient: OkHttpClient,
    private val appScope: CoroutineScope,
) {
    private val _downloads = MutableStateFlow<Map<String, WorkDownloadState>>(emptyMap())
    val downloads: StateFlow<Map<String, WorkDownloadState>> = _downloads.asStateFlow()

    private val activeJobs = ConcurrentHashMap<String, Job>()
    private val concurrency = Semaphore(2)

    suspend fun resolveBaseDir(): File {
        val prefs = store.uiPrefsFlow.first()
        val dir = when (prefs.downloadStorageMode) {
            "INTERNAL" -> File(context.filesDir, "downloads")
            else -> context.getExternalFilesDir("downloads") ?: File(context.filesDir, "downloads")
        }
        if (!dir.exists()) dir.mkdirs()
        return dir
    }

    fun refreshDownloadedState(workIds: List<String>) {
        if (workIds.isEmpty()) return
        appScope.launch(Dispatchers.IO) {
            val baseDir = resolveBaseDir()
            val updates = mutableMapOf<String, WorkDownloadState>()
            for (id in workIds) {
                if (activeJobs[id]?.isActive == true) continue
                val workDir = File(baseDir, "work_$id")
                val marker = File(workDir, ".complete")
                if (marker.exists()) {
                    val bytes = workDir.walkTopDown().filter { it.isFile }.sumOf { it.length() }
                    updates[id] = WorkDownloadState.Downloaded(bytes)
                } else {
                    updates[id] = WorkDownloadState.Idle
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
            val baseDir = resolveBaseDir()
            File(baseDir, "work_$workId").deleteRecursively()
            _downloads.update { it + (workId to WorkDownloadState.Idle) }
        }
    }

    private suspend fun performDownload(work: WorkSummaryDto) = withContext(Dispatchers.IO) {
        val workId = work.effectiveId
        val prefs = store.uiPrefsFlow.first()
        val baseDir = resolveBaseDir()
        val workDir = File(baseDir, "work_$workId").apply { mkdirs() }
        val customTreeUri = prefs.downloadTreeUri?.takeIf { prefs.downloadStorageMode == "CUSTOM" }
            ?.let { runCatching { Uri.parse(it) }.getOrNull() }

        val baseUrl = store.cachedUrl?.trimEnd('/')
            ?: error("Server disconnected")

        if (work.isFixedPage) {
            val manifest = repository.pageManifest(workId)
            val total = manifest.pages.size.coerceAtLeast(manifest.pageCount).coerceAtLeast(1)
            _downloads.update { it + (workId to WorkDownloadState.Downloading(0, total)) }
            val pageCacheDir = File(context.cacheDir, "manga_pages").apply { mkdirs() }
            val customWorkDirUri = customTreeUri?.let { createSafSubdir(it, sanitizeFileName(work.title)) }

            for (idx in 0 until total) {
                if (!isActive) throw CancellationException("Download cancelled")
                val outFile = File(workDir, "p${idx}.img")
                if (!outFile.exists() || outFile.length() == 0L) {
                    val req = Request.Builder()
                        .url("$baseUrl/api/v1/works/$workId/pages/$idx")
                        .get()
                        .build()
                    imageHttpClient.newCall(req).execute().use { resp ->
                        if (!resp.isSuccessful) error("HTTP ${resp.code} on page ${idx + 1}")
                        val body = resp.body ?: error("Empty response on page ${idx + 1}")
                        val bytes = body.bytes()
                        outFile.writeBytes(bytes)
                        // Also seed reader cache so MangaReaderScreen opens offline instantly.
                        val cacheMirror = File(pageCacheDir, "${workId}_p${idx}_0.img")
                        if (!cacheMirror.exists()) {
                            runCatching { cacheMirror.writeBytes(bytes) }
                        }
                        if (customWorkDirUri != null) {
                            val mime = resp.header("Content-Type") ?: "image/jpeg"
                            writeSafFile(customWorkDirUri, "page_${idx + 1}", mime, bytes)
                        }
                    }
                }
                _downloads.update { it + (workId to WorkDownloadState.Downloading(idx + 1, total)) }
            }
        } else {
            val detail = repository.workDetail(workId)
            val total = detail.chapters.size.coerceAtLeast(detail.chapterCount).coerceAtLeast(1)
            _downloads.update { it + (workId to WorkDownloadState.Downloading(0, total)) }
            val customWorkDirUri = customTreeUri?.let { createSafSubdir(it, sanitizeFileName(work.title)) }

            for (idx in 1..total) {
                if (!isActive) throw CancellationException("Download cancelled")
                val parsed = repository.parsedChapter(workId, idx)
                val chapterFile = File(workDir, "ch_${idx}.txt")
                val text = buildString {
                    appendLine(parsed.title)
                    appendLine()
                    parsed.blocks.forEach { block ->
                        appendLine(block.toString())
                    }
                }
                chapterFile.writeText(text)
                if (customWorkDirUri != null) {
                    writeSafFile(customWorkDirUri, "chapter_${idx}.txt", "text/plain", text.toByteArray())
                }
                _downloads.update { it + (workId to WorkDownloadState.Downloading(idx, total)) }
            }
        }

        File(workDir, ".complete").writeText(System.currentTimeMillis().toString())
        val totalBytes = workDir.walkTopDown().filter { it.isFile }.sumOf { it.length() }
        _downloads.update { it + (workId to WorkDownloadState.Downloaded(totalBytes)) }
    }

    private fun createSafSubdir(treeUri: Uri, name: String): Uri? = runCatching {
        val docId = DocumentsContract.getTreeDocumentId(treeUri)
        val parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
        DocumentsContract.createDocument(
            context.contentResolver,
            parentDocUri,
            DocumentsContract.Document.MIME_TYPE_DIR,
            name,
        )
    }.getOrNull()

    private fun writeSafFile(dirUri: Uri, name: String, mime: String, bytes: ByteArray) {
        runCatching {
            val fileUri = DocumentsContract.createDocument(context.contentResolver, dirUri, mime, name)
                ?: return
            context.contentResolver.openOutputStream(fileUri)?.use { it.write(bytes) }
        }
    }

    private fun sanitizeFileName(raw: String): String =
        raw.replace(Regex("[^a-zA-Z0-9._ -]"), "_").trim().ifBlank { "luthesca_work" }.take(64)
}
