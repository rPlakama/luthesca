# Nix package for the native Android client (Jetpack Compose / Material 3).
#
# Imported by the root flake as `packages.<system>.mobile` (debug) and
# `packages.<system>.mobile-release` (R8-minified, resource-shrunk release);
# also exposes the Android SDK/toolchain used by the repository dev shell so
# the SDK version is defined once.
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

  mobileSrc = lib.cleanSourceWith {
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

  mobileMitmCache = pkgs.gradle_9.fetchDeps {
    pkg = {
      pname = "luthesca-mobile";
    };
    data = lib.importJSON ./deps.json;
  };

  mobileVersion = "0.0.1";

  mkMobilePackage =
    {
      pname,
      gradleBuildTask,
      apkRelPath,
      apkOutName,
      extraGradleFlags ? [ ],
      description,
    }:
    pkgs.stdenv.mkDerivation {
      inherit pname;
      version = mobileVersion;

      src = mobileSrc;

      nativeBuildInputs = [
        pkgs.gradle_9
        pkgs.jdk17
        pkgs.kotlin
        pkgs.python3
        androidPackages.platform-tools
      ];

      mitmCache = mobileMitmCache;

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
      ] ++ extraGradleFlags;
      inherit gradleBuildTask;

      installPhase = ''
        runHook preInstall
        mkdir -p "$out"
        cp "${apkRelPath}" "$out/${apkOutName}"
        # Sanity check: ensure Kotlin sources were compiled into the APK DEX.
        python3 -c '
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    dex = [n for n in z.namelist() if n.endswith(".dex")]
    assert any(b"MainActivity" in z.read(d) for d in dex), "APK missing MainActivity in DEX!"
' "$out/${apkOutName}"
        runHook postInstall
      '';

      meta = {
        inherit description;
        platforms = [ "x86_64-linux" ];
      };
    };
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

  # Debug universal APK (`nix build .#mobile`).
  mobile = mkMobilePackage {
    pname = "luthesca-mobile";
    gradleBuildTask = ":app:assembleDebug";
    apkRelPath = "app/build/outputs/apk/debug/app-debug.apk";
    apkOutName = "luthesca-mobile.apk";
    description = "Luthesca native Android client (debug universal APK)";
  };

  # Compile-maxxed R8-minified, resource-shrunk release universal APK
  # (`nix build .#mobile-release`).
  mobile-release = mkMobilePackage {
    pname = "luthesca-mobile-release";
    gradleBuildTask = ":app:assembleRelease";
    apkRelPath = "app/build/outputs/apk/release/app-release.apk";
    apkOutName = "luthesca-mobile-release.apk";
    extraGradleFlags = [
      "-Pandroid.enableR8.fullMode=true"
      "-x"
      "produceReleaseComposeMapping"
      "-x"
      "mergeReleaseComposeMapping"
      "-x"
      "lintVitalRelease"
      "-x"
      "lintVitalAnalyzeRelease"
      "-x"
      "lintVitalReportRelease"
    ];
    description = "Luthesca native Android client (release R8-optimized universal APK)";
  };

  # Reproducible release export apps (`nix run .#publish-mobile` /
  # `nix run .#publish-mobile-release`). Builds the APK in Nix, copies it into
  # `releases/` with its `.sha256`, and optionally commits & pushes to moontier
  # with `--push [-m "commit message"]`.
  mkPublishApp =
    {
      name,
      pkg,
      apkInName,
      variant,
    }:
    pkgs.writeShellApplication {
      inherit name;
      runtimeInputs = [
        pkgs.coreutils
        pkgs.git
      ];
      text = ''
        set -euo pipefail
        root="$(git rev-parse --show-toplevel)"
        out_dir="$root/releases"
        apk_name="luthesca-mobile-v${mobileVersion}-universal-${variant}.apk"
        mkdir -p "$out_dir"
        cp -f "${pkg}/${apkInName}" "$out_dir/$apk_name"
        chmod 644 "$out_dir/$apk_name"
        (cd "$out_dir" && sha256sum "$apk_name" > "$apk_name.sha256")
        echo "Published: $out_dir/$apk_name"
        cat "$out_dir/$apk_name.sha256"

        do_push=0
        commit_msg="chore(mobile): publish $apk_name"
        while [ "$#" -gt 0 ]; do
          case "$1" in
            --push) do_push=1; shift ;;
            -m) commit_msg="$2"; shift 2 ;;
            *) echo "Unknown arg: $1" >&2; exit 2 ;;
          esac
        done
        if [ "$do_push" -eq 1 ]; then
          git -C "$root" add -A
          git -C "$root" commit -m "$commit_msg"
          git -C "$root" push moontier master
        fi
      '';
    };
}
