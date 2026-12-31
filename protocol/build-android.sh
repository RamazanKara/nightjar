#!/usr/bin/env bash
# Builds rubylight-protocol's C ABI for the Android client and refreshes the prebuilt static
# libraries the app links (app/src/main/jni/protocol/prebuilt/<abi>/librubylight_protocol.a).
#
# Needs rustup with the aarch64-linux-android, armv7-linux-androideabi, i686-linux-android and
# x86_64-linux-android targets, and llvm-ar
# and llvm-strip (any LLVM, including the NDK's). The library is no_std and depends only on
# libc, so no Android linker is involved: only the crate's own object is kept, which makes
# the committed archives a few tens of kilobytes.
# With --tests-only it stops after the tests, and needs nothing but Rust.
# Optional environment variables:
#   ANDROID_ABIS="arm64-v8a armeabi-v7a x86 x86_64" (space- or comma-separated; default: all 4)
#   NIGHTJAR_SKIP_PROTOCOL_TESTS=1 (skip workspace/doc tests; default: 0)
#   BUILD_ANDROID_SKIP_TESTS=1     (legacy alias for NIGHTJAR_SKIP_PROTOCOL_TESTS=1)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
out="$here/../app/src/main/jni/protocol/prebuilt"
ar="${LLVM_AR:-llvm-ar}"
strip="${LLVM_STRIP:-llvm-strip}"

# The desktop and webOS crates (desktop, desktop-media, desktop-ui, desktop-config, desktop-usb, webos) run in the desktop CI job.
if [ "${NIGHTJAR_SKIP_PROTOCOL_TESTS:-0}" != "1" ] && [ "${BUILD_ANDROID_SKIP_TESTS:-0}" != "1" ]; then
    if [ "${RUBYLIGHT_NO_NEXTEST:-0}" != "1" ] && command -v cargo-nextest >/dev/null 2>&1; then
        nextest_cfg=()
        if [ -f "$here/../../.config/nextest.toml" ]; then
            nextest_cfg=(--config-file "$here/../../.config/nextest.toml" --profile ci)
        fi
        cargo nextest run "${nextest_cfg[@]}" --manifest-path "$here/Cargo.toml" --workspace --exclude nightjar-desktop --exclude nightjar-desktop-media --exclude nightjar-desktop-ui --exclude nightjar-desktop-config --exclude nightjar-webos --exclude nightjar-desktop-usb --locked
        cargo test --doc --manifest-path "$here/Cargo.toml" --workspace --exclude nightjar-desktop --exclude nightjar-desktop-media --exclude nightjar-desktop-ui --exclude nightjar-desktop-config --exclude nightjar-webos --exclude nightjar-desktop-usb --exclude nightjar-android --locked --quiet
    else
        cargo test --manifest-path "$here/Cargo.toml" --workspace --exclude nightjar-desktop --exclude nightjar-desktop-media --exclude nightjar-desktop-ui --exclude nightjar-desktop-config --exclude nightjar-webos --exclude nightjar-desktop-usb --locked --quiet
    fi
fi

if [ "${1:-}" = --tests-only ]; then exit 0; fi

abis="${ANDROID_ABIS-arm64-v8a armeabi-v7a x86 x86_64}"
abis="${abis//,/ }"
read -r -a abi_list <<< "$abis"
if [ "${#abi_list[@]}" -eq 0 ]; then
    echo "ANDROID_ABIS must name at least one ABI" >&2
    exit 1
fi

for abi in "${abi_list[@]}"; do
    case "$abi" in
        arm64-v8a) target="aarch64-linux-android" ;;
        armeabi-v7a) target="armv7-linux-androideabi" ;;
        x86) target="i686-linux-android" ;;
        x86_64) target="x86_64-linux-android" ;;
        *)
            echo "unknown Android ABI in ANDROID_ABIS: $abi" >&2
            exit 1
            ;;
    esac
    # Fat LTO keeps rubylight-protocol-ffi + rubylight-protocol in one self-contained .o archive
    # member even while the workspace [profile.release] uses thin LTO for faster full-app builds.
    cargo build --manifest-path "$here/Cargo.toml" -p rubylight-protocol-ffi --release --locked --config 'profile.release.lto="fat"' --target "$target" --quiet
    archive="$here/target/$target/release/librubylight_protocol.a"
    work="$(mktemp -d)"
    (cd "$work" && "$ar" x "$archive")
    objects=("$work"/rubylight_protocol-*.o)
    if [ "${#objects[@]}" -ne 1 ]; then
        echo "expected one rubylight_protocol object in $archive, found ${#objects[@]}" >&2
        exit 1
    fi
    "$strip" --strip-debug "${objects[0]}"
    mkdir -p "$out/$abi"
    rm -f "$out/$abi/librubylight_protocol.a"
    "$ar" rcs --format=gnu "$out/$abi/librubylight_protocol.a" "${objects[0]}"
    rm -rf "$work"
    echo "$abi: $(wc -c < "$out/$abi/librubylight_protocol.a") bytes"
done
