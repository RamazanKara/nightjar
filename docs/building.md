# Building Nightjar

[Nightjar docs](index.md) › [For developers](index.md#for-developers)

## Try a first test

To contribute, fork [Rubylight](https://github.com/RamazanKara/Rubylight) and edit its [client/](https://github.com/RamazanKara/Rubylight/tree/main/client) folder. The [contributor guide](https://github.com/RamazanKara/Rubylight/blob/main/.github/CONTRIBUTING.md#your-first-change) shows how to find the code and run a focused test from that checkout.

If you cloned the standalone Nightjar mirror, try the [controller deadzone tests](../protocol/policy/src/controller/deadzone.rs) with Rust and Cargo. From the root of the clone, run this before setting up Android or signing keys.

```sh
cd protocol
cargo test --locked -p nightjar-policy --lib controller::deadzone::tests
```

Return to the Nightjar root for the Android commands below. In a Rubylight checkout that directory is `client/`.

## Install a published or development build

This page covers the Android app and the release workflow. The desktop client for Windows, Linux and macOS has its own [install](../protocol/desktop/README.md#installing) and [build](../protocol/desktop/README.md#building) steps, with the Mac's [build and verification](../protocol/desktop/README.md#macos) in the same guide.

Get published APKs from [Nightjar releases](https://github.com/RamazanKara/nightjar/releases), or build one yourself as described below. Open the APK on Android 7.1 or newer and allow installation from the app opening it; no root is needed. With USB debugging enabled, `adb install -r app-debug.apk` also installs it.

Updates require the same signing key. Debug APKs built on different machines use different keys; changing keys requires uninstalling the old app, which removes settings and pairing identity. The normal package ID remains `com.butterpollo.client`; debug builds use `com.butterpollo.client.debug` and a `(Debug)` label.

## Toolchain and source

Use JDK 21 and the Android SDK/NDK already installed on your machine. Android 16 Robolectric tests require JDK 21. The repository pins compile SDK 37, target SDK 36, minimum SDK 25, NDK `29.0.14206865`, Android Gradle Plugin `9.4.0` and Gradle `9.7.1`. Check [app/build.gradle](../app/build.gradle), [build.gradle](../build.gradle) and the [wrapper configuration](../gradle/wrapper/gradle-wrapper.properties) when updating the toolchain.

The SDK Manager package for compile SDK 37 is `platforms;android-37.0`, not `platforms;android-37`. Install it together with `build-tools;36.0.0`, `platform-tools` and `ndk;29.0.14206865` when preparing a clean build environment.

Clone the Android repository with its native submodules:

```sh
git clone --recurse-submodules https://github.com/RamazanKara/nightjar.git
cd nightjar
```

For an existing checkout:

```sh
git submodule update --init --recursive --jobs 2
```

[.gitmodules](../.gitmodules) identifies the native core submodule; recursive initialization includes its dependencies. Use a Windows JDK and Windows SDK for PowerShell, or Linux toolchains when building inside WSL. Set `JAVA_HOME` to the installed JDK 21 directory and `ANDROID_HOME` to the installed SDK, or use `sdk.dir` in untracked `local.properties`. SDK licenses and the pinned SDK/NDK must already be available.

## Build and tests

From the repository root in PowerShell:

```powershell
.\gradlew.bat --no-daemon --max-workers=2 :app:assembleDebug :app:lintDebug :app:testDebugUnitTest
```

On Linux/macOS:

```sh
bash gradlew --no-daemon --max-workers=2 :app:assembleDebug :app:lintDebug :app:testDebugUnitTest
```

`--no-daemon` avoids retaining a build daemon and `--max-workers=2` limits Gradle workers. Native make and unit-test forks are also capped at two in the app build (`-PunitTestForks=N` changes the forks; each takes up to 2 GB, and on CI's four cores four forks were slower than two). Add `--offline` only when the wrapper distribution and dependencies are cached; it does not supply missing artifacts. For a smaller arm64-only APK, add `-PabiFilters=arm64-v8a`; comma-separated ABI values are also accepted.

With the local build cache on (`org.gradle.caching=true` in `~/.gradle/gradle.properties`), another checkout or a clean build takes compiled classes and the Rust engine from the cache. A cold arm64 debug build and unit-test run in a second checkout dropped from 139 to 58 s.

The JVM suite includes Robolectric tests. Reports go to `app/build/reports/tests/testDebugUnitTest/index.html` and `app/build/reports/lint-results-debug.html`. A failed lint/test task is a failed check even when assembly succeeds.

CI distributes the suite across four workers using [measured class times](../app/test-shard-timings.properties). Add `-PtestShard=1/4` to run the first shard locally. New classes get an estimated weight until the next refresh. To refresh the weights, run `bash gradlew :app:testDebugUnitTest --rerun-tasks` without a shard or test filter, then `python3 scripts/update_test_shard_timings.py`. If you use a custom build directory, pass its `test-results` directory to the script.

The full CI validation build uses `-PrustProfile=android-ci` for the JNI libraries and runs `:app:lintRelease` in a separate job. Prerelease APKs and published builds keep the release profile.

CI rebuilds the Rust protocol libraries from source and runs all native regression tests on Linux, including ASan/UBSan and the production Rust parser:

```sh
bash scripts/test-native.sh
```

Independent native cases and differential seeds run in parallel. Set `TEST_NATIVE_JOBS=1` for serial output or choose a positive worker count to limit CPU use.

This requires a C/C++ compiler, OpenSSL development headers, Vulkan headers (from `ANDROID_NDK_HOME` or the system) and Rust. Gradle and the native runner apply the checked-in native fixes before compiling and fail if the patches do not apply. [The Android workflow](../.github/workflows/android.yml) runs in parallel jobs: the documentation checks below; the desktop client's tests and Clippy on Linux; a build of the debug and release APKs, uploading the debug APK as the `nightjar-debug` artifact; lint of debug and release; unit tests; and `scripts/test-native.sh`. Run by hand with a `prerelease_tag`, it also runs the emulator smoke test below and publishes a debug-signed arm64 APK as that prerelease. [The macOS workflow](../.github/workflows/macos.yml) builds, tests and packages the desktop client on Apple Silicon and Intel. [The iOS workflow](../.github/workflows/ios.yml) builds and verifies the release `.ipa` and simulator `.app` and launches Nightjar in the iOS Simulator. The optional [emulator smoke script](../scripts/emulator-smoke.py) requires an already configured Android SDK, Python and its expected AVD.

### UI smoke captures

`python scripts/emulator-smoke.py` runs a UI smoke test against a debug build in a disposable, headless emulator (the `sunset` Android 35 AVD by default). It installs the APK, serves a loopback server-info fixture, and walks pairing (PIN, one-time PIN, host details, manual addresses), PC profiles, every settings section, search, the PC menu, the bundled Help and global reset. Each run checks that the top app bar and content clear the system bars, that D-pad focus reaches Settings or Help from the home content, and that the app's crash buffer stays empty. The fixture holds the PIN prompt open; no pairing completes and no stream starts.

| Option | Effect |
| --- | --- |
| `--apk PATH` | Install another APK (default: the debug build). |
| `--avd NAME` or `NIGHTJAR_AVD` | Use another rootable Google APIs AVD. |
| `--port 5556` | Use another even console port from 5554 to 5682. The script refuses to replace an emulator already on its port and stops only its own. |
| `NIGHTJAR_EMULATOR_GPU`, `NIGHTJAR_BOOT_TIMEOUT` | Emulator GPU mode (default `swiftshader`) and boot timeout in seconds (default 180). |
| `--ui-only` | Run only the viewport matrix, without profile persistence and import validation. |
| `--ui-case NAME` | Select viewports, repeatable: `393dp-font-1`, `412dp-font-1`, `393dp-font-1.3`, `393dp-font-2`, `393dp-font-2-landscape`. |
| `--debug-only` | Run only the demo library, overlay and stream-menu fixtures; needs a debug APK and cannot be combined with `--ui-only` or `--ui-case`. |
| `--output-dir DIR` | Write screenshots and logs under `DIR` instead of the repository. |

The viewport matrix covers 393 dp and 412 dp at the default font size, and 393 dp at font scales 1.3 and 2.0, including landscape at 2.0; it checks screenshot dimensions, UI-tree rotation, and touch targets of at least 48 dp. Debug builds also exercise the demo home and library, library search through rotation, the performance overlay in all three modes, the first-stream hint, the on-screen gamepad and the real stream menu in each rotation, including its distance from display cutouts. Screenshots go to `docs/screenshots/ui-v2/`; UI dumps and logcat to `app/build/emulator-smoke/`.

Emulator runs verify layout and navigation. Decoder, custom GPU driver and latency behavior need a live stream on the target device.

## Variants and outputs

| Task | Package / output |
| --- | --- |
| `:app:assembleDebug` | `app/build/outputs/apk/debug/app-debug.apk` (`com.butterpollo.client.debug`) |
| `:app:assembleRelease` | `app/build/outputs/apk/release/app-release.apk` (`com.butterpollo.client`) |
| `:app:bundleRelease` | `app/build/outputs/bundle/release/app-release.aab` (`com.butterpollo.client`) |
| `protocol/build-webos.sh` | `protocol/target/webos/com.butterpollo.nightjar_<version>_arm.ipk`, the LG webOS app, and `com.butterpollo.nightjar.root_<version>_arm-rooted.ipk`, [Nightjar Root](webos.md#nightjar-root-for-rooted-tvs) for rooted TVs; needs rustup, zig and CMake ([Nightjar on LG webOS TVs](webos.md)). |
| `protocol/desktop/package-ios.py --ipa` | `protocol/target/aarch64-apple-ios/release/Nightjar-<version>-ios-arm64.ipa`, the iOS / iPadOS app; needs macOS, Xcode and `aarch64-apple-ios` ([Nightjar on iOS and iPadOS](ios.md)). |

For Google Play or another store that updates the app itself, add `-PgithubUpdates=false` to the release build: it hides the in-app updater and removes `REQUEST_INSTALL_PACKAGES` from the manifest (`app/src/store`). It also leaves out the Bluetooth HID rumble fallback and its `AndroidHiddenApiBypass` dependency (`BuildConfig.BLUETOOTH_HID_RUMBLE`), because Google Play restricts non-SDK bypass libraries. Every release build checks its merged manifest: the GitHub build must keep that permission, the store build must not have it.

Release builds enable R8 shrinking. The source namespace remains `com.limelight`; it is distinct from the Android package ID. The packaged locales are listed in `localeFilters` in `app/build.gradle` and in `app/src/main/res/xml/locales_config.xml`; see [translations](TRANSLATIONS.md).

## Release signing

The signing hook in [app/build.gradle](../app/build.gradle) reads these four values:

| Environment variable | Root `keystore.properties` entry |
| --- | --- |
| `BP_KEYSTORE` | `storeFile` |
| `BP_KEYSTORE_PASSWORD` | `storePassword` |
| `BP_KEY_ALIAS` | `keyAlias` |
| `BP_KEY_PASSWORD` | `keyPassword` |

Each nonempty environment variable overrides its matching property. Supply all four values using the existing release key. Relative keystore paths resolve from the repository root; use forward slashes in Windows property paths. The properties file and `*.jks`, `*.keystore`, `*.p12` and `*.pfx` files are ignored by Git. Never commit signing keys or passwords, regardless of filename.

Release builds require a dedicated signing key. Missing or partial signing configuration and the standard Android debug key fail the build, including when using the artifact helpers. CI uses a disposable validation key for minified build tests; it never publishes those release APKs. Updates must use the installed app's signing identity.

Create a signing key once and retain it for future updates. JDK 21 supplies `keytool`; it prompts for the keystore password:

```sh
keytool -genkeypair -keystore nightjar.keystore -alias nightjar -keyalg RSA -keysize 3072 -validity 10000
```

An unsigned APK produced outside the normal Gradle signing path cannot be installed directly. With Android SDK Build Tools on your PATH, copy it to `nightjar-unsigned.apk`, align it, sign with the same key and verify:

```sh
zipalign -P 16 -f 4 nightjar-unsigned.apk nightjar-aligned.apk
apksigner sign --ks nightjar.keystore --ks-key-alias nightjar --out nightjar.apk nightjar-aligned.apk
apksigner verify --verbose nightjar.apk
adb install -r nightjar.apk
```

See Android's [APK signing instructions](https://developer.android.com/tools/apksigner).

Build the release APK and bundle directly:

```powershell
.\gradlew.bat --no-daemon --max-workers=2 :app:assembleRelease :app:bundleRelease :app:lintRelease :app:testDebugUnitTest
```

Or use the artifact helper, which runs release lint and unit tests before building:

```powershell
.\scripts\build-release.ps1
```

The Linux helper is `bash scripts/build-release.sh`. Both helpers lint and build the universal APK and Play bundle with all four default ABIs (`arm64-v8a`, `armeabi-v7a`, `x86`, `x86_64`), then print SHA-256 hashes and byte sizes for both artifacts. They stop on validation/build failure and do not publish. Single-ABI builds are for explicit device testing, not the default downloadable release. Preserve `app/build/outputs/mapping/release/mapping.txt` and native debug symbols for the matching release.

Releases are built and signed by [`release.yml`](../.github/workflows/release.yml) when a `v*` tag is pushed (see below); publishing locally with `gh release create` and the release key also works. Test prereleases carry a debug-signed arm64 APK, `nightjar-arm64-debug.apk`, with the separate debug package ID and are never marked Latest.

### Betas

Rubylight's CI mirrors `client/` here once Nightjar's checks other than the Mac ones passed on its main (`nightjar-mirror.yml` in RamazanKara/Rubylight). When the maintainer starts it, its `beta.yml` publishes the beta `v<X.Y.Z>-beta.<N>`, with the same version as Rubylight's of that run and from the same commit there. If the exact tree has not arrived, the cut stops. [Its README](https://github.com/RamazanKara/Rubylight/blob/main/rust/release/README.md#beta-releases) has the version and how to start one. There is none without a change to the app. When `main` carries a beta number, a checked mirror push prepares the packages without release credentials. A newer push cancels that work. Candidates last five days. The tag commit adds only `RELEASE_NOTES.md` and pins the run and its artifact digests. The release checks each download, signs Windows and replaces the disposable Android signatures, checking the same APK and Play bundle payloads. Keep both R8 maps, native symbols and SDK sources from that run. Before numbering or with `rebuild=true`, the tag workflow builds the files itself. [The Apple packages follow](#apple-packages) as for a full release. In-app updates offer a beta only to players who turned on **Beta releases** (Settings → App); Google Play never takes one. A beta that fails leaves no tag, draft or files: `release.yml` deletes them. The first beta after a full release deletes the ones before it. Full releases stay manual.

### Releasing from CI

Pushing a tag such as `v4.0.1` first checks that the tag equals `v` plus `versionName` in `app/build.gradle`, then runs these jobs beside `preflight`, `sign-windows`, `play` and `pages-repos`. No Mac is among them: [the Apple packages follow](#apple-packages).

- **`desktop-windows` and `desktop-linux`** build the desktop client with `protocol/desktop/package-windows.ps1` and `package-linux.sh`, including the PyroWave SDK (`scripts/build-pyrowave-sdk.*`, pinned by `protocol/desktop-media/pyrowave-sdk.pin`; patch 0002 and the Windows build script come from the public Rubylight repository at the `RUBYLIGHT_SHA` in `release.yml` for Linux and in `.github/actions/windows-libraries` for Windows), and check that each unpacked package loads it. The Windows job runs natively for x86_64 (`windows-latest`, MSYS2 UCRT64 and Rust's GNU toolchain) and ARM64 (`windows-11-arm`, MSYS2 CLANGARM64 and Rust's gnullvm toolchain); both packages and installers must pass. It builds with `.github/actions/windows-libraries` and `windows-package`, and so does every push in the Rubylight repository, without signing. Linux releases require both x86_64 and aarch64. The native jobs load the Tailscale and ZeroTier libraries from each unpacked tarball, then check the installed DEB, RPM and Flatpak and the extracted AppImage against the same libraries and notices in clean distributions. Promotion checks both tarballs and the recorded hashes of all five formats per architecture.
- **`webos`** builds the one package for LG TVs (`com.butterpollo.nightjar_<version>_arm.ipk`) and Nightjar Root for rooted ones (`com.butterpollo.nightjar.root_<version>_arm-rooted.ipk`) with `.github/actions/webos-package`, which also checks that the programs and libraries in each finished `.ipk` fit every TV since webOS 4 and that only Nightjar Root holds a root command. No name of Nightjar Root's file may end in `_arm.ipk`: guides tell players to install the file with that ending. Rubylight's CI (`nightjar-webos.yml`) builds it the same way when a push touches it, with quicker linking. A release needs it. Homebrew Channel gets both apps, each with its own id and manifest, at `webos/repo.json` and at `webos44/repo.json`, the address TVs with webOS 4 were given until 8.1; keep both. A stable release also has `com.butterpollo.nightjar.manifest.json` and `com.butterpollo.nightjar.root.manifest.json` for webosbrew's app catalog.
- **`decky`** builds the Decky Loader plugin from `decky/package-lock.json` and packs `nightjar-decky.zip` with `decky/package_plugin.py`. It is optional: without it the release goes out with a warning, and DeckyHub keeps offering the previous plugin.
- **`android`**, beside the desktop jobs, builds the APK and the Google Play bundle with the release key, and checks that both are signed with the Nightjar certificate (SHA-256 `312ed322c7c29d1aec4fae4a3979ebcb557af44d821d7f4746c0968548eb630b`) and that the APK's ID is `com.butterpollo.client`. It hands them to `release` as an artifact kept for five days.
- **`release`** waits for the other jobs, so a failed required build publishes nothing, and publishes their files.

The release then receives these assets:

| Asset | Contents |
| --- | --- |
| `nightjar.apk`, `nightjar-<version>.apk` | The universal Android APK, also under a fixed name so `releases/latest/download/nightjar.apk` always serves the latest release |
| `nightjar-<version>.aab` | The Android bundle for Google Play (built with `-PgithubUpdates=false`: no in-app updater, no install permission) |
| `nightjar-<version>-mapping.txt`, `nightjar-<version>-play-mapping.txt`, `nightjar-<version>-native-debug-symbols.zip` | R8 mappings of the APK and of the bundle, and their native symbols, for reading crash traces |
| `nightjar-desktop-<version>-windows-<x86_64 or arm64>-setup.exe`, `…-windows-<x86_64 or arm64>.zip` | The Windows installer and portable archive, for x64 and ARM64 PCs |
| `nightjar-desktop-<version>-linux-<x86_64 or aarch64>.deb`, `.rpm`, `.tar.gz`, `nightjar-desktop-<version>-<x86_64 or aarch64>.AppImage`, `.flatpak` | The Linux packages |
| `nightjar-decky.zip` | The Decky Loader plugin for Steam Deck, when the release includes it. The name is fixed, so `releases/latest/download/nightjar-decky.zip` serves it from the latest release; if that one lacks it, the address answers 404 |
| `SHA256SUMS-<version>.txt` | SHA-256 of every file above |
| `nightjar-desktop-<version>-macos-universal.dmg` | Follows: universal `Nightjar.app` disk image for Apple Silicon and Intel Macs |
| `nightjar-ios-<version>-arm64.ipa` | Follows: universal iOS & iPadOS 16+ sideloadable `.ipa` (ad-hoc signed; re-signed by AltStore, SideStore, Sideloadly or Xcode) |
| `nightjar-tvos-<version>-arm64.ipa` | Follows: Apple TV 4K sideloadable `.ipa` (ad-hoc signed; needs re-signing with an Apple TV profile) |
| `nightjar-source.json` | AltStore's update source: the previous release's until this one's iPhone package is there |
| `SHA256SUMS-<version>-apple.txt` | SHA-256 of the Apple packages that are there |

A tag with a `-` suffix publishes a prerelease that is not marked Latest. CI replaces assets only on a draft release; on a published release it refuses to overwrite an existing asset. If the release does not exist, the workflow creates it using the matching `## New in <version>` section of `RELEASE_NOTES.md` via `scripts/extract_release_notes.py` (falling back to the Play changelog in `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt`, or the signing note alone if neither exists); you can still adjust the body afterwards with `gh release edit <tag> --notes-file <file>`. The release job does not run tests, so tag a commit whose `android.yml` run on main is green. Running the workflow by hand with `dry_run` (the default) builds and verifies everything without publishing; do that before the first real tag of a release.

It needs four repository secrets (Settings, Secrets and variables, Actions) and fails with a message naming any that is missing:

| Secret | Value |
| --- | --- |
| `NIGHTJAR_KEYSTORE_B64` | the release keystore file, base64-encoded |
| `NIGHTJAR_KEYSTORE_PASSWORD` | `storePassword` from `keystore.properties` |
| `NIGHTJAR_KEY_ALIAS` | `keyAlias` from `keystore.properties` |
| `NIGHTJAR_KEY_PASSWORD` | `keyPassword` from `keystore.properties` |

Set them with the GitHub CLI so no value lands in the shell history: pipe the keystore in from a file, and let `gh secret set` prompt for the rest.

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("C:\path\to\release-keystore")) | gh secret set NIGHTJAR_KEYSTORE_B64 -R RamazanKara/nightjar
gh secret set NIGHTJAR_KEYSTORE_PASSWORD -R RamazanKara/nightjar   # prompts
gh secret set NIGHTJAR_KEY_ALIAS -R RamazanKara/nightjar           # prompts
gh secret set NIGHTJAR_KEY_PASSWORD -R RamazanKara/nightjar        # prompts
```

The workflow passes them to Gradle as the `BP_*` variables above, so local builds and `keystore.properties` are unchanged, and it deletes the decoded keystore as soon as the build is verified.

**Dry run first.** Before the first real tag (and after changing the secrets or the workflow), start the workflow by hand from main: `gh workflow run release.yml -R RamazanKara/nightjar -f dry_run=true`, or Actions, Release, Run workflow. The commit that sets a release's version (`release(X.Y.Z): …`) starts its dry run by itself (`release-build.yml`), and the tag publishes exactly those files. It checks the secrets, decodes the keystore, builds, verifies the signatures and app IDs and deletes the keystore, but publishes nothing. Only a tag push (or a manual run on a tag with `dry_run` off) publishes.

**Signing the Windows files.** With the repository variable `CERTUM_SIGNING` set to `true`, the `sign-windows` job signs both Windows builds with the maintainer's Certum certificate before `release` writes the hashes: on one x64 runner it logs in to SimplySign (`scripts/certum-login.ps1`, with the `release-signing` environment's secrets), signs `nightjar.exe` and the unsigned runtime DLLs in each zip and rebuilds both installers signed (`scripts/sign-windows-release.ps1 -From`), and runs the install test on the signed x86_64 one. A dry run signs too, so it tests the login. If signing fails, nothing is published. The login is sent once, and only after both fields of its window read back right, as wrong codes lock the account: after a login that failed here or in Rubylight's repository, the job stops before its own (`scripts/signing_logins.py`) until the maintainer has looked at the account and a Signing check of Rubylight without `keep` has logged in. If the step's log ends with the script's own error and has no line "Sending the login", nothing was sent and that Signing check may run at once. For current releases, set `$env:RUBYLIGHT_NETWORK_SDKS = '1'` in the same PowerShell session to require both embedded providers and their notices in the x64 and ARM64 ZIPs. Leave this unset for older builds without the providers. On a PC where SimplySign Desktop is connected, `.\scripts\sign-windows-release.ps1 -Tag v<version>` signs an unsigned draft's Windows files and replaces them and `SHA256SUMS-<version>.txt`.

Use only trusted Nightjar builds as signing inputs. Before signing, `scripts/windows-release-payload.ps1` checks both ZIP inventories and the architecture and file type of each binary. Review the lists when dependencies or notices change. Valid embedded DLL signatures stay intact. The signing script checks new signatures against the signing certificate and requires timestamps in the repacked ZIPs before building the installers. The PyroWave build record describes the SDK before signing. Use `pwsh ./scripts/test-windows-release-payload.ps1` for offline tests or add `-From <folder> -Version <version>` to check both ZIPs without signing.

### Apple packages

The Mac, iPhone, iPad and Apple TV packages follow into the published release, so that no release waits for a Mac runner. [`release-apple.yml`](../.github/workflows/release-apple.yml) starts after a stable release and after each beta. It builds only what the release lacks, and only once the Mac tests of the same code passed in Rubylight (`nightjar-macos.yml`, `nightjar-ios.yml`). While they still run it ends, and starts again when they end. When they failed, it turns red and only these packages are missing: fix the cause on main and release the fix. It looks after the latest release and the newest beta only; for an older one start it by hand.

**Betas** build one at a time, and only the newest one waits. A full release runs beside them. Each beta gets one try once its tests have passed. If its tests failed, or a newer push to main cancelled them, the run only warns; if a package failed, start it by hand. A beta that a newer one has deleted meanwhile ends quietly. Nightjar offers a beta on a Mac, iPhone, iPad or Apple TV only once that device's package is there. AltStore's source and the Homebrew cask stay with full releases.

- **`mac`** builds the Apple Silicon slice (with `--pyrowave-metal`) and the Intel one with `protocol/desktop/package-macos.py --zip` on one Apple Silicon Mac, starts and checks the first, inspects the second, and merges them with `protocol/desktop/package-macos-universal.py` into one `.dmg` with `Nightjar.app` and an `Applications` shortcut.
- **`ios`** and then **`tvos`** build the `.ipa` files with `protocol/desktop/package-ios.py --ipa` and check them with `protocol/desktop/tests/verify_ios_bundle.py`.
- **`publish`** adds what was built, also when another package failed, writes `SHA256SUMS-<version>-apple.txt` and updates the Apple paragraph of the release text (`scripts/apple_release.py`). A published package is never replaced. The text comes last: when it doesn't name every package that is there, the next run repeats this step.
- **`homebrew`** then updates the tap. Nightjar for Mac offers the update once its disk image is there, and AltStore once the iPhone package is.

All of them carry an ad-hoc signature and are not notarized. If GitHub has no Mac for a job, [Retry unavailable Apple release runners](../.github/workflows/retry-apple-runner.yml) starts it again up to nine times, for about four hours; after that use **Re-run failed jobs**. By hand, `gh workflow run release-apple.yml -R RamazanKara/nightjar -f tag=v<version>` adds what a release or beta lacks. `-f build_only=true` builds main's packages without publishing.

### Refresh the release feeds

If GitHub has the latest stable release but Flatpak or LG webOS still lists an older version, run **Release** on `main` with `refresh_repositories` enabled. Leave `dry_run` enabled to check the feeds, then turn it off to publish them. The workflow verifies the existing downloads against both the release checksums and GitHub's asset digests. A release with a package of its own for webOS 4 (8.1 and earlier) leaves the LG feeds as they are. A package the release does not have skips only its own feed, which keeps its version, and the run ends with an error naming it. The ARM64 Flatpak is optional: without it the feed gets the new x86_64 version, keeps the ARM64 version it has, and the run only warns. A file that doesn't match its checksum stops the whole refresh. It leaves the apps, tags and Google Play unchanged. For the Homebrew tap run **Release Apple** instead.

### Google Play

Publishing a GitHub release (directly from `.github/workflows/release.yml` via `workflow_call`, or making a draft public by hand; betas and other prereleases are skipped) runs `.github/workflows/play.yml`. It downloads that release's `nightjar-<version>.aab`, the bundle's mapping and the native symbols and runs `scripts/play_upload.py`, which uploads them to Google Play and sets the release on one track with the notes from `fastlane/metadata/android/<locale>/changelogs/<versionCode>.txt` (`de` becomes `de-DE`; Play allows 500 characters per language). The track is the `PLAY_TRACK` repository variable (`beta` when unset; set `alpha` for closed testing). Production takes no uploads.

To release to everyone, wait until Google has approved the beta and it has proved itself, then run the workflow with `promote`:

```sh
gh workflow run play.yml -R RamazanKara/nightjar -f promote=true -f tag=v8.0.2
```

It sends the bundle the beta testers have, with its notes, to production in place of whatever still waits there. It refuses a version that Google has not approved for beta, one halted on beta, and one no newer than production's public release. A beta that turns out broken therefore just isn't promoted; halt it in Play Console.

To take back a production release that is not public yet, run it with `withdraw_production=true`. Production goes back to its public release. This cancels the open review, and Google reviews the remaining changes again, a beta included. It cannot recall a release that users already get, and it stops when it can't tell which release to go back to, for example after a halted rollout; use Play Console then. An upload or listing sync with `cancel_in_review=true` refuses while production has a release in review, because Google would submit that one again too.

Set the `PLAY_AUTO_UPLOAD` repository variable to `false` to pause automatic uploads on GitHub releases while still allowing manual `workflow_dispatch` runs:

```sh
gh variable set PLAY_AUTO_UPLOAD --body false -R RamazanKara/nightjar
gh variable delete PLAY_AUTO_UPLOAD -R RamazanKara/nightjar
```

Commits pass `changesInReviewBehavior=ERROR_IF_IN_REVIEW` by default so neither an automatic release nor a store listing sync silently cancels a Google Play review that is already in progress. When a review is active, automatic runs discard the uncommitted edit and exit cleanly with a warning; manual runs fail without cancelling the active review unless `cancel_in_review=true` is passed (for urgent hotfixes). If Play accepts only a draft release, the script uploads a draft and says so, and the release is rolled out in Play Console. To upload a release again or to another track, run the workflow by hand with the tag and track.

It needs the `PLAY_SERVICE_ACCOUNT_JSON` secret: the JSON key of a Google Cloud service account with the Google Play Android Developer API enabled in its project, invited in Play Console (Users and permissions) with release rights for Nightjar. Without it the run only leaves a notice. Set it from the key file and delete the file afterwards:

```powershell
Get-Content -Raw C:\path\to\key.json | gh secret set PLAY_SERVICE_ACCOUNT_JSON -R RamazanKara/nightjar
```

To check the key and its Play Console access without uploading anything, run the workflow by hand with `check_only`: it opens an edit, lists the tracks with the review state of the beta and production releases, and discards it. To push updated store listing copy and screenshots from `fastlane/metadata/android` without uploading a bundle, run it with `sync_listing=true`.

```sh
gh workflow run play.yml -R RamazanKara/nightjar -f check_only=true
gh workflow run play.yml -R RamazanKara/nightjar -f sync_listing=true
```

## Documentation checks

Use Python 3.10+ and Node.js 18+; these scripts use only standard libraries and do not install packages or contact the network.

```sh
python scripts/generate-settings.py
git diff --exit-code -- docs/settings.md
python scripts/test_gen_design_tokens.py
python scripts/test_play_upload.py
node --test scripts/check-doc-links.test.mjs scripts/build-release.test.mjs scripts/add-device-results.test.mjs scripts/device-docs.test.mjs scripts/device-results-issue.test.mjs
node scripts/check-doc-links.mjs
node scripts/device-docs.mjs --check
```

`build-release.test.mjs` runs `bash` and `sha256sum`; on Windows, run it under WSL or Git Bash with coreutils. `device-docs.mjs --check` fails when the device table in [devices.md](devices.md) differs from `site/data/device-results.json`.

Use `python3` instead of `python` where that is your Python 3 command. The generator reads the real XML and Java presets; it fails if a preference lacks usage guidance or a preset expression needs review. The CI documentation job regenerates the page and uses `git diff --exit-code -- docs/settings.md` to reject stale committed output.

The [Documentation workflow](../.github/workflows/docs.yml) checks documentation-only pushes to `main` and manual runs, which intentionally do not rebuild Android. Pull requests start no automatic checks on GitHub; contributors note what they tried locally and the maintainer tests accepted changes together with the branch they are merged into. Release-helper tests use a disposable fake Gradle launcher to verify task ordering, universal packaging and failure handling; the PowerShell helper receives a static parity check, not execution on Windows.

The link checker checks README and every Markdown page under `docs/`: relative file/image paths, filename case, Markdown heading fragments, explicit HTML anchors and reference links. External URLs are syntax-checked and counted, not fetched; an offline pass does not certify remote availability.
