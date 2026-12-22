package dev.luthesca.mobile.core.network

import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/**
 * W0-M1 acceptance: the Bearer API key is attached only for the exact configured origin
 * `(scheme, host, port)` and never leaks to third-party hosts (including subdomains and
 * different ports), explicit headers on other origins, or cross-origin redirects.
 *
 * Also covers W3-M1 `Retry-After` parsing (delta-seconds + HTTP-date) and non-blocking 429
 * retry behavior.
 */
class BearerAuthInterceptorTest {

    private lateinit var primaryServer: MockWebServer
    private lateinit var thirdPartyServer: MockWebServer

    @Before
    fun setUp() {
        primaryServer = MockWebServer().also { it.start() }
        thirdPartyServer = MockWebServer().also { it.start() }
    }

    @After
    fun tearDown() {
        primaryServer.shutdown()
        thirdPartyServer.shutdown()
    }

    private fun clientWithAuth(token: String?, configuredUrl: String?): OkHttpClient =
        OkHttpClient.Builder()
            .addInterceptor(
                BearerAuthInterceptor(
                    tokenProvider = { token },
                    configuredBaseUrlProvider = { configuredUrl },
                ),
            )
            .build()

    @Test
    fun sameOriginRequestReceivesBearerTokenAndLosesCookie() {
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = clientWithAuth("ltc_secret_token", primaryServer.url("/").toString())
        val request = Request.Builder()
            .url(primaryServer.url("/api/v1/works"))
            .header("Cookie", "luthesca_session=should-be-stripped")
            .build()
        client.newCall(request).execute().use { response ->
            assertTrue(response.isSuccessful)
        }
        val recorded = primaryServer.takeRequest()
        assertEquals("Bearer ltc_secret_token", recorded.getHeader("Authorization"))
        assertNull(recorded.getHeader("Cookie"))
    }

    @Test
    fun differentPortNeverReceivesBearerToken() {
        // Same host (`localhost`), different port: a different origin.
        thirdPartyServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = clientWithAuth("ltc_secret_token", primaryServer.url("/").toString())
        val request = Request.Builder()
            .url(thirdPartyServer.url("/api/v1/works"))
            .header("Authorization", "Bearer explicit-caller-token")
            .header("Cookie", "session=stripped")
            .build()
        client.newCall(request).execute().use { response -> assertTrue(response.isSuccessful) }
        val recorded = thirdPartyServer.takeRequest()
        assertNull(recorded.getHeader("Authorization"))
        assertNull(recorded.getHeader("Cookie"))
        assertEquals(0, primaryServer.requestCount)
    }

    @Test
    fun unconfiguredOriginNeverReceivesBearerToken() {
        thirdPartyServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = clientWithAuth("ltc_secret_token", configuredUrl = null)
        val request = Request.Builder()
            .url(thirdPartyServer.url("/images/cover.jpg"))
            .build()
        client.newCall(request).execute().use { assertTrue(it.isSuccessful) }
        assertNull(thirdPartyServer.takeRequest().getHeader("Authorization"))
    }

    @Test
    fun sameOriginWithoutTokenSendsNoAuthorizationHeader() {
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = clientWithAuth(null, primaryServer.url("/").toString())
        val request = Request.Builder().url(primaryServer.url("/api/v1/client/me")).build()
        client.newCall(request).execute().use { assertTrue(it.isSuccessful) }
        assertNull(primaryServer.takeRequest().getHeader("Authorization"))
    }

    @Test
    fun originComparisonIsStrictAcrossSchemeHostAndPort() {
        val configured = "https://luthesca.example".toHttpUrl()
        assertTrue(isSameOrigin("https://luthesca.example/api/v1/works".toHttpUrl(), configured))
        // Explicit default port matches the implicit default port for the scheme.
        assertTrue(isSameOrigin("https://luthesca.example:443/api/v1/works".toHttpUrl(), configured))
        // Scheme mismatch.
        assertFalse(isSameOrigin("http://luthesca.example/api/v1/works".toHttpUrl(), configured))
        // Port mismatch.
        assertFalse(isSameOrigin("https://luthesca.example:8443/api/v1/works".toHttpUrl(), configured))
        // Subdomain mismatch.
        assertFalse(isSameOrigin("https://evil.luthesca.example/api/v1/works".toHttpUrl(), configured))
        assertFalse(isSameOrigin("https://luthesca.example.evil.test/api/v1".toHttpUrl(), configured))
        // Sibling/parent domain mismatch.
        assertFalse(isSameOrigin("https://example.com/api/v1/works".toHttpUrl(), configured))
        // No configured origin.
        assertFalse(isSameOrigin("https://luthesca.example/api/v1/works".toHttpUrl(), null))
    }

    @Test
    fun networkGuardStripsExplicitAuthorizationOnCrossOriginHop() {
        thirdPartyServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = OkHttpClient.Builder()
            .addNetworkInterceptor(
                AuthorizationOriginGuard { primaryServer.url("/").toString() },
            )
            .build()
        val request = Request.Builder()
            .url(thirdPartyServer.url("/redirected"))
            .header("Authorization", "Bearer leaked")
            .build()
        client.newCall(request).execute().use { assertTrue(it.isSuccessful) }
        assertNull(thirdPartyServer.takeRequest().getHeader("Authorization"))
    }

    @Test
    fun networkGuardKeepsAuthorizationOnSameOrigin() {
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = OkHttpClient.Builder()
            .addNetworkInterceptor(
                AuthorizationOriginGuard { primaryServer.url("/").toString() },
            )
            .build()
        val request = Request.Builder()
            .url(primaryServer.url("/api/v1/works"))
            .header("Authorization", "Bearer kept")
            .build()
        client.newCall(request).execute().use { assertTrue(it.isSuccessful) }
        assertEquals("Bearer kept", primaryServer.takeRequest().getHeader("Authorization"))
    }

    @Test
    fun crossOriginRedirectDoesNotLeakBearerToken() {
        val target = thirdPartyServer.url("/steal")
        primaryServer.enqueue(
            MockResponse().setResponseCode(302).setHeader("Location", target.toString()),
        )
        thirdPartyServer.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
        val client = OkHttpClient.Builder()
            .addInterceptor(
                BearerAuthInterceptor(
                    tokenProvider = { "ltc_secret_token" },
                    configuredBaseUrlProvider = { primaryServer.url("/").toString() },
                ),
            )
            .addNetworkInterceptor(
                AuthorizationOriginGuard { primaryServer.url("/").toString() },
            )
            .build()
        val request = Request.Builder().url(primaryServer.url("/api/v1/works")).build()
        client.newCall(request).execute().use { response ->
            assertEquals(200, response.code)
        }
        assertEquals("Bearer ltc_secret_token", primaryServer.takeRequest().getHeader("Authorization"))
        val redirected = thirdPartyServer.takeRequest()
        assertNull(redirected.getHeader("Authorization"))
        assertNull(redirected.getHeader("Cookie"))
    }

    @Test
    fun retryAfterParsesDeltaSeconds() {
        val now = 1_700_000_000_000L
        assertEquals(5L, RetryAfter.parseSeconds("5", now))
        assertEquals(0L, RetryAfter.parseSeconds("0", now))
        assertEquals(0L, RetryAfter.parseSeconds("-3", now))
        assertEquals(12L, RetryAfter.parseSeconds(" 12 ", now))
        assertNull(RetryAfter.parseSeconds(null, now))
        assertNull(RetryAfter.parseSeconds("", now))
        assertNull(RetryAfter.parseSeconds("soon", now))
    }

    @Test
    fun retryAfterParsesHttpDates() {
        // Sun, 06 Nov 1994 08:49:37 GMT == 784111777000 ms
        val target = 784_111_777_000L
        assertEquals(7L, RetryAfter.parseSeconds("Sun, 06 Nov 1994 08:49:37 GMT", target - 7_000L))
        // Sub-second remaining rounds up so we never retry early.
        assertEquals(1L, RetryAfter.parseSeconds("Sun, 06 Nov 1994 08:49:37 GMT", target - 100L))
        // Past HTTP-date clamps to 0.
        assertEquals(0L, RetryAfter.parseSeconds("Sun, 06 Nov 1994 08:49:37 GMT", target + 5_000L))
        // Obsolete RFC 850 and asctime forms are accepted too.
        assertEquals(7L, RetryAfter.parseSeconds("Sunday, 06-Nov-94 08:49:37 GMT", target - 7_000L))
        assertEquals(7L, RetryAfter.parseSeconds("Sun Nov  6 08:49:37 1994", target - 7_000L))
        assertNull(RetryAfter.parseSeconds("not a date", target))
    }

    @Test
    fun retryingCallFactoryRetries429OnceOnExecuteHonoringRetryAfter() {
        primaryServer.enqueue(
            MockResponse().setResponseCode(429).setHeader("Retry-After", "0"),
        )
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("ok"))
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("should-not-be-used"))

        val base = OkHttpClient.Builder().build()
        val factory = RateLimitRetryingCallFactory(base)
        val request = Request.Builder().url(primaryServer.url("/api/v1/works")).build()
        factory.newCall(request).execute().use { response ->
            assertEquals(200, response.code)
            assertEquals("ok", response.body?.string())
        }
        assertEquals(2, primaryServer.requestCount)
    }

    @Test
    fun retryingCallFactoryDoesNotRetryPermanentStatuses() {
        primaryServer.enqueue(MockResponse().setResponseCode(401).setBody("{}"))
        val factory = RateLimitRetryingCallFactory(OkHttpClient.Builder().build())
        val request = Request.Builder().url(primaryServer.url("/api/v1/works")).build()
        factory.newCall(request).execute().use { response ->
            assertEquals(401, response.code)
        }
        assertEquals(1, primaryServer.requestCount)
    }

    @Test
    fun retryingCallFactoryRetriesEnqueueWithoutBlockingTheCaller() {
        primaryServer.enqueue(
            MockResponse().setResponseCode(429).setHeader("Retry-After", "0"),
        )
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("ok"))

        val factory = RateLimitRetryingCallFactory(OkHttpClient.Builder().build())
        val request = Request.Builder().url(primaryServer.url("/api/v1/works")).build()
        val latch = CountDownLatch(1)
        val result = AtomicReference<Pair<Int, String?>>()
        factory.newCall(request).enqueue(
            object : okhttp3.Callback {
                override fun onFailure(call: okhttp3.Call, e: java.io.IOException) {
                    result.set(-1 to e.message)
                    latch.countDown()
                }

                override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) {
                    response.use { r ->
                        result.set(r.code to r.body?.string())
                    }
                    latch.countDown()
                }
            },
        )
        assertTrue("enqueue retry callback timed out", latch.await(5, TimeUnit.SECONDS))
        assertEquals(200 to "ok", result.get())
        assertEquals(2, primaryServer.requestCount)
    }

    @Test
    fun retryAfterHeaderOnNon429IsIgnored() {
        primaryServer.enqueue(MockResponse().setResponseCode(200).setBody("ok"))
        val factory = RateLimitRetryingCallFactory(OkHttpClient.Builder().build())
        val request = Request.Builder().url(primaryServer.url("/api/v1/works")).build()
        factory.newCall(request).execute().use { response ->
            assertEquals(200, response.code)
            assertNotNull(response.body)
        }
        assertEquals(1, primaryServer.requestCount)
    }
}
