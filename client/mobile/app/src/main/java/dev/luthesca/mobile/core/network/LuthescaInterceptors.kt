package dev.luthesca.mobile.core.network

import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.Response
import java.io.IOException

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

/**
 * Attaches `Authorization: Bearer <token>` and explicitly removes any `Cookie` header so
 * Luthesca never rejects the request with `400 invalid_request` for mixed credentials.
 */
class BearerAuthInterceptor(
    private val store: ServerCredentialsStore,
) : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response {
        val original = chain.request()
        val token = store.cachedToken
        val builder = original.newBuilder()
            .removeHeader("Cookie")
        if (!token.isNullOrBlank() && original.header("Authorization") == null) {
            builder.header("Authorization", "Bearer $token")
        }
        return chain.proceed(builder.build())
    }
}

/**
 * Honors Luthesca's `429 rate_limited` `Retry-After` header (up to 1 bounded retry) so
 * bursts during fast paging never surface transient rate-limit failures to the user.
 */
class RateLimitRetryInterceptor : Interceptor {
    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        val response = chain.proceed(request)
        if (response.code != 429) return response

        val retryAfterSec = response.header("Retry-After")?.toLongOrNull()?.coerceIn(1L, 10L) ?: 2L
        response.close()
        try {
            Thread.sleep(retryAfterSec * 1000L)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            throw IOException("Interrupted during rate-limit backoff")
        }
        return chain.proceed(request)
    }
}
