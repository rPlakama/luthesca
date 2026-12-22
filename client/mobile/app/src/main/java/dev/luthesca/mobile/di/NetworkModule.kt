package dev.luthesca.mobile.di

import android.content.Context
import android.os.Build
import coil3.ImageLoader
import coil3.disk.DiskCache
import coil3.gif.AnimatedImageDecoder
import coil3.gif.GifDecoder
import coil3.memory.MemoryCache
import coil3.network.okhttp.OkHttpNetworkFetcherFactory
import coil3.request.allowRgb565
import coil3.request.crossfade
import dagger.Module
import dagger.Provides
import dagger.hilt.InstallIn
import dagger.hilt.android.qualifiers.ApplicationContext
import dagger.hilt.components.SingletonComponent
import dev.luthesca.mobile.BuildConfig
import dev.luthesca.mobile.core.auth.ServerCredentialsStore
import dev.luthesca.mobile.core.network.AuthorizationOriginGuard
import dev.luthesca.mobile.core.network.BearerAuthInterceptor
import dev.luthesca.mobile.core.network.DynamicBaseUrlInterceptor
import dev.luthesca.mobile.core.network.LuthescaApi
import dev.luthesca.mobile.core.network.PLACEHOLDER_BASE_URL
import dev.luthesca.mobile.core.network.RateLimitRetryingCallFactory
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.serialization.json.Json
import okhttp3.Call
import okhttp3.Cache
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.logging.HttpLoggingInterceptor
import okio.Path.Companion.toOkioPath
import retrofit2.Retrofit
import retrofit2.converter.kotlinx.serialization.asConverterFactory
import java.io.File
import java.util.concurrent.TimeUnit
import javax.inject.Named
import javax.inject.Singleton

@Module
@InstallIn(SingletonComponent::class)
object NetworkModule {

    @Provides
    @Singleton
    fun provideAppCoroutineScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Provides
    @Singleton
    fun provideJson(): Json = Json {
        ignoreUnknownKeys = true
        isLenient = true
        coerceInputValues = true
        explicitNulls = false
    }

    @Provides
    @Singleton
    fun provideOkHttpClient(
        @ApplicationContext context: Context,
        credentialsStore: ServerCredentialsStore,
    ): OkHttpClient {
        val cacheDir = File(context.cacheDir, "http_cache")
        val builder = OkHttpClient.Builder()
            .cache(Cache(cacheDir, 50L * 1024L * 1024L))
            .connectTimeout(15, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .writeTimeout(30, TimeUnit.SECONDS)
            .addInterceptor(DynamicBaseUrlInterceptor(credentialsStore))
            .addInterceptor(BearerAuthInterceptor(credentialsStore))
            // Defense in depth: strips Authorization on any cross-origin hop (including
            // redirect follow-ups), where OkHttp re-runs network interceptors.
            .addNetworkInterceptor(AuthorizationOriginGuard(credentialsStore))

        if (BuildConfig.DEBUG) {
            builder.addInterceptor(
                HttpLoggingInterceptor().apply {
                    level = HttpLoggingInterceptor.Level.BASIC
                    redactHeader("Authorization")
                },
            )
        }
        return builder.build()
    }

    @Provides
    @Singleton
    fun provideRetrofit(
        okHttpClient: OkHttpClient,
        json: Json,
    ): Retrofit = Retrofit.Builder()
        .baseUrl(PLACEHOLDER_BASE_URL)
        // Non-blocking 429 Retry-After retries (delta-seconds + HTTP-date) at the call
        // layer; no OkHttp dispatcher thread is parked during backoff.
        .callFactory(RateLimitRetryingCallFactory(okHttpClient))
        .addConverterFactory(json.asConverterFactory("application/json".toMediaType()))
        .build()

    @Provides
    @Singleton
    fun provideLuthescaApi(retrofit: Retrofit): LuthescaApi =
        retrofit.create(LuthescaApi::class.java)

    @Provides
    @Singleton
    @Named("image")
    fun provideImageOkHttpClient(
        okHttpClient: OkHttpClient,
    ): OkHttpClient = okHttpClient.newBuilder()
        // Mihon pattern: image/page client without OkHttp disk cache so media never evicts API responses.
        .cache(null)
        .build()

    @Provides
    @Singleton
    @Named("image-calls")
    fun provideImageCallFactory(
        @Named("image") imageHttpClient: OkHttpClient,
    ): Call.Factory = RateLimitRetryingCallFactory(imageHttpClient)

    @Provides
    @Singleton
    fun provideImageLoader(
        @ApplicationContext context: Context,
        @Named("image-calls") imageCallFactory: Call.Factory,
    ): ImageLoader {
        return ImageLoader.Builder(context)
            .components {
                add(OkHttpNetworkFetcherFactory(callFactory = { imageCallFactory }))
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    add(AnimatedImageDecoder.Factory())
                } else {
                    add(GifDecoder.Factory())
                }
            }
            .fetcherCoroutineContext(Dispatchers.IO.limitedParallelism(8))
            .decoderCoroutineContext(Dispatchers.IO.limitedParallelism(3))
            .allowRgb565(true)
            .crossfade(200)
            .memoryCache {
                MemoryCache.Builder()
                    .maxSizePercent(context, 0.25)
                    .build()
            }
            .diskCache {
                DiskCache.Builder()
                    .directory(File(context.cacheDir, "coil_image_cache").toOkioPath())
                    .maxSizeBytes(512L * 1024L * 1024L)
                    .build()
            }
            .build()
    }
}
