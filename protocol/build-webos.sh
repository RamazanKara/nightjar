#!/usr/bin/env bash
# Builds Nightjar for LG webOS TVs and packages it as an .ipk for webOS Dev Manager (or
# `ares-install`): protocol/target/webos/com.butterpollo.nightjar_<version>_arm.ipk. One package
# serves every TV; what a TV can do Nightjar finds out there (src/ndl.rs, src/decoder_limit.rs).
#
# Beside it comes Nightjar Root, an app of its own for rooted TVs: the same crate with the feature
# `root`, as com.butterpollo.nightjar.root_<version>_arm-rooted.ipk.
#
# Needs rustup with the armv7-unknown-linux-gnueabi target, cmake, and zig, which compiles the C
# parts (ring, Opus) and links against the glibc of webOS 4 (2.24), older than any later TV's.
# With Zig 0.14.1 the program would export its own memcpy, sin and more, which LG's libraries
# would then use in place of the TV's; 0.15.2 exports none, and check_webos_package.py looks.
# No LG SDK or sysroot: the app opens SDL2, NDL DirectMedia and libopus at run time.
#
# SDL2 is webosbrew's SDL-webOS 2.30.12 (the build moonlight-tv ships), downloaded once from its
# GitHub release, checked against the SHA-256 below and packaged in lib/backports/: LG's own
# SDL 2.0.14 does not deliver the remote's arrow keys to the app. It keeps the soname
# libSDL2-2.0.so.0, so LG's NDL, which links that name, uses the same SDL and window.
#
# The TV's userland is 32-bit ARM with the soft-float calling convention (ld-linux.so.3), so the
# target is armv7-unknown-linux-gnueabi; the code itself still uses the VFP unit.
#
# TVs older than webOS 5 have no libopus, so Opus 1.5.2 is compiled from the pinned tarball below
# and shipped in lib/, where opus.rs looks when the TV has none of its own.
#
# Optional environment:
#   NIGHTJAR_WEBOS_OPUS=<libopus.so.0>       ship this libopus in lib/ instead of building one
#   NIGHTJAR_WEBOS_SDL=<libSDL2-2.0.so.0>    ship this SDL build instead of SDL-webOS 2.30.12
#   NIGHTJAR_WEBOS_SDL=system                ship none and use the TV's own SDL
set -euo pipefail

variant=both
if (( $# )); then
    if [[ $# != 2 || $1 != --variant || ! $2 =~ ^(standard|root|both)$ ]]; then
        echo 'Usage: build-webos.sh [--variant standard|root|both]' >&2
        exit 2
    fi
    variant=$2
fi

here="$(cd "$(dirname "$0")" && pwd)"
root="$here/.."
target=armv7-unknown-linux-gnueabi
glibc=2.24
# Absolute, so that zig-cc and zig-ar work from nested Cargo build scripts.
target_root="${CARGO_TARGET_DIR:-$here/target}"
case "$target_root" in
    /*) ;;
    *) target_root="$(pwd)/$target_root" ;;
esac
export CARGO_TARGET_DIR="$target_root"
tools="$target_root/webos-tools"
out="$target_root/webos"

command -v zig >/dev/null || { echo "zig is needed as the cross compiler (https://ziglang.org)" >&2; exit 1; }
rustup target list --installed 2>/dev/null | grep -qx "$target" || rustup target add "$target"

mkdir -p "$tools"
cat > "$tools/zig-cc" <<EOF
#!/usr/bin/env bash
# zig cc for the TV: drops the target flags cc-rs and rustc add for gcc and clang.
args=()
for a in "\$@"; do
  case "\$a" in
    --target=*|-march=*|-mfloat-abi=*|-mcpu=*) ;;
    *) args+=("\$a") ;;
  esac
done
exec zig cc -target arm-linux-gnueabi.$glibc -mcpu=cortex_a9 "\${args[@]}"
EOF
cat > "$tools/zig-ar" <<'EOF'
#!/usr/bin/env bash
exec zig ar "$@"
EOF
chmod +x "$tools/zig-cc" "$tools/zig-ar"

export CC_armv7_unknown_linux_gnueabi="$tools/zig-cc"
export AR_armv7_unknown_linux_gnueabi="$tools/zig-ar"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER="$tools/zig-cc"
# Cortex-A9 is the oldest core these TVs have; -soft-float keeps the soft-float calling
# convention but lets the compiler use the FPU, as plx-native's shipping webOS Rust app does.
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_RUSTFLAGS="-C target-cpu=cortex-a9 -C target-feature=-neon,-soft-float"

sdl_release=release-2.30.12-webos.8
sdl_archive=SDL2-2.30.12-webos.tar.gz
sdl_sha256=451e636e88d52bdec15f1702a6903f4024748eff2727edf425f5aabbf2508960
sdl_dir="$target_root/webos-deps/sdl2-2.30.12-webos.8"
sdl_lib="$sdl_dir/x/lib/libSDL2-2.0.so.0.3000.12"
fetch_sdl() {
    if [ ! -f "$sdl_lib" ]; then
        mkdir -p "$sdl_dir"
        if [ ! -f "$sdl_dir/$sdl_archive" ]; then
            echo "Downloading $sdl_archive from webosbrew/SDL-webOS ($sdl_release)"
            curl -fsSL --retry 5 -o "$sdl_dir/$sdl_archive.part" \
                "https://github.com/webosbrew/SDL-webOS/releases/download/$sdl_release/$sdl_archive"
            mv "$sdl_dir/$sdl_archive.part" "$sdl_dir/$sdl_archive"
        fi
        echo "$sdl_sha256  $sdl_dir/$sdl_archive" | sha256sum -c --quiet - || {
            echo "$sdl_archive does not match its pinned SHA-256; delete $sdl_dir and retry" >&2
            exit 1
        }
        mkdir -p "$sdl_dir/x"
        tar --no-same-owner -xzf "$sdl_dir/$sdl_archive" -C "$sdl_dir/x" ./lib/libSDL2-2.0.so.0.3000.12
    fi
}

opus_version=1.5.2
opus_archive="opus-$opus_version.tar.gz"
opus_sha256=65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1
opus_dir="$target_root/webos-deps/opus-$opus_version"
opus_lib="$opus_dir/build/libopus.so.0"
fetch_opus() {
    if [ ! -f "$opus_lib" ]; then
        mkdir -p "$opus_dir"
        # Two addresses of Opus's own, so that no release waits for one server.
        for from in "https://github.com/xiph/opus/releases/download/v$opus_version" \
            https://downloads.xiph.org/releases/opus; do
            [ ! -f "$opus_dir/$opus_archive" ] || break
            echo "Downloading $opus_archive from $from"
            if curl -fsSL --retry 5 --connect-timeout 20 -o "$opus_dir/$opus_archive.part" \
                "$from/$opus_archive" &&
                echo "$opus_sha256  $opus_dir/$opus_archive.part" | sha256sum -c --quiet -; then
                mv "$opus_dir/$opus_archive.part" "$opus_dir/$opus_archive"
            fi
        done
        echo "$opus_sha256  $opus_dir/$opus_archive" | sha256sum -c --quiet - || {
            echo "$opus_archive is missing or does not match its pinned SHA-256; delete $opus_dir and retry" >&2
            exit 1
        }
        tar --no-same-owner -xzf "$opus_dir/$opus_archive" -C "$opus_dir" --strip-components=1
        # Fixed point and no intrinsics: the oldest TVs, which need this copy, may lack NEON,
        # and stereo decode is cheap either way. -s keeps debug sections out of the package.
        cmake -S "$opus_dir" -B "$opus_dir/build" -DCMAKE_BUILD_TYPE=Release \
            -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=arm \
            -DCMAKE_C_COMPILER="$tools/zig-cc" \
            -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY -DBUILD_SHARED_LIBS=ON \
            -DCMAKE_SHARED_LINKER_FLAGS=-s \
            -DOPUS_FIXED_POINT=ON -DOPUS_DISABLE_INTRINSICS=ON \
            -DOPUS_BUILD_PROGRAMS=OFF -DOPUS_BUILD_TESTING=OFF
        cmake --build "$opus_dir/build" --parallel "${CARGO_BUILD_JOBS:-4}"
    fi
    cp "$opus_dir/COPYING" "$opus_dir/opus-COPYING"
}

version="$(sed -n 's/.*versionName "\(.*\)".*/\1/p' "$root/app/build.gradle" | head -1)"
extra=()
if [[ ${RUBYLIGHT_NETWORK_SDKS:-0} == 1 ]]; then
    extra+=(--notice "$root/CONTRIBUTORS.md")
    networks="$target_root/webos-networks"
    python3 "$here/traverse/webos_networks.py" "$networks"
    for lib in librltsnet.so libzt.so; do
        extra+=(--lib "$networks/$lib" --notice "$networks/$lib.notices.txt")
    done
fi
if [ -n "${NIGHTJAR_WEBOS_OPUS:-}" ]; then
    extra+=(--lib "$NIGHTJAR_WEBOS_OPUS")
else
    fetch_opus
    extra+=(--lib "$opus_lib" --notice "$opus_dir/opus-COPYING")
fi
case "${NIGHTJAR_WEBOS_SDL:-}" in
    system) ;;
    "") fetch_sdl; extra+=(--sdl "$sdl_lib") ;;
    *) extra+=(--sdl "$NIGHTJAR_WEBOS_SDL") ;;
esac
build=(cargo build --manifest-path "$here/Cargo.toml" -p nightjar-webos --profile webos --target "$target")
pack=(python3 "$root/scripts/package-webos.py"
    --binary "$target_root/$target/webos/nightjar"
    --package-dir "$here/webos/package"
    --version "$version"
    --max-glibc "$glibc"
    --out "$out"
    "${extra[@]}")
if [[ $variant != root ]]; then
    "${build[@]}"
    "${pack[@]}"
fi
if [[ $variant != standard ]]; then
    "${build[@]}" --features root
    "${pack[@]}" --variant "$here/webos/package/root"
fi
