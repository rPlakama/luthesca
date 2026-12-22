package dev.luthesca.mobile.feature.reader.manga.loader

import android.net.Uri
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import okhttp3.Call
import okhttp3.Call.Factory as CallFactory
import okhttp3.Callback
import okhttp3.Request
import okhttp3.Response
import java.io.File
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/**
 * Mihon-inspired sliding-window page loader tailored for Luthesca's `/api/v1/works/{id}/pages/{idx}`:
 * - Priority order: `[current]`, `[current + 1]`, `[current - 1]`, `[current + 2..+5]`, `[current - 2]`.
 * - Current page always gets immediate priority; prefetches are concurrency-capped to stay
 *   comfortably under Luthesca's rolling-minute rate limit.
 * - Cancels in-flight requests outside the active window and resets cancelled pages back to `Queue`.
 * - Caches page bytes on disk in [cacheDir] so revisiting a page is instant.
 */
class LuthescaPageLoader(
    private val workId: String,
    private val pages: List<MangaPage>,
    private val callFactory: CallFactory,
    private val credentialsStore: ServerCredentialsStore,
    private val cacheDir: File,
    private val maxEdgeHint: Int? = null,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val activeJobs = ConcurrentHashMap<Int, Job>()
    private val prefetchSemaphore = Semaphore(3)

    // W0-M3 hardening: never interpolate a raw work ID into a cache path or request URL.
    private val encodedWorkId: String = Uri.encode(workId)
    private val safeWorkId: String = if (workId.all { it.isLetterOrDigit() || it == '-' || it == '_' || it == '.' }) {
        workId
    } else {
        workId.replace(Regex("[^A-Za-z0-9._-]"), "_").take(80) + "_" + workId.hashCode().toUInt().toString(16)
    }

    private fun targetFileFor(page: MangaPage): File =
        File(cacheDir, "${safeWorkId}_p${page.index}_${maxEdgeHint ?: 0}.img")

    @Volatile
    private var recycled = false

    fun onPageSelected(index: Int) {
        if (recycled || pages.isEmpty()) return
        val order = computePriorityOrder(index, pages.size)
        val allowed = order.toSet()

        // Cancel jobs outside the active sliding window
        activeJobs.entries.forEach { (idx, job) ->
            if (idx !in allowed) {
                job.cancel()
                activeJobs.remove(idx)
                pages.getOrNull(idx)?.let { p ->
                    if (p.state.value is PageLoadState.Loading) {
                        p.state.value = PageLoadState.Queue
                    }
                }
            }
        }

        order.forEachIndexed { priority, pageIdx ->
            val page = pages.getOrNull(pageIdx) ?: return@forEachIndexed
            if (page.state.value is PageLoadState.Ready) return@forEachIndexed
            launchLoad(page, highPriority = priority == 0)
        }
    }

    fun retryPage(page: MangaPage) {
        if (recycled) return
        activeJobs.remove(page.index)?.cancel()
        // Evict cached bytes: a decode failure usually means the cached file is corrupt/truncated,
        // so retry must re-download instead of returning the same bad file from cache.
        runCatching { targetFileFor(page).delete() }
        page.state.value = PageLoadState.Queue
        launchLoad(page, highPriority = true)
    }

    private fun launchLoad(page: MangaPage, highPriority: Boolean) {
        if (activeJobs[page.index]?.isActive == true) return
        val job = scope.launch {
            try {
                if (highPriority) {
                    downloadPage(page)
                } else {
                    prefetchSemaphore.withPermit { downloadPage(page) }
                }
            } finally {
                activeJobs.remove(page.index)
            }
        }
        activeJobs[page.index] = job
    }

    private val downloadsSincePrune = AtomicInteger(0)

    private suspend fun downloadPage(page: MangaPage) {
        val baseUrl = credentialsStore.cachedUrl?.trimEnd('/') ?: run {
            page.state.value = PageLoadState.Error("Server disconnected")
            return
        }
        val targetFile = targetFileFor(page)
        if (targetFile.exists() && targetFile.length() > 0L) {
            targetFile.setLastModified(System.currentTimeMillis())
            page.state.value = PageLoadState.Ready(targetFile, isAnimatedMime(page.mime))
            return
        }

        page.state.value = PageLoadState.Loading(0f)
        val url = buildString {
            append("$baseUrl/api/v1/works/$encodedWorkId/pages/${page.index}")
            if (maxEdgeHint != null && maxEdgeHint > 0) {
                append("?max_edge=$maxEdgeHint")
            }
        }
        val req = Request.Builder().url(url).get().build()
        val tmp = File(cacheDir, "${targetFile.name}.${System.nanoTime()}.tmp")
        try {
            val call = callFactory.newCall(req)
            val resp = suspendCancellableCoroutine<Response> { cont ->
                cont.invokeOnCancellation { call.cancel() }
                call.enqueue(object : Callback {
                    override fun onFailure(call: Call, e: IOException) {
                        if (cont.isActive) cont.resumeWithException(e)
                    }
                    override fun onResponse(call: Call, response: Response) {
                        if (cont.isActive) {
                            cont.resume(response)
                        } else {
                            response.close()
                        }
                    }
                })
            }
            resp.use { r ->
                if (!r.isSuccessful) {
                    error("HTTP ${r.code} loading page ${page.number}")
                }
                val body = r.body ?: error("Empty page response")
                cacheDir.mkdirs()
                val ctx = currentCoroutineContext()
                body.byteStream().use { input ->
                    tmp.outputStream().use { output ->
                        val buf = ByteArray(16 * 1024)
                        while (true) {
                            ctx.ensureActive()
                            val n = input.read(buf)
                            if (n < 0) break
                            output.write(buf, 0, n)
                        }
                    }
                }
                if (!tmp.renameTo(targetFile)) {
                    if (!targetFile.exists() || targetFile.length() == 0L) {
                        tmp.copyTo(targetFile, overwrite = true)
                    }
                    tmp.delete()
                }
                val contentType = r.header("Content-Type") ?: page.mime
                page.state.value = PageLoadState.Ready(targetFile, isAnimatedMime(contentType))
                if (downloadsSincePrune.incrementAndGet() % 20 == 0) {
                    pruneCacheDir(cacheDir)
                }
            }
        } catch (err: CancellationException) {
            tmp.delete()
            if (page.state.value is PageLoadState.Loading) {
                page.state.value = PageLoadState.Queue
            }
            throw err
        } catch (err: Throwable) {
            tmp.delete()
            page.state.value = PageLoadState.Error(err.localizedMessage ?: "Failed to load page")
        }
    }

    fun recycle() {
        recycled = true
        scope.cancel()
        activeJobs.clear()
    }

    companion object {
        const val PREFETCH_AHEAD = 5
        const val PREFETCH_BEHIND = 2
        private const val MAX_DISK_CACHE_BYTES = 256L * 1024L * 1024L

        fun pruneCacheDir(dir: File, maxBytes: Long = MAX_DISK_CACHE_BYTES) {
            val files = dir.listFiles() ?: return
            var total = 0L
            for (f in files) {
                if (f.name.endsWith(".tmp")) {
                    f.delete()
                } else {
                    total += f.length()
                }
            }
            if (total <= maxBytes) return
            val sorted = files
                .filter { it.isFile && !it.name.endsWith(".tmp") }
                .sortedBy { it.lastModified() }
            val target = (maxBytes * 3L) / 4L
            for (f in sorted) {
                if (total <= target) break
                val len = f.length()
                if (f.delete()) {
                    total -= len
                }
            }
        }

        /**
         * Pure priority window helper: `[cur]`, `[cur + 1]`, `[cur - 1]`, `[cur + 2..+5]`, `[cur - 2]`.
         */
        fun computePriorityOrder(currentIndex: Int, totalPages: Int): List<Int> {
            if (totalPages <= 0) return emptyList()
            val cur = currentIndex.coerceIn(0, totalPages - 1)
            val result = ArrayList<Int>(1 + PREFETCH_AHEAD + PREFETCH_BEHIND)
            result += cur
            if (cur + 1 < totalPages) result += cur + 1
            if (cur - 1 >= 0) result += cur - 1
            for (offset in 2..PREFETCH_AHEAD) {
                if (cur + offset < totalPages) result += cur + offset
            }
            for (offset in 2..PREFETCH_BEHIND) {
                if (cur - offset >= 0) result += cur - offset
            }
            return result
        }

        private fun isAnimatedMime(mime: String?): Boolean {
            val lower = mime?.lowercase().orEmpty()
            return lower.contains("gif") || lower.contains("apng")
        }
    }
}
