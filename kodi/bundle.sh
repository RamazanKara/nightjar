#!/bin/sh
# Builds the Kodi add-on zip around a compiled nightjar-kodi binary.
#
#   client/kodi/bundle.sh <nightjar-kodi> <version> <out-dir> [--bundle-libs] [--companion-dir DIR]
#
# Writes:
#   <out-dir>/script.nightjar/
#   <out-dir>/script.nightjar-<version>.zip
#   <out-dir>/script.nightjar-<version>.zip.sha256
#
# Companion shared libraries (loaded only by Nightjar via LD_LIBRARY_PATH, never by Kodi):
#   lib/aarch64/: libopus.so.0, libva.so.2, libva-drm.so.2 (absent from stock LibreELEC 12 RPi5)
#   lib/x86_64/:  libopus.so.0 only (keeps LibreELEC Generic's own libva matching its drivers)
#
# The --bundle-libs shared-library closure helper is adapted from Punktfunk
# (https://git.unom.io/unom/punktfunk), packaging/kodi/bundle.sh.
# Copyright (c) 2026 unom - Enrico Bühler (MIT OR Apache-2.0, used under MIT).
# Changed by Rubylight, 2027-01-02: added LibreELEC companion library packaging,
# addon.xml validation, SHA-256 output, and bundled third-party license notices.
set -eu

if [ $# -lt 3 ]; then
    echo "usage: bundle.sh <nightjar-kodi> <version> <out-dir> [--bundle-libs] [--companion-dir DIR]" >&2
    exit 2
fi

bin=$1
version=$2
out=$3
shift 3

bundle_libs=0
max_glibc=
companion_dir=${HOME}/.cache/more-devices/kodi/companion-libs
while [ $# -gt 0 ]; do
    case "$1" in
        --bundle-libs) bundle_libs=1; shift ;;
        --companion-dir) companion_dir=$2; shift 2 ;;
        --max-glibc) max_glibc=$2; shift 2 ;;
        *) echo "bundle.sh: unknown option '$1'" >&2; exit 2 ;;
    esac
done

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
addon=$out/script.nightjar

rm -rf "$addon"
mkdir -p "$addon/bin" "$addon/licenses"
cp "$here/addon/script.nightjar/default.py" "$addon/default.py"
cp "$here/addon/script.nightjar/discovery.py" "$addon/discovery.py"
cp "$here/addon/script.nightjar/fetch_desktop.py" "$addon/fetch_desktop.py"
cp "$here/addon/script.nightjar/desktop_release.json" "$addon/desktop_release.json"
cp "$here/TESTER.txt" "$addon/TESTER.txt"
cp -r "$here/addon/script.nightjar/resources" "$addon/resources"
if [ -d "$here/addon/script.nightjar/licenses" ]; then
    cp -r "$here/addon/script.nightjar/licenses/." "$addon/licenses/"
fi
cp "$repo/third-party/licenses/punktfunk-LICENSE-MIT.txt" "$addon/licenses/punktfunk-LICENSE-MIT.txt"
install -m 755 "$here/addon/script.nightjar/session.sh" "$addon/session.sh"
sed "s/@VERSION@/$version/g" "$here/addon/script.nightjar/addon.xml" >"$addon/addon.xml"
cp "$repo/client/protocol/webos/package/icon.png" "$addon/icon.png"
cp "$repo/client/protocol/webos/package/splash.png" "$addon/fanart.png"
cp "$repo/LICENSE" "$addon/LICENSE"

if [ -n "${STRIP:-}" ]; then
    "$STRIP" -o "$addon/bin/nightjar-kodi" "$bin"
else
    install -m 755 "$bin" "$addon/bin/nightjar-kodi"
fi
chmod 755 "$addon/bin/nightjar-kodi"

if [ -n "$max_glibc" ] && command -v readelf >/dev/null 2>&1; then
    python3 - "$addon/bin/nightjar-kodi" "$max_glibc" <<'PY'
import re, subprocess, sys
out = subprocess.check_output(["readelf", "--version-info", sys.argv[1]], text=True)
cap = tuple(int(x) for x in sys.argv[2].split("."))
vers = sorted({m.group(1) for m in re.finditer(r"GLIBC_([0-9.]+)", out)}, key=lambda v: tuple(int(x) for x in v.split(".")))
if vers and tuple(int(x) for x in vers[-1].split(".")) > cap:
    sys.exit(f"bundle.sh: {sys.argv[1]} requires GLIBC_{vers[-1]} > {sys.argv[2]}")
PY
fi

# Bundle LibreELEC companion libraries strictly inside lib/<arch>/ (by SONAME) so Kodi never loads them.
if [ -d "$companion_dir/aarch64" ]; then
    mkdir -p "$addon/lib/aarch64"
    for soname in libopus.so.0 libva.so.2 libva-drm.so.2; do
        [ -e "$companion_dir/aarch64/$soname" ] && install -m 755 "$(readlink -f "$companion_dir/aarch64/$soname")" "$addon/lib/aarch64/$soname"
    done
fi
if [ -d "$companion_dir/x86_64" ]; then
    mkdir -p "$addon/lib/x86_64"
    # Keep LibreELEC Generic's own libva/libva-drm matching its Intel/AMD video drivers.
    [ -e "$companion_dir/x86_64/libopus.so.0" ] && install -m 755 "$(readlink -f "$companion_dir/x86_64/libopus.so.0")" "$addon/lib/x86_64/libopus.so.0"
fi

if [ "$bundle_libs" -eq 1 ]; then
    libs=${LIBS:-/usr/lib/aarch64-linux-gnu}
    loader=ld-linux-aarch64.so.1
    mkdir -p "$addon/lib" "$addon/licenses"
    needed() {
        readelf -d "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'
    }
    add_lib() {
        file=$(readlink -f "$libs/$1")
        install -m 755 "$file" "$2"
        if command -v dpkg-query >/dev/null 2>&1; then
            pkg=$(dpkg-query -S "$file" "${file#/usr}" 2>/dev/null | head -n 1 | cut -d: -f1 || true)
            if [ -n "$pkg" ] && [ -f "/usr/share/doc/$pkg/copyright" ]; then
                install -m 644 "/usr/share/doc/$pkg/copyright" "$addon/licenses/$1.txt"
            fi
        fi
    }
    todo="libasound.so.2 libudev.so.1 $(needed "$bin")"
    while [ -n "$todo" ]; do
        next=
        for name in $todo; do
            if [ "$name" = "$loader" ]; then
                to=$addon/bin/$name
            else
                to=$addon/lib/$name
            fi
            [ -e "$to" ] && continue
            add_lib "$name" "$to"
            next="$next $(needed "$to")"
        done
        todo=${next# }
    done
    [ -e "$addon/bin/$loader" ] || add_lib "$loader" "$addon/bin/$loader"
fi

# Validate addon.xml parses cleanly before zipping.
python3 - "$addon/addon.xml" <<'PY'
import sys, xml.etree.ElementTree as ET
tree = ET.parse(sys.argv[1])
root = tree.getroot()
assert root.tag == "addon", root.tag
assert root.attrib["id"] == "script.nightjar", root.attrib
PY

zip="script.nightjar-$version.zip"
(
    cd "$out"
    rm -f "$zip" "$zip.sha256"
    python3 -m zipfile -c "$zip" script.nightjar
    sha256sum "$zip" >"$zip.sha256"
)
echo "built $out/$zip"
