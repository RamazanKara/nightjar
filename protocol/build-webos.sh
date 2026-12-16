#!/usr/bin/env bash
# Builds Nightjar for LG webOS TVs and packages it as an .ipk for webOS Dev Manager (or
# `ares-install`): protocol/target/webos/com.butterpollo.nightjar_<version>_arm.ipk.
#
# Needs rustup with the armv7-unknown-linux-gnueabi target and zig, which compiles the C parts
# (ring) and links against a glibc older than any webOS 24-26 TV's. No LG SDK or sysroot: the
# app opens SDL2, NDL DirectMedia and libopus at run time.
#
# SDL2 is webosbrew's SDL-webOS 2.30.12 (the build moonlight-tv ships), downloaded once from its
# GitHub release, checked against the SHA-256 below and packaged in lib/backports/: LG's own
# SDL 2.0.14 does not deliver the remote's arrow keys to the app. It keeps the soname
# libSDL2-2.0.so.0, so LG's NDL, which links that name, uses the same SDL and window.
#
# The TV's userland is 32-bit ARM with the soft-float calling convention (ld-linux.so.3), so the
# target is armv7-unknown-linux-gnueabi; the code itself still uses the VFP unit.
#
# Optional environment:
#   NIGHTJAR_WEBOS_OPUS=<libopus.so.0>       ship this libopus in lib/ instead of the TV's
#   NIGHTJAR_WEBOS_SDL=<libSDL2-2.0.so.0>    ship this SDL build instead of SDL-webOS 2.30.12
#   NIGHTJAR_WEBOS_SDL=system                ship none and use the TV's own SDL
#   NIGHTJAR_WEBOS_GLIBC=2.28                the glibc version linked against
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$here/.."
target=armv7-unknown-linux-gnueabi
glibc="${NIGHTJAR_WEBOS_GLIBC:-2.28}"
tools="$here/target/webos-tools"
out="$here/target/webos"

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
# Cortex-A9 is the oldest core webOS 5+ TVs have; -soft-float keeps the soft-float calling
# convention but lets the compiler use the FPU, as plx-native's shipping webOS Rust app does.
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_RUSTFLAGS="-C target-cpu=cortex-a9 -C target-feature=-neon,-soft-float"

cargo build --manifest-path "$here/Cargo.toml" -p nightjar-webos --release --target "$target"

sdl_release=release-2.30.12-webos.8
sdl_archive=SDL2-2.30.12-webos.tar.gz
sdl_sha256=451e636e88d52bdec15f1702a6903f4024748eff2727edf425f5aabbf2508960
sdl_dir="$here/target/webos-deps/sdl2-2.30.12-webos.8"
sdl_lib="$sdl_dir/x/lib/libSDL2-2.0.so.0.3000.12"
fetch_sdl() {
    if [ ! -f "$sdl_lib" ]; then
        mkdir -p "$sdl_dir"
        if [ ! -f "$sdl_dir/$sdl_archive" ]; then
            echo "Downloading $sdl_archive from webosbrew/SDL-webOS ($sdl_release)"
            curl -fsSL -o "$sdl_dir/$sdl_archive.part" \
                "https://github.com/webosbrew/SDL-webOS/releases/download/$sdl_release/$sdl_archive"
            mv "$sdl_dir/$sdl_archive.part" "$sdl_dir/$sdl_archive"
        fi
        echo "$sdl_sha256  $sdl_dir/$sdl_archive" | sha256sum -c --quiet - || {
            echo "$sdl_archive does not match its pinned SHA-256; delete $sdl_dir and retry" >&2
            exit 1
        }
        mkdir -p "$sdl_dir/x"
        tar xzf "$sdl_dir/$sdl_archive" -C "$sdl_dir/x" ./lib/libSDL2-2.0.so.0.3000.12
    fi
}

version="$(sed -n 's/.*versionName "\(.*\)".*/\1/p' "$root/app/build.gradle" | head -1)"
extra=()
if [ -n "${NIGHTJAR_WEBOS_OPUS:-}" ]; then
    extra+=(--lib "$NIGHTJAR_WEBOS_OPUS")
fi
case "${NIGHTJAR_WEBOS_SDL:-}" in
    system) ;;
    "") fetch_sdl; extra+=(--sdl "$sdl_lib") ;;
    *) extra+=(--sdl "$NIGHTJAR_WEBOS_SDL") ;;
esac
python3 "$root/scripts/package-webos.py" \
    --binary "$here/target/$target/release/nightjar" \
    --package-dir "$here/webos/package" \
    --version "$version" \
    --out "$out" \
    "${extra[@]}"
