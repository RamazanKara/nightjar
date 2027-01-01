#!/usr/bin/env bash
# Builds a release nightjar and packs it as a tar.gz, with the PyroWave SDK the GPU decoder
# loads at run time when one is given (the Linux counterpart of package-windows.ps1):
#
#   package-linux.sh -f <FFmpeg prefix from ffmpeg-decode-only.sh> [-s <PyroWave SDK folder from scripts/build-pyrowave-sdk.sh>]
#                    [-o <folder>] [-t <target dir>] [-v <version>]
#
# Needs the packages from README.md ("Building", Linux). SDL3 is linked statically (see
# Cargo.toml). FFmpeg is the decode-only build in -f (libavcodec, libavutil, libdav1d; the
# distributions' FFmpeg has other sonames than the build machine's, or is not installed, as on
# SteamOS): nightjar is linked against it with the run path $ORIGIN/lib, and the package ships
# the libraries in lib/. libopus and the desktop libraries (X11 or Wayland, audio, udev, libva,
# Vulkan) stay the system's, so the package lists what `ldd` finds for them (and, on Debian and
# Ubuntu, the packages that own them, in LINUX-RUNTIME.txt). -v names the
# package after a release version instead of the crate's (the release workflow passes the
# app version); the archive is nightjar-desktop-<version>-linux-<arch>.tar.gz. The unpacked
# archive is checked: every FFmpeg library nightjar loads must come from the archive.
# Release jobs set RUBYLIGHT_NETWORK_SDKS=1 before Cargo builds the client. This
# also builds tsnet and libzt and stages their notices beside the executable.
#
# With -s the package carries libpyrowave-shared.so next to the executable (nothing links it, the
# client loads it by path at run time), its build-info.txt as pyrowave-sdk-build-info.txt and
# its licences. The script refuses a library that is not the one pyrowave-sdk.pin names
# (commit, Granite, API, patches) or whose SHA-256 is not the one the build recorded, before the
# long build. With it the unpacked archive is also run as `nightjar --check-pyrowave` (see the end of
# the script). Without it the package has no GPU decoder and the client says so when asked for it.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
workspace=$(cd "$here/.." && pwd)
sdk=
out=$workspace/../dist
target=$workspace/target
version=
ffmpeg=
while getopts "f:s:o:t:v:" opt; do
	case $opt in
		f) ffmpeg=$OPTARG ;;
		s) sdk=$OPTARG ;;
		o) out=$OPTARG ;;
		t) target=$OPTARG ;;
		v) version=$OPTARG ;;
		*) exit 2 ;;
	esac
done
mkdir -p "$out"
out=$(cd "$out" && pwd)

[[ -n $ffmpeg ]] || { echo "error: -f <FFmpeg prefix> is required; build it with ffmpeg-decode-only.sh <ffmpeg source> <prefix>" >&2; exit 2; }
ffmpeg=$(cd "$ffmpeg" && pwd)
for lib in libavcodec libavutil libdav1d; do
	compgen -G "$ffmpeg/lib/$lib.so.*" >/dev/null || { echo "error: $ffmpeg/lib has no $lib.so.*; build it with ffmpeg-decode-only.sh" >&2; exit 1; }
done
# Pin the static HEVC decoder to the same prefix as its shipped source notice.
[[ -f "$ffmpeg/lib/libde265.a" ]] || { echo "error: $ffmpeg/lib/libde265.a is missing; rebuild with ffmpeg-decode-only.sh" >&2; exit 1; }
export NIGHTJAR_LIBDE265_DIR=$ffmpeg
# build.rs links this FFmpeg and sets the run path $ORIGIN/lib.
export NIGHTJAR_FFMPEG_DIR=$ffmpeg

# key=value lines (the pin, build-info.txt): the value of one key.
value() { sed -n "s/^[[:space:]]*$2=//p" "$1" | head -n1 | tr -d '\r' | sed 's/[[:space:]]*$//'; }

# The SDK is checked before the long build, so a wrong one fails in a second.
if [[ -n $sdk ]]; then
	sdk=$(cd "$sdk" && pwd)
	for path in "$sdk/libpyrowave-shared.so" "$sdk/build-info.txt" "$sdk/licenses"; do
		[[ -e $path ]] || { echo "error: $path is missing; build the SDK with scripts/build-pyrowave-sdk.sh" >&2; exit 1; }
	done
	pin=$workspace/desktop-media/pyrowave-sdk.pin
	for key in pyrowave_commit api_version patches; do
		[[ $(value "$sdk/build-info.txt" $key) == "$(value "$pin" $key)" ]] ||
			{ echo "error: the PyroWave SDK in $sdk has $key=$(value "$sdk/build-info.txt" $key), pyrowave-sdk.pin says $(value "$pin" $key)" >&2; exit 1; }
	done
	[[ $(value "$sdk/build-info.txt" granite_commit) == "$(value "$pin" granite_commit)"* ]] ||
		{ echo "error: the PyroWave SDK in $sdk has granite_commit=$(value "$sdk/build-info.txt" granite_commit), pyrowave-sdk.pin says $(value "$pin" granite_commit)" >&2; exit 1; }
	sha=$(sha256sum "$sdk/libpyrowave-shared.so" | cut -d' ' -f1)
	[[ $(value "$sdk/build-info.txt" so_sha256) == "$sha" ]] ||
		{ echo "error: libpyrowave-shared.so is $sha, build-info.txt recorded $(value "$sdk/build-info.txt" so_sha256): it is not the library that was built" >&2; exit 1; }
fi

(cd "$workspace" && cargo build --release -p nightjar-desktop -p nightjar-assistant --locked --target-dir "$target")
exe=$target/release/nightjar

[[ -n $version ]] || version=$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$workspace/Cargo.toml" | head -n1)
arch=$(uname -m)
name=nightjar-desktop-$version-linux-$arch
stage=$out/$name
rm -rf "$stage"
mkdir -p "$stage"
cp "$exe" "$stage/nightjar"
strip "$stage/nightjar"
install -Dm755 "$target/release/rubylight-mcp" "$stage/assistant/rubylight-mcp"
strip "$stage/assistant/rubylight-mcp"
size=$(stat -c %s "$stage/assistant/rubylight-mcp")
echo "Assistant helper ($arch): $size bytes"
((size <= 15000000)) || { echo "Assistant helper exceeds 15 MB" >&2; exit 1; }
runtime=("$stage/nightjar")
if [[ ${RUBYLIGHT_NETWORK_SDKS:-} == 1 ]]; then
	python3 "$workspace/traverse/build_networks.py" "$stage"
	runtime+=("$stage/librltsnet.so" "$stage/libzt.so")
fi
if [[ -n $sdk ]]; then
	cp "$sdk/libpyrowave-shared.so" "$stage/"
	cp "$sdk/build-info.txt" "$stage/pyrowave-sdk-build-info.txt"
	cp -r "$sdk/licenses" "$stage/licenses-pyrowave"
fi
cp "$here/README.md" "$stage/"
# sonora's BSD notice: the microphone's noise suppression and automatic gain are built in.
install -Dm644 "$here/assets/NOTICE-SONORA.txt" "$stage/licenses-sonora/NOTICE-SONORA.txt"
# Nightjar GPL-3.0 licence, contributors, Figtree OFL, and shader notices.
client_root=$(cd "$here/../.." && pwd)
install -Dm644 "$client_root/LICENSE.txt" "$stage/licenses-nightjar/Nightjar-GPL-3.0.txt"
install -Dm644 "$client_root/CONTRIBUTORS.md" "$stage/licenses-nightjar/CONTRIBUTORS.md"
install -Dm644 "$here/assets/Figtree-OFL.txt" "$stage/licenses-nightjar/Figtree-OFL.txt"
install -Dm644 "$here/assets/EguiFonts-LICENSES.txt" "$stage/licenses-nightjar/EguiFonts-LICENSES.txt"
install -Dm644 "$here/assets/NOTICE-DECODERS.txt" "$stage/licenses-nightjar/NOTICE-DECODERS.txt"
for notice in pyrowave_notices.txt NOTICE-FSR1.txt NOTICE-SGSR1.txt NOTICE-SOUNDS.txt PluginFonts-OFL.txt; do
	install -Dm644 "$client_root/app/src/main/assets/$notice" "$stage/licenses-nightjar/$notice"
done
# The desktop entry, the icon in the hicolor sizes and the AppStream data, laid out as under
# /usr/share: packaging/linux/build-packages.sh makes the .deb, .rpm and AppImage from them, and
# the AUR and Flatpak recipes install them from this archive.
app_id=io.github.ramazankara.nightjar
install -Dm644 "$here/packaging/linux/$app_id.desktop" "$stage/share/applications/$app_id.desktop"
install -Dm644 "$here/packaging/linux/$app_id.metainfo.xml" "$stage/share/metainfo/$app_id.metainfo.xml"
for icon in "$here"/packaging/icons/[0-9]*.png; do
	size=$(basename "$icon" .png)
	install -Dm644 "$icon" "$stage/share/icons/hicolor/${size}x$size/apps/$app_id.png"
done
# USB forwarding's root helper, its polkit policy and its udev rule (src/usb_linux.rs), which
# build-packages.sh installs under /usr; Nightjar installs them itself where a package didn't.
for file in nightjar-usb-helper $app_id.usb.policy 90-nightjar-usb.rules; do
	install -Dm644 "$here/packaging/linux/usb/$file" "$stage/usb/$file"
done
chmod 755 "$stage/usb/nightjar-usb-helper"
# Steam Controller (2026) hidraw access rule; installed by .deb/.rpm/AUR and shipped in tarballs.
install -Dm644 "$here/packaging/linux/udev/70-nightjar-steam-controller.rules" "$stage/udev/70-nightjar-steam-controller.rules"
# Flatpak Gamescope WSI launcher and load probe, consumed by the standalone Flatpak recipe
# (`io.github.ramazankara.nightjar.yml.in`) and stripped from .deb/.rpm/AppImage by build-packages.sh.
for file in VkLayer_FROG_gamescope_wsi.x86_64.json probe-gamescope-wsi.c nightjar-gamescope-launcher.sh; do
	install -Dm644 "$here/packaging/linux/flatpak/$file" "$stage/flatpak/$file"
done
chmod 755 "$stage/flatpak/nightjar-gamescope-launcher.sh"
# FFmpeg and dav1d, found through the executable's run path $ORIGIN/lib (and libavcodec's own,
# $ORIGIN, for libavutil and libdav1d). cp -a keeps the soname symlinks; the dev symlinks
# (libavcodec.so) and the build tree's pkg-config files and headers stay out.
mkdir "$stage/lib"
cp -a "$ffmpeg"/lib/lib*.so.* "$stage/lib/"
strip --strip-unneeded "$stage"/lib/lib*.so.*.*
for lib in "$stage"/lib/libav*.so.*; do
	[[ -L $lib ]] || readelf -d "$lib" | grep -Eq '(RPATH|RUNPATH).*\[\$ORIGIN\]' ||
		{ echo "error: ${lib##*/} has no run path \$ORIGIN, so it would not find its neighbours in lib/" >&2; exit 1; }
done
# The licences ffmpeg-decode-only.sh put in the prefix are part of the package: FFmpeg is LGPL,
# dav1d BSD and libde265 LGPLv3 (statically linked, with its source note), and the first two
# ship with the libraries.
for licence in licenses-ffmpeg/COPYING.LGPLv2.1 licenses-ffmpeg/LICENSE.md licenses-ffmpeg/SOURCE.txt licenses-dav1d/COPYING licenses-libde265/COPYING licenses-libde265/SOURCE.txt; do
	[[ -s $ffmpeg/$licence ]] || { echo "error: $ffmpeg/$licence is missing; build the prefix with ffmpeg-decode-only.sh" >&2; exit 1; }
done
cp -r "$ffmpeg/licenses-ffmpeg" "$ffmpeg/licenses-dav1d" "$ffmpeg/licenses-libde265" "$stage/"
# What the machine running it needs besides the C library and what the archive carries.
dependencies=$(ldd "${runtime[@]}")
grep -v " => $stage/" <<<"$dependencies" | sed -n 's/^[[:space:]]*\(lib[^ ]*\) => .*/\1/p' | sort -u >"$stage/system-libraries.txt"
{
	echo "Nightjar for Linux links these shared libraries directly (SDL3 is built in); the"
	echo "packages that provide them bring the rest. system-libraries.txt has the full ldd list."
	echo "FFmpeg's libavcodec and libavutil and libdav1d are in lib/ and are not the system's:"
	echo "the executable finds them there, so the FFmpeg of the distribution does not matter."
	echo "The libraries in lib/ need some more of the system's (libva and what it needs); they are listed too."
	echo
	# The executable's direct libraries and those of the shipped ones, minus what lib/ has.
	needed=$({ readelf -d "${runtime[@]}"; for lib in "$stage"/lib/lib*.so.*; do [[ -L $lib ]] || readelf -d "$lib"; done; } |
		sed -n 's/.*(NEEDED).*Shared library: \[\(lib[^]]*\)\].*/\1/p' | sort -u)
	while read -r lib; do
		[[ ! -e $stage/lib/$lib ]] || continue
		owner=
		if command -v dpkg >/dev/null; then
			path=$(awk -v lib="$lib" '$1 == lib && $2 == "=>" { print $3; exit }' <<<"$dependencies")
			owner=$(dpkg -S "$(readlink -f "$path")" 2>/dev/null | head -n1 | cut -d: -f1) || true
		fi
		echo "  $lib${owner:+  (Debian/Ubuntu package $owner)}"
	done < <(grep -vE '^lib(c|m|dl|pthread|rt|resolv|gcc_s|stdc\+\+)\.so' <<<"$needed")
	echo
	echo "SDL3 loads the X11 or Wayland, PulseAudio/PipeWire/ALSA and udev libraries of the desktop"
	echo "at run time; a desktop installation has them."
	echo
	if [[ -n $sdk ]]; then
		echo "PyroWave GPU decoding also needs a Vulkan 1.3 driver and the Vulkan loader (libvulkan1)."
	else
		echo "This package does not carry the PyroWave SDK: PyroWave GPU decoding needs"
		echo "libpyrowave-shared.so beside the executable (see README.md), a Vulkan 1.3 driver and"
		echo "the Vulkan loader (libvulkan1)."
	fi
} >"$stage/LINUX-RUNTIME.txt"
tar -C "$out" -czf "$out/$name.tar.gz" "$name"

# Regression check for the machines whose FFmpeg differs from this one's (a Steam Deck's): in the
# unpacked archive, every FFmpeg library nightjar loads must resolve inside the archive, and
# nothing may be missing. ldd follows the run paths, as the loader does.
unpacked=$(mktemp -d)
tar -C "$unpacked" -xzf "$out/$name.tar.gz"
cmp "$here/assets/NOTICE-DECODERS.txt" "$unpacked/$name/licenses-nightjar/NOTICE-DECODERS.txt"
if [[ ${RUBYLIGHT_NETWORK_SDKS:-} == 1 ]]; then
	(cd "$stage" && sha256sum lib{rltsnet,zt}.so{,.notices.txt}) |
		bash "$here/packaging/linux/check-networks.sh" "$unpacked/$name"
fi
"$unpacked/$name/assistant/rubylight-mcp" --version
resolved=$(ldd "$unpacked/$name/nightjar")
if grep -q 'not found' <<<"$resolved"; then
	echo "error: nightjar from the archive has libraries that are not found:" >&2
	grep 'not found' <<<"$resolved" >&2
	exit 1
fi
for lib in libavcodec libavformat libavutil libswscale libswresample libdav1d; do
	where=$(sed -n "s|^[[:space:]]*$lib\.so[^ ]* => \([^ ]*\) .*|\1|p" <<<"$resolved")
	[[ -z $where || $where == "$unpacked/$name/lib/"* ]] ||
		{ echo "error: nightjar from the archive loads $lib from outside it: $where" >&2; exit 1; }
done
[[ $(sed -n "s|^[[:space:]]*libavcodec\.so[^ ]* => \([^ ]*\) .*|\1|p" <<<"$resolved") == "$unpacked/$name/lib/"* ]] ||
	{ echo "error: nightjar from the archive does not load libavcodec from its lib/" >&2; exit 1; }
echo "ffmpeg check: $(grep -E 'libav|libsw|libdav1d' <<<"$resolved" | sed 's/^[[:space:]]*//; s/ (0x[0-9a-f]*)//' | tr '\n' ';')"
rm -rf "$unpacked"

# With the SDK, the unpacked archive must find and load the library (`nightjar --check-pyrowave`,
# no window needed). Exit 2 means it loaded but this machine has no usable Vulkan device (a CI
# runner); NIGHTJAR_REQUIRE_GPU_PROBE=1 asks for the device too.
if [[ -n $sdk ]]; then
	check=$(mktemp -d)
	tar -C "$check" -xzf "$out/$name.tar.gz"
	code=0
	"$check/$name/nightjar" --check-pyrowave "$check/report.txt" || code=$?
	echo "pyrowave check (exit $code): $(tr '\n' ';' <"$check/report.txt" 2>/dev/null)"
	if [[ $code != 0 && ( $code != 2 || -n ${NIGHTJAR_REQUIRE_GPU_PROBE:-} ) ]]; then
		echo "error: nightjar from the archive cannot use the PyroWave SDK it carries" >&2
		exit 1
	fi
	rm -rf "$check"
fi

(cd "$stage" && ls -l | tail -n +2 | awk '{printf "%12d  %s\n", $5, $9}')
echo "$out/$name.tar.gz: $(du -h "$out/$name.tar.gz" | cut -f1)"
