package dev.luthesca.mobile.core.network

import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okio.Timeout
import java.io.IOException
import java.time.LocalDateTime
import java.time.ZoneOffset
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeFormatterBuilder
import java.time.temporal.ChronoField
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

const val PLACEHOLDER_BASE_URL = "http://luthesca.local/"

/**
 * Rewrites placeholder Retrofit URLs (`http://luthesca.local/...`) to the user's configured
 * self-hosted Luthesca server URL, preserving path segments and query parameters.
 */
class DynamicBaseUrlInterceptor(
    private val store: ServerCredentialsStore,
) : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response {
        val original = chain.request()
        if (original.url.host != "luthesca.local") {
            return chain.proceed(original)
        }
        val activeBase = store.cachedUrl?.toHttpUrlOrNull()
            ?: throw IOException("No Luthesca server configured")

        val baseSegments = activeBase.pathSegments.filter { it.isNotEmpty() }
        val reqSegments = original.url.pathSegments.filter { it.isNotEmpty() }

        val newUrlBuilder = activeBase.newBuilder()
            .encodedPath("/")
        for (seg in baseSegments + reqSegments) {
            newUrlBuilder.addPathSegment(seg)
        }
        for (i in 0 until original.url.querySize) {
            newUrlBuilder.addQueryParameter(
                original.url.queryParameterName(i),
                original.url.queryParameterValue(i),
            )
        }

        val rewritten = original.newBuilder()
            .url(newUrlBuilder.build())
            .build()
        return chain.proceed(rewritten)
    }
}

/** Strict origin comparison `(scheme, host, port)` used to scope Bearer credentials. */
internal fun isSameOrigin(requestUrl: HttpUrl, configuredUrl: HttpUrl?): Boolean {
    if (configuredUrl == null) return false
    return requestUrl.scheme.equals(configuredUrl.scheme, ignoreCase = true) &&
        requestUrl.host.equals(configuredUrl.host, ignoreCase = true) &&
        requestUrl.port == configuredUrl.port
}

/**
 * Attaches `Authorization: Bearer <token>` **only** when the request origin exactly matches
 * the configured Luthesca server origin `(scheme, host, port)`, and always removes any
 * `Cookie` header so Luthesca never rejects mixed credentials with `400 invalid_request`.
 *
 * Third-party image hosts, subdomains, and different ports never receive the API key. An
 * explicit `Authorization` header on a non-matching origin is stripped as well.
 */
class BearerAuthInterceptor(
    private val tokenProvider: () -> String?,
    private val configuredBaseUrlProvider: () -> String?,
) : Interceptor {
    constructor(store: ServerCredentialsStore) : this(
        tokenProvider = { store.cachedToken },
        configuredBaseUrlProvider = { store.cachedUrl },
    )

    override fun intercept(chain: Interceptor.Chain): Response {
        val original = chain.request()
        val builder = original.newBuilder()
            .removeHeader("Cookie")
        val configuredOrigin = configuredBaseUrlProvider()?.toHttpUrlOrNull()
        if (!isSameOrigin(original.url, configuredOrigin)) {
            // Never leak the Bearer key to non-matching origins (image CDNs, subdomains,
            // other ports/schemes) or to requests made before a server is configured.
            builder.removeHeader("Authorization")
        } else if (original.header("Authorization") == null) {
            val token = tokenProvider()
            if (!token.isNullOrBlank()) {
                builder.header("Authorization", "Bearer ${token.trim()}")
            }
        }
        return chain.proceed(builder.build())
    }
}

/**
 * Network-level defense in depth: strips `Authorization` from any request whose origin is
 * not the configured server, including redirect follow-ups (OkHttp re-runs network
 * interceptors for each hop). The application-level [BearerAuthInterceptor] already scopes
 * the header; this guard makes a cross-origin redirect leak impossible even if a caller
 * attaches its own `Authorization` header.
 */
class AuthorizationOriginGuard(
    private val configuredBaseUrlProvider: () -> String?,
) : Interceptor {
    constructor(store: ServerCredentialsStore) : this({ store.cachedUrl })

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        if (request.header("Authorization") == null) return chain.proceed(request)
        val configuredOrigin = configuredBaseUrlProvider()?.toHttpUrlOrNull()
        if (isSameOrigin(request.url, configuredOrigin)) return chain.proceed(request)
        return chain.proceed(request.newBuilder().removeHeader("Authorization").build())
    }
}

/**
 * Parses HTTP `Retry-After` values (RFC 9110): delta-seconds (`Retry-After: 5`) and
 * HTTP-date (`Retry-After: Sun, 06 Nov 1994 08:49:37 GMT`, plus obsolete RFC 850 and
 * asctime forms).
 */
object RetryAfter {
    private val RFC_1123: DateTimeFormatter = DateTimeFormatter.RFC_1123_DATE_TIME
    // RFC 850 uses a 2-digit year; appendValueReduced maps 70..99 → 1970..1999 and
    // 00..69 → 2000..2069 (the default `yy` pattern would map 94 → 2094 and then fail the
    // day-of-week consistency check).
    private val RFC_850: DateTimeFormatter = DateTimeFormatterBuilder()
        .parseCaseInsensitive()
        .appendPattern("EEEE, dd-MMM-")
        .appendValueReduced(ChronoField.YEAR, 2, 2, 1970)
        .appendPattern(" HH:mm:ss zzz")
        .toFormatter(Locale.US)
    private val ASCTIME: DateTimeFormatter =
        DateTimeFormatter.ofPattern("EEE MMM d HH:mm:ss yyyy", Locale.US)
    private val WHITESPACE: Regex = Regex("\\s+")

    /**
     * Returns the backoff delay in seconds, or `null` when [header] is absent/unparseable.
     * A date in the past clamps to `0` instead of going negative.
     */
    fun parseSeconds(header: String?, nowMillis: Long = System.currentTimeMillis()): Long? {
        val raw = header?.trim().orEmpty()
        if (raw.isEmpty()) return null
        raw.toLongOrNull()?.let { return it.coerceAtLeast(0L) }
        val targetMs = parseHttpDateMillis(raw) ?: return null
        val remainingMs = targetMs - nowMillis
        if (remainingMs <= 0L) return 0L
        // Round up so we never retry before the server's Retry-After instant.
        return (remainingMs + 999L) / 1000L
    }

    /** Parses an HTTP-date into epoch milliseconds, or `null` when malformed. */
    fun parseHttpDateMillis(raw: String): Long? {
        // asctime pads single-digit days with an extra space ("Sun Nov  6 …"); normalize
        // whitespace runs so the same patterns match every HTTP-date form.
        val text = raw.trim().replace(WHITESPACE, " ")
        if (text.isEmpty()) return null
        return try {
            ZonedDateTime.parse(text, RFC_1123).toInstant().toEpochMilli()
        } catch (_: Exception) {
            try {
                ZonedDateTime.parse(text, RFC_850).toInstant().toEpochMilli()
            } catch (_: Exception) {
                try {
                    LocalDateTime.parse(text, ASCTIME).toInstant(ZoneOffset.UTC).toEpochMilli()
                } catch (_: Exception) {
                    null
                }
            }
        }
    }
}

/**
 * Non-blocking `429` retry for Retrofit and other callers of [Call.Factory].
 *
 * The old `RateLimitRetryInterceptor` slept inside an OkHttp application interceptor, which
 * blocked an OkHttp dispatcher thread while holding a per-host slot. This factory instead:
 * - retries `429` responses up to [maxRetries] times (default 1),
 * - honors `Retry-After` delta-seconds and HTTP-date values, clamped to [maxRetryWaitMillis],
 * - schedules `enqueue()` retries on a dedicated daemon scheduler thread so no OkHttp
 *   dispatcher thread is blocked (the caller's coroutine simply stays suspended).
 *
 * `execute()` (synchronous callers such as download workers) necessarily waits on the
 * calling thread, which is not an OkHttp dispatcher thread.
 */
class RateLimitRetryingCallFactory(
    private val client: OkHttpClient,
    private val maxRetries: Int = 1,
    private val maxRetryWaitMillis: Long = 10_000L,
    private val scheduler: ScheduledExecutorService = defaultScheduler(),
    private val nowMillis: () -> Long = System::currentTimeMillis,
) : Call.Factory {

    override fun newCall(request: Request): Call = RetryingCall(this, request)

    internal fun newUnderlyingCall(request: Request): Call = client.newCall(request)

    internal fun retryDelayMillis(response: Response, attempt: Int): Long? {
        if (response.code != 429) return null
        if (attempt >= maxRetries) return null
        val retryAfterSecs = RetryAfter.parseSeconds(response.header("Retry-After"), nowMillis())
            ?: DEFAULT_RETRY_AFTER_SECONDS
        return (retryAfterSecs * 1000L).coerceIn(0L, maxRetryWaitMillis)
    }

    internal fun schedule(delayMillis: Long, task: () -> Unit) {
        scheduler.schedule(task, delayMillis, TimeUnit.MILLISECONDS)
    }

    companion object {
        const val DEFAULT_RETRY_AFTER_SECONDS = 2L
        private val sharedScheduler: ScheduledExecutorService by lazy {
            Executors.newSingleThreadScheduledExecutor { runnable ->
                Thread(runnable, "luthesca-retry").apply { isDaemon = true }
            }
        }

        internal fun defaultScheduler(): ScheduledExecutorService = sharedScheduler
    }
}

internal class RetryingCall(
    private val owner: RateLimitRetryingCallFactory,
    private val originalRequest: Request,
) : Call {
    private val executed = AtomicBoolean(false)
    private val canceled = AtomicBoolean(false)
    @Volatile
    private var current: Call? = null

    override fun request(): Request = originalRequest

    override fun execute(): Response {
        if (!executed.compareAndSet(false, true)) throw IllegalStateException("Already executed.")
        var attempt = 0
        while (true) {
            if (canceled.get()) throw IOException("Canceled")
            val call = owner.newUnderlyingCall(originalRequest)
            current = call
            val response = try {
                call.execute()
            } catch (e: IOException) {
                if (canceled.get()) throw IOException("Canceled", e) else throw e
            }
            val delayMillis = owner.retryDelayMillis(response, attempt)
            if (delayMillis == null) return response
            response.close()
            attempt += 1
            try {
                Thread.sleep(delayMillis)
            } catch (e: InterruptedException) {
                Thread.currentThread().interrupt()
                throw IOException("Interrupted during rate-limit backoff", e)
            }
        }
    }

    override fun enqueue(responseCallback: Callback) {
        if (!executed.compareAndSet(false, true)) throw IllegalStateException("Already executed.")
        enqueueAttempt(responseCallback, 0)
    }

    private fun enqueueAttempt(responseCallback: Callback, attempt: Int) {
        if (canceled.get()) {
            responseCallback.onFailure(this, IOException("Canceled"))
            return
        }
        val call = owner.newUnderlyingCall(originalRequest)
        current = call
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) {
                if (canceled.get()) {
                    responseCallback.onFailure(this@RetryingCall, IOException("Canceled", e))
                } else {
                    responseCallback.onFailure(this@RetryingCall, e)
                }
            }

            override fun onResponse(call: Call, response: Response) {
                val delayMillis = owner.retryDelayMillis(response, attempt)
                if (delayMillis == null) {
                    responseCallback.onResponse(this@RetryingCall, response)
                    return
                }
                response.close()
                if (canceled.get()) {
                    responseCallback.onFailure(this@RetryingCall, IOException("Canceled"))
                    return
                }
                try {
                    owner.schedule(delayMillis) {
                        if (canceled.get()) {
                            responseCallback.onFailure(this@RetryingCall, IOException("Canceled"))
                        } else {
                            enqueueAttempt(responseCallback, attempt + 1)
                        }
                    }
                } catch (e: RejectedExecutionException) {
                    responseCallback.onFailure(
                        this@RetryingCall,
                        IOException("Rate-limit retry scheduler unavailable", e),
                    )
                }
            }
        })
    }

    override fun cancel() {
        if (!canceled.compareAndSet(false, true)) return
        current?.cancel()
    }

    override fun isExecuted(): Boolean = executed.get()

    override fun isCanceled(): Boolean = canceled.get()

    override fun timeout(): Timeout = Timeout.NONE

    override fun clone(): Call = RetryingCall(owner, originalRequest)
}
