# Release Hardening & Toolchain Notes (W2-X1 / W3-X1)

> **Audience:** maintainers cutting a release, operators signing Android APKs,
> and reviewers checking the remediation items W2-X1 (modularity + `rust-core`
> gate) and W3-X1 (release signing, lint/compose-mapping, native core, WASM
> linker, cleartext policy).
>
> **Engineering contract:** [`AGENTS.md`](../AGENTS.md) — Linux-only,
> Nix-first, no secrets in the repository or the Nix store, every source file
> `< 800 LOC`.

## 1. Release artifacts at a glance

| Artifact | Command | Signed? | Notes |
| :--- | :--- | :--- | :--- |
| Server + embedded web/WASM | `nix build .#server` | n/a | `result/bin/luthesca-server`; embeds `client/web/` + `wasmAssets` |
| Debug APK | `nix build .#mobile` | debug key | `result/luthesca-mobile.apk`; debug signing is exclusive to the `debug` build type |
| Unsigned release APK | `nix build .#mobile-release` | **unsigned** | `result/luthesca-mobile-release-unsigned.apk`; R8 full mode + `lintVitalRelease` + `produceReleaseComposeMapping` |
| Signed release APK | `nix run .#publish-mobile-release` | release key | signs the Nix-built unsigned APK outside the sandbox with `LUTHESCA_RELEASE_*` env vars, writes `releases/luthesca-mobile-v<ver>-universal-release.apk` + `.sha256` |
| Direct Gradle release | `gradle :app:assembleRelease` with `LUTHESCA_RELEASE_*` | release key | local/CI path; produces `app-release.apk` when signed, `app-release-unsigned.apk` when not |

The Nix release package is deliberately **unsigned**: keystore material and
passwords must never enter the world-readable Nix store, and a release artifact
must never fall back to the publicly known Android debug key. Signing is a
separate, explicit step (Section 3).

## 2. Nix flake layout & modularity (W2-X1)

`flake.nix` was 814 LOC and failed the `< 800 LOC` modularity gate. It is now a
compact composition root (**241 LOC**) that keeps the inputs, `pkgs`, `src`
allowlist, `mobileNix`, `nativeBuildInputs`/`buildInputs`, `wasmAssets`,
`luthesca-server`, `evalModule` and the outputs table. The large blocks live in
`server/nix/` and are imported by the flake:

| File | LOC | Responsibility |
| :--- | ---: | :--- |
| `flake.nix` | 241 | inputs, packages, apps, module binding, check/devShell composition |
| `server/nix/devshell.nix` | 66 | `devShells.default` (`pkgs.mkShell` + toolchains + `shellHook`), including the `wasm-ld`/`lld` guard |
| `server/nix/checks-vm.nix` | 115 | `nixos-vm`, `nixos-vm-lifecycle` (`pkgs.testers.runNixOSTest`) |
| `server/nix/checks-module.nix` | 448 | `module-hardening`, `module-config`, `module-imperative`, `module-libraries` (pure eval contracts) |
| `server/nix/checks-settings-syntax.nix` | 189 | `module-settings-syntax` (eval-time `settings` key validation, unchanged) |
| `server/nix/module.nix` | 762 | the NixOS module (unchanged) |
| `server/nix/source.nix` | 42 | packaging source allowlist (unchanged) |

Preserved outputs (verified with `nix flake check --no-build`):

- `packages.x86_64-linux`: `default`, `server`, `luthesca-server`, `wasmAssets`,
  `mobile`, `mobile-release`
- `apps.x86_64-linux`: `publish-mobile`, `publish-mobile-release`
- `nixosModules.default`
- `checks.x86_64-linux`: `module-hardening`, `module-config`, `module-imperative`,
  `module-libraries`, `module-settings-syntax`, `nixos-vm`, `nixos-vm-lifecycle`
- `devShells.x86_64-linux.default`

The module binding is shared: `module = import ./server/nix/module.nix { inherit self; };`
is used for `nixosModules.default`, `evalModule` and the VM checks, so the
contract checks and the VM tests can never drift onto different module sources.
`src` is unchanged (`server/nix` is already part of the `allowTrees` allowlist,
so the extracted files travel with the server/WASM derivations). Because `src`
hashes the `server/nix` tree, adding these files changes the server/WASM
derivation hashes; the next `nix build .#server` rebuilds them once.

## 3. Android release signing (W3-X1)

### 3.1 Environment contract

`client/mobile/app/build.gradle.kts` reads the keystore configuration from the
environment at Gradle configuration time (nothing is stored in the repo or in
Nix):

| Variable | Required | Meaning |
| :--- | :--- | :--- |
| `LUTHESCA_RELEASE_STORE_FILE` | yes | path to the keystore (`.jks`/`.keystore`, PKCS12) |
| `LUTHESCA_RELEASE_STORE_PASSWORD` | yes | keystore password |
| `LUTHESCA_RELEASE_KEY_ALIAS` | yes | signing key alias |
| `LUTHESCA_RELEASE_KEY_PASSWORD` | no | key password; defaults to the store password |

Behaviour:

- All four (three required) set → `signingConfigs.release` is created and the
  `release` build type is signed with it.
- None set → `assembleRelease` produces `app-release-unsigned.apk`. The release
  build type has **no debug-signing fallback**; debug signing is implicit only
  for the `debug` build type.
- Partially set (e.g. only `LUTHESCA_RELEASE_STORE_FILE`) or pointing at a
  missing file → Gradle fails fast at configuration time with an actionable
  `GradleException` instead of silently producing a mis-signed/unsigned APK.

Create a keystore outside the repository (back it up: Android only accepts an
update signed with the same key):

```sh
keytool -genkeypair -v \
  -keystore "$HOME/keys/luthesca-release.jks" \
  -alias luthesca -keyalg RSA -keysize 4096 -validity 10000 \
  -storepass "$LUTHESCA_RELEASE_STORE_PASSWORD" \
  -keypass "$LUTHESCA_RELEASE_KEY_PASSWORD" \
  -dname "CN=Luthesca, O=Luthesca, C=BR"
chmod 600 "$HOME/keys/luthesca-release.jks"
```

### 3.2 Direct Gradle build (local / CI with secrets)

```sh
export LUTHESCA_RELEASE_STORE_FILE="$HOME/keys/luthesca-release.jks"
export LUTHESCA_RELEASE_STORE_PASSWORD='…'
export LUTHESCA_RELEASE_KEY_ALIAS='luthesca'
# export LUTHESCA_RELEASE_KEY_PASSWORD='…'   # only if different from store password
nix develop -c bash -c 'cd client/mobile && gradle :app:assembleRelease'
# → app/build/outputs/apk/release/app-release.apk  (signed)
```

Verified with a throwaway keystore: `BUILD SUCCESSFUL in 4m 5s`, including
`produceReleaseComposeMapping`, `lintVitalAnalyzeRelease`, `lintVitalReportRelease`,
`mergeReleaseComposeMapping`, `lintVitalRelease`; the output `app-release.apk`
passes `apksigner verify --print-certs` with the keystore certificate
(`V2 Signer: CN=Luthesca Test, O=Test, C=BR`).

### 3.3 Reproducible Nix build + out-of-sandbox signing

```sh
# 1. Build the unsigned, R8-minified, lint-gated release APK.
nix build .#mobile-release
# → result/luthesca-mobile-release-unsigned.apk

# 2. Sign + verify it with the operator keystore (same env contract as Gradle).
export LUTHESCA_RELEASE_STORE_FILE="$HOME/keys/luthesca-release.jks"
export LUTHESCA_RELEASE_STORE_PASSWORD='…'
export LUTHESCA_RELEASE_KEY_ALIAS='luthesca'
nix develop -c bash scripts/sign-mobile-release.sh \
  result/luthesca-mobile-release-unsigned.apk \
  /tmp/luthesca-mobile-release.apk
```

`scripts/sign-mobile-release.sh`:

1. finds `zipalign` + `apksigner` in the pinned Android SDK build-tools
   (`$ANDROID_HOME/build-tools/*`, newest first) and the JDK from the dev shell;
2. zipaligns (`zipalign -p 4`, page-aligns native libs for Android 15+ 16 KB
   pages);
3. signs with `apksigner sign --ks … --ks-pass env:… --ks-key-alias …
   --key-pass env:…` so passwords never appear in the process argument list;
4. verifies with `apksigner verify --verbose --print-certs` before writing the
   output, and only then moves the signed file into place.

Without an output argument the script writes `<dir>/<name>-signed.apk` next to
the input (a trailing `-unsigned` is replaced by `-signed`).

The publish app wraps steps 1–2 for the standard export flow:

```sh
# Signed release → releases/luthesca-mobile-v0.0.3-universal-release.apk (+ .sha256)
nix run .#publish-mobile-release

# Debug APK export is unchanged → releases/luthesca-mobile-v0.0.3-universal-debug.apk
nix run .#publish-mobile
```

`publish-mobile-release` **refuses** to publish when `LUTHESCA_RELEASE_STORE_FILE`
is unset (it prints the missing variables and points at `nix build .#mobile-release`
for inspecting the unsigned artifact). Use `--push [-m "message"]` to commit and
push the published files as before.

Both paths were exercised against a throwaway test keystore: without the env
vars the publisher exits 1 before touching `releases/`; with the vars it signed
the Nix-built APK (v2/v3 verified, test certificate DN), wrote
`releases/luthesca-mobile-v0.0.3-universal-release.apk` + a matching `.sha256`,
and the tracked `releases/` files were restored afterwards.

Verify any signed artifact independently:

```sh
"$ANDROID_HOME/build-tools/37.0.0/apksigner" verify --verbose --print-certs \
  releases/luthesca-mobile-v0.0.3-universal-release.apk
```

The signer DN / SHA-256 certificate must match the operator keystore (not
`CN=Android Debug`).

## 4. Release build gates: lintVitalRelease + produceReleaseComposeMapping

`client/mobile/package.nix` previously excluded `lintVitalRelease`,
`lintVitalAnalyzeRelease`, `lintVitalReportRelease`, `produceReleaseComposeMapping`
and `mergeReleaseComposeMapping` from `:app:assembleRelease` via `-x` flags.
Those exclusions are removed, so the release build now runs:

- **`lintVitalRelease`** (fatal-only Android Lint on the release variant), and
- **`produceReleaseComposeMapping`** + **`mergeReleaseComposeMapping`** (Compose
  compiler stability/class mapping for R8 full mode).

`installPhase` in `package.nix` asserts the gates actually produced output
(`requireReleaseChecks = true` for `mobile-release`): the build fails if no
`compose-mapping.txt` or `lint-results-*` report is found under `app/build/`,
instead of trusting the task graph.

### 4.1 Offline dependency cache (`client/mobile/deps.json`)

Enabling `lintVitalRelease` in the Nix sandbox requires the lint tool jars in
the pinned `mitmCache`. Probing `androidLintTool` (`gradle :app:dependencies
--configuration androidLintTool`, 66 jars) against `deps.json` showed that 54
artifacts were already pinned and only **12 jars** were missing — their POMs
(and `.module` files) were already in the lockfile, because nixpkgs'
`init-deps.gradle` calls `configuration.resolve()`, which downloads module
metadata but not artifacts; the jars are only fetched when lint actually runs:

| Repository | Missing jars added as `"jar"` on the existing metadata entries |
| :--- | :--- |
| `dl.google.com/dl/android/maven2` | `com.android.tools:play-sdk-proto:32.5.3`, `com.android.tools.external.com-intellij:intellij-core:32.5.3`, `…:kotlin-compiler:32.5.3`, `com.android.tools.external.org-jetbrains:uast:32.5.3`, `com.android.tools.lint:lint:32.5.3`, `…:lint-api:32.5.3`, `…:lint-checks:32.5.3`, `…:lint-gradle:32.5.3` |
| `repo.maven.apache.org/maven2` | `org.apache.groovy:groovy:4.0.29`, `org.apache.httpcomponents:httpclient:4.5.6`, `org.jetbrains.kotlin:kotlin-reflect:2.2.10`, `org.jetbrains.kotlin:kotlin-stdlib:2.2.10` |

`androidLintTool` is the complete lint tool dependency graph (`lint-gradle`
plus its transitive closure); the lint model/report tasks reuse the already
pinned AGP/AndroidX artifacts.

Re-enabling `produceReleaseComposeMapping` exposed a second, separate
configuration (`composeMappingProducerClasspath`) whose artifacts were also
metadata-only in `deps.json`; 4 more jars were added the same way:

| Repository | Missing jars added as `"jar"` on the existing metadata entries |
| :--- | :--- |
| `repo.maven.apache.org/maven2` | `org.jetbrains.kotlin:compose-group-mapping:2.4.21`, `org.jetbrains.kotlin:kotlin-stdlib:2.2.21`, `org.ow2.asm:asm:9.9.1`, `org.ow2.asm:asm-tree:9.9.1` |

In total **16 jars** were added to `deps.json` (12 lint tool + 4 compose
mapping); no POM/module entries were needed because all of them were already
pinned. If a future AGP/Kotlin bump changes either classpath, re-run the probes
and add any missing `jar`/`pom` entries with SRI `sha256-` hashes the same way
(see the commands below).

```sh
# Probe the lint tool classpath (needs network once):
cat > /tmp/print-lint.gradle <<'EOF'
gradle.projectsEvaluated {
  rootProject.allprojects { p ->
    p.tasks.register("printLintArtifacts") {
      doLast {
        def cfg = p.configurations.findByName("androidLintTool")
        cfg.incoming.artifactView { lenient = false }.artifacts.each { a ->
          println "ART|${a.id.componentIdentifier}|${a.file.name}|${a.file.absolutePath}"
        }
      }
    }
  }
}
EOF
nix develop -c bash -c 'cd client/mobile && gradle -I /tmp/print-lint.gradle :app:printLintArtifacts -q'
```

### 4.2 Lint toolchain workaround (`UnsafeOptInUsage*`)

`lintDebug` (and therefore the re-enabled `lintVitalRelease`, which runs the
same lint pass) crashed inside lint's own detector on the pinned AGP 9.5.3 /
lint 32.5.3 toolchain:

```text
androidx.annotation.experimental.lint.ExperimentalDetector.visitClass
  → KaFirKotlinPropertyKtParameterBasedSymbol.<init>   (lint/FIR bug)
while analyzing core/rust/RustBackend.kt
```

This is a lint/FIR toolchain crash, not a source violation. `build.gradle.kts`
therefore carries a narrow, documented workaround:

```kotlin
lint {
    disable += setOf("UnsafeOptInUsageError", "UnsafeOptInUsageWarning")
}
```

Only those two lint mirror checks (the `ExperimentalDetector` entry points) are
disabled; the Kotlin compiler still enforces opt-in usage through the
`-opt-in=…` compiler args in the same file. The workaround should be removed
once the AGP/lint FIR bug is fixed (then `lintVitalRelease` re-enables the
checks automatically). `docs/release-hardening.md` and the `build.gradle.kts`
comment are the record of why the two checks are off.

Confirmed after landing: `gradle :app:lintDebug` on the real build file (no
init script) is `BUILD SUCCESSFUL` — 0 errors, 61 warnings, 6 hints, no
detector crash — and the Nix `lintVitalRelease` pass is green as well.

### 4.3 Verification result

- `:app:lintVitalRelease` depends on `:app:compileReleaseKotlin`; the task graph
  (`gradle :app:lintVitalReportRelease --dry-run`) is
  `kspReleaseKotlin → compileReleaseKotlin → generateReleaseLintVitalReportModel
  → lintVitalAnalyzeRelease → lintVitalReportRelease`.
- `nix build .#mobile-release` **succeeds offline** with the pinned `deps.json`:
  `BUILD SUCCESSFUL in 6m 38s`, 55 tasks executed, including
  `produceReleaseComposeMapping`, `reportReleaseComposeMappingErrors`,
  `lintVitalAnalyzeRelease`, `minifyReleaseWithR8`, `mergeReleaseComposeMapping`,
  `lintVitalReportRelease`, `lintVitalRelease`, `packageRelease` and
  `assembleRelease`. The `installPhase` assertions for `compose-mapping.txt` and
  `lint-results-*` pass. Output:
  `/nix/store/…-luthesca-mobile-release-0.0.3/luthesca-mobile-release-unsigned.apk`
  (32,495,691 bytes).
- The artifact is unsigned as designed (`apksigner verify`: `DOES NOT VERIFY —
  Missing META-INF/MANIFEST.MF`) and contains no `libluthesca_core.so`
  (`unzip -l … | grep lib/` lists only the third-party `androidx.graphics.path`,
  `datastore_shared_counter`, `imagedecoder` and `ssiv_crop` libraries).
- Nix `git+file` note: the flake source snapshot only includes files tracked by
  git (or intent-to-add via `git add -N`). During the remediation wave, new
  untracked Kotlin files (`WorkDownloadStore.kt`, `EventStreamClient.kt`,
  `NotificationPermissionCoordinator`, …) caused KSP failures in the Nix build
  until they were staged; `git add -N` on the new `client/mobile` files resolved
  it. Stage new source files before running `nix build .#mobile`/`.#mobile-release`.
- `deps.json` was validated by the fixed-output deps derivation (all URLs + SRI
  hashes, including material 1.13.0 and the 16 added jars) and by the offline
  sandbox build above.

## 5. Native Rust core (`libluthesca_core.so`): not cross-compiled in Nix

**Decision:** `client/mobile/rust-core` is **not** cross-compiled inside Nix.
The Android native library is an explicit, opt-in host-side build; the Nix APK
packages (`nix build .#mobile`, `.#mobile-release`) never require it.

Rationale:

1. **Toolchain:** the pinned nixpkgs `rustc` (1.98.1) ships the host and
   `wasm32-unknown-unknown` std only — no `aarch64-linux-android` /
   `x86_64-linux-android` targets. Adding them would need a second Rust
   toolchain source (e.g. rust-overlay) or rustup, which the flake deliberately
   avoids.
2. **NDK:** the Nix Android SDK is composed with `includeNDK = false` in
   `client/mobile/package.nix`; no NDK is in the closure (and the NDK is a large
   unfree package). `cargo-ndk` is already in `devShellInputs`, but it needs an
   NDK on the host.
3. **Optional at runtime:** `RustBackendBridge.isLoaded` catches
   `UnsatisfiedLinkError` when `System.loadLibrary("luthesca_core")` fails and
   the app falls back to the Kotlin/Retrofit + `ChapterHtmlParser` path. Host
   JVM unit tests run without the `.so` by design.
4. **Reproducibility:** keeping the native build out of Nix keeps the release
   derivation deterministic and avoids shipping an unfree NDK in the closure.

### 5.1 Gating

`buildRustAndroid` in `client/mobile/app/build.gradle.kts` is opt-in:

- It runs only when `LUTHESCA_BUILD_RUST_CORE=1` is set (`onlyIf`); the task is
  not wired into `assembleDebug`/`assembleRelease`, so normal Gradle and Nix
  builds never touch the NDK.
- When requested without an NDK (`ANDROID_NDK_HOME` or `$ANDROID_HOME/ndk`), it
  fails fast with an actionable `GradleException` instead of skipping silently.
- It runs `cargo ndk -t arm64-v8a -t x86_64 -o app/src/main/jniLibs build
  --release`; the output `.so` files are build artifacts, not source (do not
  commit `app/src/main/jniLibs/`).

To produce a native-enabled APK on a host with an Android NDK and
`cargo-ndk` + the two Android Rust targets installed:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
export ANDROID_NDK_HOME=/path/to/android-ndk
nix develop -c bash -c 'cd client/mobile && LUTHESCA_BUILD_RUST_CORE=1 gradle :app:buildRustAndroid :app:assembleRelease'
# verify the library is packaged:
unzip -l app/build/outputs/apk/release/app-release-unsigned.apk | grep libluthesca_core
# → lib/arm64-v8a/libluthesca_core.so, lib/x86_64/libluthesca_core.so
```

A Nix-built APK without the opt-in has no `libluthesca_core.so` entry and uses
the Kotlin fallback. Verified on the Nix release artifact: `unzip -l
luthesca-mobile-release-unsigned.apk | grep 'lib/'` lists only
`androidx.graphics.path`, `datastore_shared_counter`, `imagedecoder` and
`ssiv_crop` — no `libluthesca_core.so`. (Note: `client/mobile/README.md` still names the library
`libluthesca_mobile_core.so`; the JNI loader and `Cargo.toml` use
`libluthesca_core.so` — docs-only drift, outside this change's scope.)

### 5.2 `rust-core` crate policy & quality gate

`client/mobile/rust-core` is a **standalone crate**, intentionally outside the
`server/Cargo.toml` workspace:

- it builds a `cdylib` + `rlib` for Android JNI (`jni`, bundled `rusqlite`,
  `reqwest` rustls) and keeps its own `Cargo.lock`;
- it stays on **edition 2021** and does not inherit the server workspace's
  edition-2024 lints; the server's `cargo fmt/clippy/test --manifest-path
  server/Cargo.toml` invocations never see it.

`scripts/check-rust-core.sh` closes that gap with the pinned host toolchain from
`nix develop`:

1. `cargo fmt --manifest-path client/mobile/rust-core/Cargo.toml --all --check`
2. `cargo clippy --manifest-path client/mobile/rust-core/Cargo.toml --all-targets --locked -- -D warnings`
3. `cargo test --manifest-path client/mobile/rust-core/Cargo.toml --locked`
   (skipped with `--no-tests`)

`--locked` keeps `Cargo.lock` authoritative (a stale lockfile fails the gate
instead of being rewritten silently). The script is wired into
`scripts/check-all.sh` as the `rust-core` gate; `--no-tests` skips its tests too
and `--only rust-core` runs just this gate. The existing flags (`--only`,
`--no-tests`, `--no-visual`, `--build-wasm`, `--strict`, `--fail-fast`,
`--verbose`) keep their behaviour.

## 6. WASM linker (`llvmPackages.lld`)

`scripts/build-wasm.sh` links the `wasm32-unknown-unknown` target with
`wasm-ld`/`lld` because the pinned nixpkgs rustc ships no bundled `rust-lld`.
`llvmPackages.lld` is in the flake's shared `nativeBuildInputs`, which feed both
the package derivations (`wasmAssets`, `luthesca-server`) and
`devShells.default`. Verified in the dev shell:

```text
$ nix develop -c bash -c 'command -v wasm-ld; command -v lld; wasm-ld --version'
/nix/store/…-lld-21.1.8/bin/wasm-ld
/nix/store/…-lld-21.1.8/bin/lld
LLD 21.1.8
```

`server/nix/devshell.nix`'s `shellHook` now also prints a warning at shell start
if neither `wasm-ld` nor `lld` is on `PATH`, so a broken linker setup fails
loudly before a WASM build rather than mid-link.

## 7. Network security / cleartext policy

`client/mobile/app/src/main/res/xml/network_security_config.xml` was a bare
global cleartext allow-list. The server ships **HTTP-only** (TLS is terminated by
an optional operator reverse proxy) and the mobile client is a self-hosted
client whose server origin is entered at runtime — typically a private LAN
address such as `http://192.168.1.10:8088` or an mDNS name.

**Decision:** cleartext stays permitted at the base level for the user-configured
self-hosted origin, and the policy is narrowed where the platform allows it:

- **Trust anchors pinned to the system CA store only** — user-installed CAs are
  not trusted, so a user-added CA cannot MITM HTTPS traffic. Debug builds
  additionally trust user CAs via `<debug-overrides>` for local self-signed
  test servers; release builds never do.
- **Public AO3 hosts deny cleartext** (`archiveofourown.org` +
  subdomains via a `cleartextTrafficPermitted="false"` `domain-config`): AO3 is
  fetched through the Luthesca server, but chapter HTML can reference public AO3
  asset URLs directly and must never downgrade to HTTP.
- **No debug signing / no debug trust weakening in release** (Sections 3–4).

Why the base cleartext allowance is not narrowed to private ranges: Android's
Network Security Config is static per APK and matches only exact host names or
DNS suffixes (`includeSubdomains`). It has **no CIDR / private-range matching and
no runtime allow-list API**. A strict `base-config` would block every
`http://<lan-ip>:8088` server, breaking the canonical self-hosted flow (the
Connect screen explicitly supports and warns about `http://` origins). The
allowance is therefore scoped by policy and compensating controls:

- all app traffic targets the user-configured server origin; `BearerAuthInterceptor`
  pins credentials to that origin (W0-M1) and strips auth cross-origin;
- the Connect screen shows a cleartext warning when the URL starts with
  `http://`;
- operators who front Luthesca with TLS get HTTPS-only traffic for the server;
  the cleartext allowance only applies to destinations the user explicitly
  configured.

Follow-up if an HTTPS-only profile is required: it needs either a runtime
host allow-list (not expressible in NSC; would require app-level network policy
work) or a build flavor that requires HTTPS and allowlists only loopback /
emulator hosts — out of scope for this XML-only change.

## 8. Quality gate changes

### 8.1 Modularity gate includes Kotlin

`scripts/check-modularity.sh` now collects `*.kt` alongside Rust/JS/MJS/CSS/
HTML/SQL/shell/Nix (both the `git ls-files` path and the tarball fallback), and
excludes Gradle build/cache directories (`client/mobile/.gradle`,
`client/mobile/.kotlin`; `app/build`, `build`, `rust-core/target` were already
excluded). File count went from 432 to 515 at first, and 559 once the new
Kotlin/test files from the remediation wave landed. `flake.nix` is no longer a
violation (241 LOC). The gate is **green** (`PASS`, 0 failures) after the
other tracks landed their splits (`NovelReaderScreen.kt`,
`MangaReaderScreen.kt`, `LuthescaDtos.kt`, `Ao3Screen.kt`, `series.js`,
`admin.rs`).

### 8.2 `check-all.sh`

- New gate `rust-core` runs after `test` and before `modularity`.
- `ALL_GATES` is now `fmt clippy test rust-core modularity wasm visual`.
- `--no-tests` skips both the server workspace tests and `rust-core` tests.
- `--only` accepts `rust-core`; all other gates/flags are unchanged.
- `scripts/check-rust-core.sh` also works standalone (`bash
  scripts/check-rust-core.sh [--no-tests] [--quiet]`).

## 9. Verification evidence & hand-off checklist

### 9.1 Verified in this change

| Check | Command | Result |
| :--- | :--- | :--- |
| Flake evaluates all outputs | `nix flake check --no-build` | **PASS** — packages `default/server/luthesca-server/wasmAssets/mobile/mobile-release`, apps, `nixosModules.default`, checks `module-hardening/config/imperative/libraries/settings-syntax/nixos-vm/nixos-vm-lifecycle`, `devShells.default` |
| Fast module contract checks | `nix build .#checks.x86_64-linux.{module-hardening,module-config,module-imperative,module-libraries,module-settings-syntax}` | all 5 built and pass after the flake split |
| Package names | `nix eval --raw .#server.name` etc. | `luthesca-server-0.1.6`, `luthesca-mobile-0.0.3`, `luthesca-mobile-release-0.0.3`, `luthesca-wasm-assets-0.1.6` |
| Dev shell toolchain | `nix develop -c bash -c 'command -v cargo; command -v gradle; command -v wasm-ld; command -v lld'` | cargo 1.98.0, Gradle 9.8.0, wasm-ld/lld 21.1.8 all on PATH |
| Dev shell still starts | `nix develop -c true` | exit 0 |
| Modularity gate | `bash scripts/check-modularity.sh` | **PASS** — 559 source files including `*.kt`, 0 failures; `flake.nix` 241 LOC |
| `rust-core` gate | `bash scripts/check-rust-core.sh` | **PASS** — fmt, clippy `-D warnings`, 17 tests |
| `check-all` wiring | `bash scripts/check-all.sh --only rust-core --no-tests` | PASS; `--help` lists `rust-core`; `--no-tests` skips its tests |
| Script syntax | `bash -n scripts/{check-modularity,check-all,check-rust-core,sign-mobile-release}.sh` | all OK |
| Release Nix build | `nix build .#mobile-release` | **PASS** — `BUILD SUCCESSFUL in 6m 38s`, 55 tasks incl. `lintVitalRelease`, `lintVitalAnalyzeRelease`, `lintVitalReportRelease`, `produceReleaseComposeMapping`, `mergeReleaseComposeMapping`; `installPhase` assertions pass; output `/nix/store/…-luthesca-mobile-release-0.0.3/luthesca-mobile-release-unsigned.apk` |
| Debug Nix build | `nix build .#mobile` | **PASS** — `BUILD SUCCESSFUL in 4m 38s`; `/nix/store/…-luthesca-mobile-0.0.3` |
| Release artifact shape | `apksigner verify` + `unzip -l` on the Nix APK | unsigned (`DOES NOT VERIFY — Missing META-INF/MANIFEST.MF`); no `libluthesca_core.so` in `lib/` |
| Gradle signing config | `gradle -q :app:help` with none / full / partial / missing-keystore env | none + full configure OK; partial env and missing keystore fail at configuration time with `GradleException` |
| Signing script | `scripts/sign-mobile-release.sh` with temp keystore on a copy of the debug APK | signed + `apksigner verify`: v2/v3 verified, cert DN `CN=Luthesca Test, O=Test, C=BR` |
| Signed Gradle release | `gradle :app:assembleRelease` with test keystore env | **PASS** — `BUILD SUCCESSFUL in 4m 5s`, lint/compose tasks ran; `app-release.apk` verifies (`V2 Signer: CN=Luthesca Test, O=Test, C=BR`); no `libluthesca_core.so` |
| Debug lint | `gradle :app:lintDebug` (real build file, no init script) | **PASS** — `BUILD SUCCESSFUL`, 0 errors, 61 warnings, 6 hints, no detector crash |
| Publish guard | `nix run .#publish-mobile-release` without env vars | exit 1, actionable message, `releases/` untouched |
| Publish signing | built `publish-mobile-release` with test keystore | signed + verified (V3.0 test cert), `releases/luthesca-mobile-v0.0.3-universal-release.apk` + `.sha256` OK; tracked `releases/` restored |
| Lint dependency probe | `gradle :app:dependencies --configuration androidLintTool` + artifact listing | 66 jars; 54 already pinned; 12 jars added to `deps.json` |
| Compose-mapping dependency probe | artifact listing for `composeMappingProducerClasspath` | 5 artifacts; 4 jars added to `deps.json` (16 jars total) |
| deps cache FOD | first phase of `nix build .#mobile-release` | all pinned URLs + SRI hashes (material 1.13.0 + 16 added jars + existing) fetched and verified |

### 9.2 Remaining hand-off checks (not run in this change)

1. `nix build .#server` — the server/WASM derivations changed because
   `server/nix/*` files are part of `src`; rebuild it (and re-run the VM checks
   via `nix flake check`) once the server tracks are green. Not run here (heavy;
   server agents were still editing).
2. `nixos-vm` / `nixos-vm-lifecycle` — evaluated by `nix flake check --no-build`
   after the split, but the VM boots were not run in this change.
3. `nix run .#publish-mobile-release -- --push` — the git commit/push branch was
   intentionally not exercised.
4. `LUTHESCA_BUILD_RUST_CORE=1 gradle :app:buildRustAndroid` — requires a host
   Android NDK + the two Android Rust targets; the gating (`onlyIf`, fail-fast
   `GradleException`, task not wired into assemble) was verified by
   configuration, not by a native cross-compile.
5. `nix run .#publish-mobile` (debug export) — unchanged; not re-run.
