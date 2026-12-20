package dev.luthesca.mobile.feature.reader.manga.loader

import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.util.concurrent.ConcurrentHashMap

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
    private val okHttpClient: OkHttpClient,
    private val credentialsStore: ServerCredentialsStore,
    private val cacheDir: File,
    private val maxEdgeHint: Int? = null,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val activeJobs = ConcurrentHashMap<Int, Job>()
    private val prefetchSemaphore = Semaphore(3)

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

    private fun downloadPage(page: MangaPage) {
        val baseUrl = credentialsStore.cachedUrl?.trimEnd('/') ?: run {
            page.state.value = PageLoadState.Error("Server disconnected")
            return
        }
        val targetFile = File(cacheDir, "${workId}_p${page.index}_${maxEdgeHint ?: 0}.img")
        if (targetFile.exists() && targetFile.length() > 0L) {
            page.state.value = PageLoadState.Ready(targetFile, isAnimatedMime(page.mime))
            return
        }

        page.state.value = PageLoadState.Loading(0f)
        val url = buildString {
            append("$baseUrl/api/v1/works/$workId/pages/${page.index}")
            if (maxEdgeHint != null && maxEdgeHint > 0) {
                append("?max_edge=$maxEdgeHint")
            }
        }
        val req = Request.Builder().url(url).get().build()
        runCatching {
            okHttpClient.newCall(req).execute().use { resp ->
                if (!resp.isSuccessful) {
                    error("HTTP ${resp.code} loading page ${page.number}")
                }
                val body = resp.body ?: error("Empty page response")
                val tmp = File(cacheDir, "${targetFile.name}.tmp")
                cacheDir.mkdirs()
                body.byteStream().use { input ->
                    tmp.outputStream().use { output ->
                        input.copyTo(output)
                    }
                }
                tmp.renameTo(targetFile)
                val contentType = resp.header("Content-Type") ?: page.mime
                page.state.value = PageLoadState.Ready(targetFile, isAnimatedMime(contentType))
            }
        }.onFailure { err ->
            if (err is kotlinx.coroutines.CancellationException) {
                if (page.state.value is PageLoadState.Loading) {
                    page.state.value = PageLoadState.Queue
                }
                throw err
            }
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
