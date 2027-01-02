#!/bin/sh
# Builds the architecture-specific Kodi add-on zip around a compiled nightjar-kodi binary.
#
#   client/kodi/bundle.sh <nightjar-kodi> <version> <out-dir> [--companion-dir DIR] [--max-glibc VER]
#
# Writes:
#   <out-dir>/script.nightjar/
#   <out-dir>/script.nightjar-<version>-<arch>.zip
#   <out-dir>/script.nightjar-<version>-<arch>.zip.sha256
#
# Companion shared libraries (loaded only by Nightjar via LD_LIBRARY_PATH, never by Kodi):
#   lib/aarch64/: libopus.so.0, libva.so.2, libva-drm.so.2 (absent from stock LibreELEC 12 RPi5)
#   lib/x86_64/:  libopus.so.0 only (keeps LibreELEC Generic's own libva matching its drivers)
set -eu

if [ $# -lt 3 ]; then
    echo "usage: bundle.sh <nightjar-kodi> <version> <out-dir> [--companion-dir DIR] [--max-glibc VER]" >&2
    exit 2
fi

bin=$1
version=$2
out=$3
shift 3

max_glibc=
companion_dir=${HOME}/.cache/more-devices/kodi/companion-libs
while [ $# -gt 0 ]; do
    case "$1" in
        --companion-dir) companion_dir=$2; shift 2 ;;
        --max-glibc) max_glibc=$2; shift 2 ;;
        *) echo "bundle.sh: unknown option '$1'" >&2; exit 2 ;;
    esac
done

arch=$(python3 - "$bin" <<'PY'
import struct, sys
with open(sys.argv[1], "rb") as fh:
    hdr = fh.read(20)
if len(hdr) < 20 or hdr[:4] != b"\x7fELF":
    sys.exit("bundle.sh: binary is not an ELF file")
machine = struct.unpack("<H", hdr[18:20])[0]
names = {62: "x86_64", 183: "aarch64"}
if machine not in names:
    sys.exit(f"bundle.sh: unsupported ELF machine {machine}")
print(names[machine])
PY
)

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
addon=$out/script.nightjar

rm -rf "$addon"
mkdir -p "$addon/bin" "$addon/licenses"
cp "$here/addon/script.nightjar/default.py" "$addon/default.py"
cp "$here/addon/script.nightjar/fetch_desktop.py" "$addon/fetch_desktop.py"
cp "$here/addon/script.nightjar/desktop_release.json" "$addon/desktop_release.json"
cp "$here/TESTER.txt" "$addon/TESTER.txt"
cp -r "$here/addon/script.nightjar/resources" "$addon/resources"
cp "$here/addon/script.nightjar/licenses/libopus0-copyright.txt" "$addon/licenses/libopus0-copyright.txt"
if [ "$arch" = "aarch64" ]; then
    cp "$here/addon/script.nightjar/licenses/libva2-copyright.txt" "$addon/licenses/libva2-copyright.txt"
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

# Bundle only this architecture's companion libraries under lib/<arch>/ so Kodi never loads them.
if [ "$arch" = "aarch64" ] && [ -d "$companion_dir/aarch64" ]; then
    mkdir -p "$addon/lib/aarch64"
    for soname in libopus.so.0 libva.so.2 libva-drm.so.2; do
        [ -e "$companion_dir/aarch64/$soname" ] && install -m 755 "$(readlink -f "$companion_dir/aarch64/$soname")" "$addon/lib/aarch64/$soname"
    done
elif [ "$arch" = "x86_64" ] && [ -d "$companion_dir/x86_64" ]; then
    mkdir -p "$addon/lib/x86_64"
    # Keep LibreELEC Generic's own libva/libva-drm matching its Intel/AMD video drivers.
    [ -e "$companion_dir/x86_64/libopus.so.0" ] && install -m 755 "$(readlink -f "$companion_dir/x86_64/libopus.so.0")" "$addon/lib/x86_64/libopus.so.0"
fi

# Validate addon.xml parses cleanly before zipping.
python3 - "$addon/addon.xml" <<'PY'
import sys, xml.etree.ElementTree as ET
tree = ET.parse(sys.argv[1])
root = tree.getroot()
assert root.tag == "addon", root.tag
assert root.attrib["id"] == "script.nightjar", root.attrib
PY

zip="script.nightjar-$version-$arch.zip"
(
    cd "$out"
    rm -f "$zip" "$zip.sha256"
    python3 -m zipfile -c "$zip" script.nightjar
    sha256sum "$zip" >"$zip.sha256"
)
echo "built $out/$zip"
