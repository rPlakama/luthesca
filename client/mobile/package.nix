# Nix package for the native Android client (Jetpack Compose / Material 3).
#
# Imported by the root flake as `packages.<system>.mobile`; the same file also
# exposes the Android SDK/tool chain used by the repository dev shell so the
# SDK version is defined once.
{
  pkgs,
  lib,
}:
let
  androidPackages = pkgs.androidenv.composeAndroidPackages {
    platformVersions = [ "37.0" ];
    buildToolsVersions = [ "36.0.0" "37.0.0" ];
    includeCmake = false;
    includeNDK = false;
  };
  androidSdk = androidPackages.androidsdk;
  androidHome = "${androidSdk}/libexec/android-sdk";
in
{
  inherit androidPackages androidHome;

  # Tools needed by `nix develop` for local `gradle :app:assembleDebug` runs.
  devShellInputs = [
    pkgs.gradle_9
    pkgs.jdk17
    pkgs.kotlin
    pkgs.kotlin-language-server
    pkgs.cargo-ndk
    androidPackages.platform-tools
    androidSdk
  ];

  # The Gradle dependency closure is pinned in `deps.json` and replayed from
  # the Nix store by `gradle.fetchDeps` / mitm-cache, so the build itself runs
  # offline.
  mobile = pkgs.stdenv.mkDerivation (finalAttrs: {
    pname = "luthesca-mobile";
    version = "0.1.0";

    src = lib.cleanSourceWith {
      src = ./.;
      filter =
        path: type:
        let
          rel = lib.removePrefix (toString ./. + "/") (toString path);
          basename = baseNameOf rel;
        in
        !(basename == ".gradle"
          || basename == ".kotlin"
          || basename == "build"
          || basename == "target"
          || rel == "luthesca"
          || lib.hasPrefix "luthesca/" rel
          || rel == "mihon"
          || lib.hasPrefix "mihon/" rel
          || rel == "local.properties"
          || rel == "package.nix");
    };

    nativeBuildInputs = [
      pkgs.gradle_9
      pkgs.jdk17
      pkgs.kotlin
      androidPackages.platform-tools
    ];

    mitmCache = pkgs.gradle_9.fetchDeps {
      pkg = {
        pname = "luthesca-mobile";
      };
      data = lib.importJSON ./deps.json;
    };

    # Keep Android's per-user caches inside the build directory.
    preConfigure = ''
      export HOME="$TMPDIR/home"
      export ANDROID_HOME="${androidHome}"
      export ANDROID_SDK_ROOT="$ANDROID_HOME"
      export ANDROID_USER_HOME="$TMPDIR/.android"
      export GRADLE_USER_HOME="$TMPDIR/gradle"
      mkdir -p "$HOME" "$ANDROID_USER_HOME" "$GRADLE_USER_HOME"
      printf 'sdk.dir=%s\n' "$ANDROID_HOME" > local.properties
      # Keep the Gradle daemon heap bounded inside the sandbox.
      sed -i 's/-Xmx4096m/-Xmx2g/' gradle.properties
    '';

    gradleFlags = [
      "-Dorg.gradle.java.home=${pkgs.jdk17}"
      "-Dorg.gradle.project.android.aapt2FromMavenOverride=${androidHome}/build-tools/37.0.0/aapt2"
    ];
    gradleBuildTask = ":app:assembleDebug";

    installPhase = ''
      runHook preInstall
      mkdir -p "$out"
      cp app/build/outputs/apk/debug/app-debug.apk "$out/luthesca-mobile.apk"
      runHook postInstall
    '';

    meta = {
      description = "Luthesca native Android client";
      platforms = [ "x86_64-linux" ];
    };
  });
}
