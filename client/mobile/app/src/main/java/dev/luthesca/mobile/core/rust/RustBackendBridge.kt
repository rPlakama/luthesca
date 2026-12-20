package dev.luthesca.mobile.core.rust

/**
 * Low-level JNI bridge into `libluthesca_core.so` (Rust).
 *
 * Uses coarse-grained JSON/UTF-8 boundaries to avoid per-item JNI object churn.
 * Gracefully sets [isLoaded] = false on host JVM unit tests where Android `.so` binaries are absent.
 */
object RustBackendBridge {

    val isLoaded: Boolean = try {
        System.loadLibrary("luthesca_core")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    @JvmStatic
    external fun nativeInit(dbPath: String, baseUrl: String, apiKey: String): String

    @JvmStatic
    external fun nativeUpdateAuth(baseUrl: String, apiKey: String)

    @JvmStatic
    external fun nativeFetchJson(
        path: String,
        category: String,
        ttlSecs: Long,
        forceRefresh: Boolean,
    ): String

    @JvmStatic
    external fun nativeParseNovelHtml(
        source: String,
        workId: String,
        chapterIdx: Int,
        title: String,
        html: String,
        blocksJson: String,
        baseUrl: String,
        etag: String,
    ): String

    @JvmStatic
    external fun nativeFetchAndParseChapter(
        source: String,
        workId: String,
        chapterIdx: Int,
        forceRefresh: Boolean,
    ): String

    @JvmStatic
    external fun nativeGetCachedChapter(
        source: String,
        workId: String,
        chapterIdx: Int,
    ): String?

    @JvmStatic
    external fun nativeInvalidatePrefix(prefix: String): Long

    @JvmStatic
    external fun nativeCacheStats(): String

    @JvmStatic
    external fun nativeClearCache(category: String): Long

    @JvmStatic
    external fun nativePruneCache(): Long
}
