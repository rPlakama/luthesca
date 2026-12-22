plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.hilt)
    alias(libs.plugins.ksp)
}

// ---------------------------------------------------------------------------
// Release signing (W3-X1)
// ---------------------------------------------------------------------------
// Release APKs are signed with an operator-supplied keystore; no key material
// or password ever lives in the repository. Configure:
//
//   LUTHESCA_RELEASE_STORE_FILE      path to the keystore (.jks/.keystore)
//   LUTHESCA_RELEASE_STORE_PASSWORD  keystore password
//   LUTHESCA_RELEASE_KEY_ALIAS       signing key alias
//   LUTHESCA_RELEASE_KEY_PASSWORD    key password (defaults to the store password)
//
// When the variables are unset, `assembleRelease` produces an UNSIGNED APK
// (`app-release-unsigned.apk`): there is deliberately no silent debug-key
// fallback for release artifacts, because a debug-signed "release" can never be
// upgraded to a properly signed build and ships with a publicly known key.
// Debug signing stays exclusive to the `debug` build type. The Nix release
// package is built unsigned (secrets never enter the Nix store);
// `nix run .#publish-mobile-release` and `scripts/sign-mobile-release.sh` sign
// the unsigned artifact with the same environment contract.
fun releaseEnv(name: String): String? = System.getenv(name)?.trim()?.takeIf { it.isNotEmpty() }

val releaseStoreFile: String? = releaseEnv("LUTHESCA_RELEASE_STORE_FILE")
val releaseStorePassword: String? = releaseEnv("LUTHESCA_RELEASE_STORE_PASSWORD")
val releaseKeyAlias: String? = releaseEnv("LUTHESCA_RELEASE_KEY_ALIAS")
val releaseKeyPassword: String? = releaseEnv("LUTHESCA_RELEASE_KEY_PASSWORD") ?: releaseStorePassword
val releaseSigningReady: Boolean =
    releaseStoreFile != null && releaseStorePassword != null && releaseKeyAlias != null

if (releaseStoreFile != null && !releaseSigningReady) {
    throw GradleException(
        "Incomplete release signing config: LUTHESCA_RELEASE_STORE_FILE is set but " +
            "LUTHESCA_RELEASE_STORE_PASSWORD and/or LUTHESCA_RELEASE_KEY_ALIAS is missing.",
    )
}

android {
    namespace = "dev.luthesca.mobile"
    compileSdk = 37

    defaultConfig {
        applicationId = "dev.luthesca.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 3
        versionName = "0.0.3"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        vectorDrawables.useSupportLibrary = true
    }

    signingConfigs {
        val storePath = releaseStoreFile
        val storePass = releaseStorePassword
        val keyAliasName = releaseKeyAlias
        if (storePath != null && storePass != null && keyAliasName != null) {
            val keystore = file(storePath)
            if (!keystore.isFile) {
                throw GradleException("LUTHESCA_RELEASE_STORE_FILE does not point to a file: $storePath")
            }
            create("release") {
                storeFile = keystore
                storePassword = storePass
                keyAlias = keyAliasName
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            isCrunchPngs = true
            // Sign only with the operator keystore from the env vars above; with no
            // keystore configured the release artifact stays unsigned (no debug-key
            // fallback for release builds).
            signingConfig = signingConfigs.findByName("release")
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }

    lint {
        // Workaround for an AGP 9.5.3 / lint 32.5.3 FIR crash inside
        // androidx.annotation.experimental.lint.ExperimentalDetector.visitClass
        // (KaFirKotlinPropertyKtParameterBasedSymbol.<init>) while analyzing
        // @OptIn-annotated code (core/rust/RustBackend.kt). The Kotlin compiler
        // still enforces opt-in usage via the -opt-in compiler args above; only
        // the lint mirror checks are disabled. Re-enable these two checks once
        // the lint/FIR toolchain is fixed (see docs/release-hardening.md).
        disable += setOf("UnsafeOptInUsageError", "UnsafeOptInUsageWarning")
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        freeCompilerArgs.addAll(
            "-opt-in=androidx.compose.material3.ExperimentalMaterial3Api",
            "-opt-in=androidx.compose.material3.ExperimentalMaterial3ExpressiveApi",
            "-opt-in=androidx.compose.foundation.ExperimentalFoundationApi",
            "-opt-in=androidx.compose.foundation.layout.ExperimentalLayoutApi",
            "-opt-in=kotlinx.coroutines.FlowPreview",
            "-opt-in=kotlinx.coroutines.ExperimentalCoroutinesApi",
        )
    }
}

composeCompiler {
    stabilityConfigurationFiles.add(
        rootProject.layout.projectDirectory.file("compose-stability.conf"),
    )
}

// ---------------------------------------------------------------------------
// Native Rust core (`libluthesca_core.so`, W3-X1)
// ---------------------------------------------------------------------------
// `client/mobile/rust-core` is NOT cross-compiled inside Nix: the pinned
// nixpkgs rustc ships no Android std targets, the Nix Android SDK has no NDK
// (`includeNDK = false` in package.nix) and `libluthesca_core.so` is optional at
// runtime — `RustBackendBridge.isLoaded` falls back to the Kotlin/Retrofit path
// when the library is absent. The Nix APK builds therefore never require it.
//
// Host builds can opt in explicitly with `LUTHESCA_BUILD_RUST_CORE=1` plus an
// Android NDK (`ANDROID_NDK_HOME` or `$ANDROID_HOME/ndk`), `cargo-ndk` and the
// `aarch64-linux-android` / `x86_64-linux-android` rust targets; the task then
// writes the `.so` files into `app/src/main/jniLibs/` (build output, not source).
val rustCoreRequested: Boolean = System.getenv("LUTHESCA_BUILD_RUST_CORE") == "1"

tasks.register<Exec>("buildRustAndroid") {
    group = "build"
    description = "Cross-compile client/mobile/rust-core for Android (opt-in: LUTHESCA_BUILD_RUST_CORE=1)"
    workingDir = rootProject.file("rust-core")
    val ndkHome = System.getenv("ANDROID_NDK_HOME")
        ?: File(System.getenv("ANDROID_HOME") ?: "", "ndk")
            .listFiles()
            ?.sortedBy { it.name }
            ?.lastOrNull()
            ?.absolutePath
    val ndkReady = !ndkHome.isNullOrBlank() && File(ndkHome).isDirectory
    // Opt-in only: the default Gradle/Nix build never needs the NDK.
    onlyIf { rustCoreRequested }
    doFirst {
        if (!ndkReady) {
            throw GradleException(
                "LUTHESCA_BUILD_RUST_CORE=1 requires an Android NDK (ANDROID_NDK_HOME or " +
                    "\$ANDROID_HOME/ndk). The Nix Android SDK sets includeNDK = false; install an " +
                    "NDK on the host or unset LUTHESCA_BUILD_RUST_CORE.",
            )
        }
    }
    if (!ndkHome.isNullOrBlank()) {
        environment("ANDROID_NDK_HOME", ndkHome)
    }
    commandLine(
        "cargo", "ndk",
        "-t", "arm64-v8a",
        "-t", "x86_64",
        "-o", layout.projectDirectory.dir("src/main/jniLibs").asFile.absolutePath,
        "build", "--release",
    )
}

configurations.all {
    resolutionStrategy {
        force("org.jetbrains.kotlin:kotlin-metadata-jvm:2.4.21")
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.core.splashscreen)
    implementation(libs.androidx.profileinstaller)
    implementation(libs.kotlinx.collections.immutable)
    implementation(libs.androidx.appcompat)
    implementation(libs.google.material)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.animation)
    implementation(libs.androidx.compose.material.icons.extended)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material3.navsuite)
    debugImplementation(libs.androidx.compose.ui.tooling)

    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.paging.runtime)
    implementation(libs.androidx.paging.compose)
    implementation(libs.androidx.datastore.preferences)

    implementation(libs.hilt.android)
    ksp(libs.hilt.compiler)
    ksp("org.jetbrains.kotlin:kotlin-metadata-jvm:2.4.21")
    annotationProcessor("org.jetbrains.kotlin:kotlin-metadata-jvm:2.4.21")
    implementation(libs.androidx.hilt.navigation.compose)

    implementation(libs.kotlinx.coroutines.core)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.serialization.json)

    implementation(libs.okhttp)
    implementation(libs.okhttp.logging)
    implementation(libs.retrofit)
    implementation(libs.retrofit.kotlinx.serialization)

    implementation(libs.coil.compose)
    implementation(libs.coil.core)
    implementation(libs.coil.gif)
    implementation(libs.coil.network.okhttp)

    implementation(libs.material.kolor)
    implementation(libs.jsoup)

    // Mihon-proven Manga Reader stack
    implementation(libs.mihon.ssiv) {
        exclude(group = "com.github.tachiyomiorg", module = "image-decoder")
    }
    implementation(libs.mihon.directional.viewpager) {
        exclude(group = "androidx.viewpager", module = "viewpager")
    }
    implementation(libs.androidx.viewpager)
    implementation(libs.androidx.recyclerview)
    implementation(libs.photoview)
    implementation(libs.image.decoder)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.okhttp.mockwebserver)
    testImplementation(libs.turbine)
}
