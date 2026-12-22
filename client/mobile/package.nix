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

  mobileVersion = "0.0.3";

  mkMobilePackage =
    {
      pname,
      gradleBuildTask,
      apkRelPath,
      apkOutName,
      extraGradleFlags ? [ ],
      requireReleaseChecks ? false,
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
        ${lib.optionalString requireReleaseChecks ''
        # Release hardening gates (W3-X1): :app:assembleRelease runs
        # lintVitalRelease and produceReleaseComposeMapping; fail the Nix build
        # if either silently produced nothing instead of trusting the task graph.
        if ! find app/build -name 'compose-mapping.txt' -print -quit | grep -q .; then
          echo "ERROR: produceReleaseComposeMapping did not emit compose-mapping.txt" >&2
          exit 1
        fi
        if ! find app/build -name 'lint-results-*' -print -quit | grep -q .; then
          echo "ERROR: lintVitalRelease did not emit a lint report" >&2
          exit 1
        fi
        ''}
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
  #
  # W3-X1: lintVitalRelease and produceReleaseComposeMapping are re-enabled (no
  # `-x` exclusions) and verified in installPhase. The Nix build is UNSIGNED:
  # release signing material never enters the Nix store, so the artifact is
  # `luthesca-mobile-release-unsigned.apk`. Sign it with
  # `nix run .#publish-mobile-release` (which calls
  # scripts/sign-mobile-release.sh with the LUTHESCA_RELEASE_* env vars) or run
  # `gradle :app:assembleRelease` with those env vars set for a directly signed
  # local/CI build.
  mobile-release = mkMobilePackage {
    pname = "luthesca-mobile-release";
    gradleBuildTask = ":app:assembleRelease";
    apkRelPath = "app/build/outputs/apk/release/app-release-unsigned.apk";
    apkOutName = "luthesca-mobile-release-unsigned.apk";
    extraGradleFlags = [
      "-Pandroid.enableR8.fullMode=true"
    ];
    requireReleaseChecks = true;
    description = "Luthesca native Android client (unsigned release R8-optimized universal APK; sign via publish-mobile-release)";
  };

  # Reproducible release export apps (`nix run .#publish-mobile` /
  # `nix run .#publish-mobile-release`). Builds the APK in Nix, copies it into
  # `releases/` with its `.sha256`, and optionally commits & pushes to moontier
  # with `--push [-m "commit message"]`.
  #
  # The release publisher signs the Nix-built unsigned APK outside the sandbox
  # using the LUTHESCA_RELEASE_* env vars (via scripts/sign-mobile-release.sh);
  # it refuses to publish an unsigned "release" artifact. The debug publisher
  # keeps publishing the debug-signed APK unchanged.
  mkPublishApp =
    {
      name,
      pkg,
      apkInName,
      variant,
      signRelease ? false,
    }:
    let
      # Release signing happens outside the Nix sandbox: the Nix package is
      # unsigned so keystore material never enters the world-readable store.
      # The script fragments are top-level let bindings because Nix indented
      # strings cannot be nested inside an interpolation of another one.
      signReleaseScript = lib.optionalString signRelease ''
        if [ -z "''${LUTHESCA_RELEASE_STORE_FILE:-}" ]; then
          echo "ERROR: release signing is not configured." >&2
          echo "Set LUTHESCA_RELEASE_STORE_FILE, LUTHESCA_RELEASE_STORE_PASSWORD and" >&2
          echo "LUTHESCA_RELEASE_KEY_ALIAS (optionally LUTHESCA_RELEASE_KEY_PASSWORD), then re-run." >&2
          echo "The unsigned Nix build is available at: nix build .#mobile-release" >&2
          exit 1
        fi
        export ANDROID_HOME="''${ANDROID_HOME:-${androidHome}}"
        export JAVA_HOME="''${JAVA_HOME:-${pkgs.jdk17}}"
        apk_name="luthesca-mobile-v${mobileVersion}-universal-${variant}.apk"
        tmp_apk="$out_dir/.$apk_name.signed"
        "$root/scripts/sign-mobile-release.sh" "$src_apk" "$tmp_apk"
        mv -f "$tmp_apk" "$out_dir/$apk_name"
      '';
      copyReleaseScript = lib.optionalString (!signRelease) ''
        apk_name="luthesca-mobile-v${mobileVersion}-universal-${variant}.apk"
        cp -f "$src_apk" "$out_dir/$apk_name"
      '';
    in
    pkgs.writeShellApplication {
      inherit name;
      runtimeInputs =
        [
          pkgs.coreutils
          pkgs.git
        ]
        ++ lib.optional signRelease pkgs.jdk17;
      text = ''
        set -euo pipefail
        root="$(git rev-parse --show-toplevel)"
        out_dir="$root/releases"
        src_apk="${pkg}/${apkInName}"
        mkdir -p "$out_dir"

        do_push=0
        commit_msg=""
        while [ "$#" -gt 0 ]; do
          case "$1" in
            --push) do_push=1; shift ;;
            -m)
              [ "$#" -ge 2 ] || { echo "-m needs a commit message" >&2; exit 2; }
              commit_msg="$2"
              shift 2
              ;;
            *) echo "Unknown arg: $1" >&2; exit 2 ;;
          esac
        done

        ${signReleaseScript}${copyReleaseScript}
        chmod 644 "$out_dir/$apk_name"
        (cd "$out_dir" && sha256sum "$apk_name" > "$apk_name.sha256")
        echo "Published: $out_dir/$apk_name"
        cat "$out_dir/$apk_name.sha256"

        if [ "$do_push" -eq 1 ]; then
          [ -n "$commit_msg" ] || commit_msg="chore(mobile): publish $apk_name"
          git -C "$root" add -A
          git -C "$root" commit -m "$commit_msg"
          git -C "$root" push moontier master
        fi
      '';
    };
}
