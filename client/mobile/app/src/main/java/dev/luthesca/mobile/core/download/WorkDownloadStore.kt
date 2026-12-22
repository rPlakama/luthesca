package dev.luthesca.mobile.core.download

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import dagger.hilt.android.qualifiers.ApplicationContext
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.rust.ParsedNovelChapter
import dev.luthesca.mobile.core.rust.RustBackend
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.security.MessageDigest
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Resolved download storage target.
 *
 * `CUSTOM` (SAF) writes **only** to the user-picked tree URI — it never mirrors files into
 * app-internal/external `work_*` directories (the previous duplication bug). `EXTERNAL` /
 * `INTERNAL` use a single local app directory.
 */
sealed interface DownloadLocation {
    val mode: String

    data class Local(val baseDir: File, override val mode: String) : DownloadLocation
    data class Saf(val treeUri: Uri, override val mode: String) : DownloadLocation
}

/**
 * Shared storage layer for offline downloads (`WorkDownloadManager`) and offline reading
 * (`LuthescaRepository.parsedChapter`).
 *
 * Responsibilities:
 * - Resolve the configured storage mode once (`EXTERNAL`, `INTERNAL`, or SAF `CUSTOM`),
 *   falling back to external app storage only when a custom tree URI is missing or its
 *   persisted permission was revoked.
 * - Collision-safe, path-traversal-safe file naming: every work directory and page file
 *   name is sanitized and carries a SHA-256 suffix of the raw id, so hostile/odd work ids
 *   can never escape the downloads directory and two works can never collide.
 * - Structured JSON chapters (`RustParsedChapterDto`) written by the download manager and
 *   decoded by offline fallback reads.
 * - SAF child lookup/create/read/delete helpers so `CUSTOM` works without a local mirror.
 */
@Singleton
class WorkDownloadStore @Inject constructor(
    @ApplicationContext private val context: Context,
    private val store: ServerCredentialsStore,
    private val rustBackend: RustBackend,
) {

    suspend fun resolveLocation(): DownloadLocation {
        val prefs = store.uiPrefsFlow.first()
        return when (prefs.downloadStorageMode) {
            "INTERNAL" -> DownloadLocation.Local(
                baseDir = File(context.filesDir, "downloads").ensureDirectory(),
                mode = "INTERNAL",
            )
            "CUSTOM" -> {
                val treeUri = prefs.downloadTreeUri
                    ?.takeIf { it.isNotBlank() }
                    ?.let { runCatching { Uri.parse(it) }.getOrNull() }
                    ?.takeIf { canUseTree(it) }
                if (treeUri != null) {
                    DownloadLocation.Saf(treeUri, "CUSTOM")
                } else {
                    externalLocation()
                }
            }
            else -> externalLocation()
        }
    }

    private fun externalLocation(): DownloadLocation.Local = DownloadLocation.Local(
        baseDir = (context.getExternalFilesDir("downloads") ?: File(context.filesDir, "downloads"))
            .ensureDirectory(),
        mode = "EXTERNAL",
    )

    private fun canUseTree(treeUri: Uri): Boolean = runCatching {
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, rootId)
        context.contentResolver.query(
            childrenUri,
            arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
            null,
            null,
            null,
        )?.use { it.moveToFirst() } != null
    }.getOrDefault(false)

    // ── Local file naming ────────────────────────────────────────────────────────────────────

    /** Work directory for local storage; sanitized + SHA-256 suffix for collision safety. */
    fun workDir(baseDir: File, workId: String): File = File(baseDir, workDirName(workId))

    /** Pre-hardening directory name (`work_<sanitized>`), kept readable for existing downloads. */
    fun legacyWorkDir(baseDir: File, workId: String): File =
        File(baseDir, "work_${legacySanitize(workId)}")

    fun chapterFile(workDir: File, chapterIdx: Int): File = File(workDir, chapterFileName(chapterIdx))

    fun pageFile(workDir: File, workId: String, pageIdx: Int): File =
        File(workDir, pageFileName(workId, pageIdx))

    fun completeMarker(workDir: File): File = File(workDir, COMPLETE_MARKER)

    /**
     * Reader cache mirror path for offline-instantly-openable pages. Uses the legacy
     * `<workId>_p<idx>_0.img` shape when [workId] is a safe path token so the reader cache
     * hits unchanged; unsafe ids are sanitized to prevent path traversal in `cacheDir`.
     */
    fun pageMirrorFile(cacheDir: File, workId: String, pageIdx: Int): File {
        val stem = if (SAFE_PATH_TOKEN.matches(workId) && !workId.contains("..")) {
            workId
        } else {
            sanitizeFileName(workId)
        }
        return File(cacheDir, "${stem}_p${pageIdx}_0.img")
    }

    // ── Download state / offline reads ─────────────────────────────────────────────────────

    /**
     * Returns the on-disk byte size when [workId] has a complete download in the currently
     * configured location, or `null` when it is absent.
     */
    suspend fun completedSizeBytes(workId: String): Long? = withContext(Dispatchers.IO) {
        when (val location = resolveLocation()) {
            is DownloadLocation.Local -> {
                val dir = workDir(location.baseDir, workId)
                val marker = completeMarker(dir)
                if (marker.isFile) {
                    dir.walkTopDown().filter { it.isFile }.sumOf { it.length() }
                } else {
                    // Pre-hardening `work_<id>/ch_*.txt` downloads are intentionally not
                    // reported as complete: they store lossy `block.toString()` text that the
                    // offline JSON reader cannot decode. They are cleaned up by deleteDownload
                    // and the work can simply be re-downloaded into the new hashed layout.
                    null
                }
            }
            is DownloadLocation.Saf -> {
                if (safHasCompleteMarker(location.treeUri, workId)) {
                    safTreeSizeBytes(location.treeUri, workId)
                } else {
                    null
                }
            }
        }
    }

    /** Deletes any local or SAF download for [workId] across both new and legacy layouts. */
    suspend fun deleteDownload(workId: String) = withContext(Dispatchers.IO) {
        when (val location = resolveLocation()) {
            is DownloadLocation.Local -> {
                runCatching { workDir(location.baseDir, workId).deleteRecursively() }
                runCatching { legacyWorkDir(location.baseDir, workId).deleteRecursively() }
            }
            is DownloadLocation.Saf -> deleteSafWorkDir(location.treeUri, workId)
        }
        Unit
    }

    /**
     * Reads a downloaded chapter as structured JSON from the configured location and decodes
     * it into [ParsedNovelChapter]. Returns `null` when the chapter is not downloaded or the
     * stored JSON is unreadable (so callers can fall back to the network path).
     */
    suspend fun readDownloadedChapter(workId: String, chapterIdx: Int): ParsedNovelChapter? =
        withContext(Dispatchers.IO) {
            val raw = when (val location = resolveLocation()) {
                is DownloadLocation.Local -> {
                    val file = chapterFile(workDir(location.baseDir, workId), chapterIdx)
                    if (!file.isFile) return@withContext null
                    runCatching { file.readText() }.getOrNull()
                }
                is DownloadLocation.Saf -> readSafText(
                    treeUri = location.treeUri,
                    dirName = workDirName(workId),
                    fileName = chapterFileName(chapterIdx),
                )
            } ?: return@withContext null
            rustBackend.decodeParsedChapter(raw)
        }

    // ── SAF helpers (CUSTOM storage) ───────────────────────────────────────────────────────

    /** Finds or creates the SAF work directory; returns its document URI, or `null` on failure. */
    fun ensureSafWorkDir(treeUri: Uri, workId: String): Uri? = runCatching {
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val dirName = workDirName(workId)
        val existing = findSafChild(treeUri, rootId, dirName)
        val dirId = existing ?: run {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, rootId)
            val created = DocumentsContract.createDocument(
                context.contentResolver,
                parentUri,
                DocumentsContract.Document.MIME_TYPE_DIR,
                dirName,
            ) ?: return@runCatching null
            DocumentsContract.getDocumentId(created)
        }
        DocumentsContract.buildDocumentUriUsingTree(treeUri, dirId)
    }.getOrNull()

    /** Writes (or replaces) [name] inside the SAF directory [dirUri]. Returns success. */
    fun writeSafFile(
        treeUri: Uri,
        dirUri: Uri,
        name: String,
        mime: String,
        bytes: ByteArray,
    ): Boolean = runCatching {
        val dirId = DocumentsContract.getDocumentId(dirUri)
        findSafChild(treeUri, dirId, name)?.let { oldId ->
            runCatching {
                DocumentsContract.deleteDocument(
                    context.contentResolver,
                    DocumentsContract.buildDocumentUriUsingTree(treeUri, oldId),
                )
            }
        }
        val fileUri = DocumentsContract.createDocument(
            context.contentResolver,
            dirUri,
            mime,
            name,
        ) ?: return@runCatching false
        context.contentResolver.openOutputStream(fileUri)?.use { stream ->
            stream.write(bytes)
            stream.flush()
        } ?: return@runCatching false
        true
    }.getOrDefault(false)

    private fun safHasCompleteMarker(treeUri: Uri, workId: String): Boolean = runCatching {
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val dirId = findSafChild(treeUri, rootId, workDirName(workId)) ?: return@runCatching false
        findSafChild(treeUri, dirId, COMPLETE_MARKER) != null
    }.getOrDefault(false)

    private fun safTreeSizeBytes(treeUri: Uri, workId: String): Long = runCatching {
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val dirId = findSafChild(treeUri, rootId, workDirName(workId)) ?: return@runCatching 0L
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, dirId)
        var total = 0L
        context.contentResolver.query(
            childrenUri,
            arrayOf(
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_SIZE,
            ),
            null,
            null,
            null,
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                if (!cursor.isNull(1)) total += cursor.getLong(1)
            }
        }
        total
    }.getOrDefault(0L)

    private fun deleteSafWorkDir(treeUri: Uri, workId: String) {
        runCatching {
            val rootId = DocumentsContract.getTreeDocumentId(treeUri)
            val dirId = findSafChild(treeUri, rootId, workDirName(workId)) ?: return@runCatching
            // Delete children first; some DocumentsProviders do not recurse on directory delete.
            val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, dirId)
            val childIds = mutableListOf<String>()
            context.contentResolver.query(
                childrenUri,
                arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                null,
                null,
                null,
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    cursor.getString(0)?.let { childIds += it }
                }
            }
            for (childId in childIds) {
                runCatching {
                    DocumentsContract.deleteDocument(
                        context.contentResolver,
                        DocumentsContract.buildDocumentUriUsingTree(treeUri, childId),
                    )
                }
            }
            runCatching {
                DocumentsContract.deleteDocument(
                    context.contentResolver,
                    DocumentsContract.buildDocumentUriUsingTree(treeUri, dirId),
                )
            }
        }
    }

    private fun readSafText(
        treeUri: Uri,
        dirName: String,
        fileName: String,
        maxBytes: Int = MAX_SAF_TEXT_BYTES,
    ): String? = runCatching {
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val dirId = findSafChild(treeUri, rootId, dirName) ?: return@runCatching null
        val fileId = findSafChild(treeUri, dirId, fileName) ?: return@runCatching null
        val fileUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, fileId)
        context.contentResolver.openInputStream(fileUri)?.use { input ->
            val out = ByteArrayOutputStream()
            val buffer = ByteArray(16 * 1024)
            var total = 0
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                total += read
                if (total > maxBytes) return@use null
                out.write(buffer, 0, read)
            }
            String(out.toByteArray(), Charsets.UTF_8)
        }
    }.getOrNull()

    private fun findSafChild(treeUri: Uri, parentDocId: String, name: String): String? {
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        return runCatching {
            var found: String? = null
            context.contentResolver.query(
                childrenUri,
                arrayOf(
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                ),
                null,
                null,
                null,
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    if (cursor.getString(1) == name) {
                        found = cursor.getString(0)
                        break
                    }
                }
            }
            found
        }.getOrNull()
    }

    companion object {
        const val COMPLETE_MARKER = ".complete"
        private const val HASH_SUFFIX_LEN = 12
        private const val MAX_SAF_TEXT_BYTES = 32 * 1024 * 1024
        private const val SAFE_PATH_TOKEN_PATTERN = "^[A-Za-z0-9._-]{1,80}$"
        private val SAFE_PATH_TOKEN = Regex(SAFE_PATH_TOKEN_PATTERN)

        /** Sanitizes a raw name into a safe single path segment (no separators or traversal). */
        fun sanitizeFileName(raw: String, maxLength: Int = 64): String =
            raw.replace(UNSAFE_FILE_CHARS, "_")
                .trim()
                .trim('.')
                .replace("..", "_")
                .trim('_', '.', ' ')
                .ifBlank { "luthesca_work" }
                .take(maxLength)

        /** Pre-hardening sanitizer kept verbatim so legacy `work_<id>` directories still resolve. */
        private fun legacySanitize(raw: String): String =
            raw.replace(UNSAFE_FILE_CHARS, "_").trim().ifBlank { "luthesca_work" }.take(64)

        /** Collision-safe work directory name: `work_<sanitized>_<sha256-prefix>`. */
        fun workDirName(workId: String): String {
            val stem = sanitizeFileName(workId, 48)
            return "work_${stem}_${sha256Hex(workId).take(HASH_SUFFIX_LEN)}"
        }

        /** Chapter file name (`ch_<idx>.json`, structured `RustParsedChapterDto` JSON). */
        fun chapterFileName(chapterIdx: Int): String = "ch_${chapterIdx}.json"

        /** Collision-safe page file name: `p<idx>_<sha256-prefix>.img`. */
        fun pageFileName(workId: String, pageIdx: Int): String {
            val hash = sha256Hex("work:$workId:page:$pageIdx").take(8)
            return "p${pageIdx}_$hash.img"
        }

        /** Lower-case SHA-256 hex digest of a UTF-8 string. */
        fun sha256Hex(raw: String): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(raw.toByteArray(Charsets.UTF_8))
            val hex = CharArray(digest.size * 2)
            for ((index, byte) in digest.withIndex()) {
                val value = byte.toInt() and 0xFF
                hex[index * 2] = HEX_CHARS[value ushr 4]
                hex[index * 2 + 1] = HEX_CHARS[value and 0x0F]
            }
            return String(hex)
        }

        private val UNSAFE_FILE_CHARS = Regex("[^a-zA-Z0-9._ -]")
        private const val HEX_CHARS = "0123456789abcdef"
    }
}

private fun File.ensureDirectory(): File {
    if (!exists()) mkdirs()
    return this
}
