#!/usr/bin/env bash
# Build static native media libraries (SDL3, Opus, libde265, dav1d, decode-only FFmpeg) for iOS/iPadOS
# (device `iphoneos` or simulator `iphonesimulator`) or tvOS (`appletvos` or `appletvsimulator`).
# Prints `NIGHTJAR_IOS_PREFIX=<prefix>` on stdout.
set -euo pipefail
cache=${1:?usage: ios-deps.sh <absolute build cache> [iphoneos|iphonesimulator|appletvos|appletvsimulator] [arm64|x86_64]}
sdk=${2:-iphoneos}
arch=${3:-arm64}

case "$sdk" in
  iphoneos | iphonesimulator)
    export IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET:-16.0}
    deploy=$IPHONEOS_DEPLOYMENT_TARGET
    cmake_sys=iOS
    ;;
  appletvos | appletvsimulator)
    export TVOS_DEPLOYMENT_TARGET=${TVOS_DEPLOYMENT_TARGET:-17.0}
    deploy=$TVOS_DEPLOYMENT_TARGET
    cmake_sys=tvOS
    ;;
  *)
    echo "Unsupported Apple SDK: $sdk (expected iphoneos, iphonesimulator, appletvos or appletvsimulator)" >&2
    exit 1
    ;;
esac
case "$sdk" in
  iphoneos) min_flag="-miphoneos-version-min=$deploy" ;;
  iphonesimulator) min_flag="-mios-simulator-version-min=$deploy" ;;
  appletvos) min_flag="-mtvos-version-min=$deploy" ;;
  appletvsimulator) min_flag="-mtvos-simulator-version-min=$deploy" ;;
esac

case "$arch" in
  arm64) cpu=aarch64 ;;
  x86_64) cpu=x86_64 ;;
  *) echo "Unsupported Apple architecture: $arch" >&2; exit 1 ;;
esac

sysroot=$(xcrun --sdk "$sdk" --show-sdk-path)
clang_bin=$(xcrun --sdk "$sdk" --find clang)
clangxx_bin=$(xcrun --sdk "$sdk" --find clang++)
ar_bin=$(xcrun --sdk "$sdk" --find ar)
ranlib_bin=$(xcrun --sdk "$sdk" --find ranlib)
strip_bin=$(xcrun --sdk "$sdk" --find strip)

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ffmpeg_patches=("$here"/ffmpeg-patches/macos/*.patch)
sdl_patches=(
  "$here"/../vendor/sdl3-src/patches/metal-command-queue.patch
  "$here"/../vendor/sdl3-src/patches/ios-dualsense-triggers.patch
  "$here"/../vendor/sdl3-src/patches/mfi-back-buttons.patch
  "$here"/../vendor/sdl3-src/patches/ios-audio-session-close.patch
)
if [[ "$cmake_sys" == iOS ]]; then
  sdl_patches+=(
    "$here"/../vendor/sdl3-src/patches/metal-highlight-shoulder.patch
    "$here"/../vendor/sdl3-src/patches/metal-sharp-downscale.patch
    "$here"/../vendor/sdl3-src/patches/ios-display-rest.patch
    "$here"/../vendor/sdl3-src/patches/ios-pencil-hover-roll.patch
    "$here"/../vendor/sdl3-src/patches/metal-texture-pointer.patch
  )
else
  # HDR10 out of the Metal renderer: tvOS has no extended-range layer.
  sdl_patches+=(
    "$here"/../vendor/sdl3-src/patches/tvos-pq-present.patch
    "$here"/../vendor/sdl3-src/patches/tvos-back-leaves.patch
    "$here"/../vendor/sdl3-src/patches/tvos-remote-keys.patch
    "$here"/../vendor/sdl3-src/patches/tvos-keyboard-text.patch
    "$here"/../vendor/sdl3-src/patches/tvos-remote-swipe.patch
  )
fi
stamp=$(cat "$0" "${ffmpeg_patches[@]}" "${sdl_patches[@]}" | shasum -a 256 | cut -c1-12)
work="$cache/$sdk-$arch-$deploy-$stamp"
prefix="$work/prefix"
if [[ -f "$prefix/.complete" ]]; then
  echo "NIGHTJAR_IOS_PREFIX=$prefix"
  exit 0
fi

jobs=${JOBS:-$(getconf _NPROCESSORS_ONLN)}
build_tools=(cmake meson ninja pkg-config xcrun)
if [[ "$cmake_sys" == iOS ]]; then
  build_tools+=(xxd)
fi
for tool in "${build_tools[@]}"; do
  command -v "$tool" >/dev/null || { echo "$tool is required to build Nightjar for $sdk" >&2; exit 1; }
done
mkdir -p "$cache/downloads" "$work" "$prefix"

fetch() {
  local name=$1 url=$2 sha=$3 file
  file="$cache/downloads/${url##*/}"
  if ! echo "$sha  $file" | shasum -a 256 --check --status 2>/dev/null; then
    curl -fLsS --retry 4 --retry-all-errors --retry-delay 3 "$url" -o "$file.part.$$"
    echo "$sha  $file.part.$$" | shasum -a 256 --check --status
    mv "$file.part.$$" "$file"
  fi
  rm -rf "$work/$name"
  mkdir -p "$work/$name"
  tar -xf "$file" -C "$work/$name" --strip-components=1
}

fetch SDL https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20.tar.gz f3bb06f55bed9557227a700af2ea62e49497ebdf58037732a731a5fb3ef8581f
for change in "${sdl_patches[@]}"; do
  patch -d "$work/SDL" -p1 -f -F 0 <"$change" >&2
  echo "ios-deps: SDL patch applied: ${change##*/}" >&2
done
if [[ "$cmake_sys" == iOS ]]; then
  # metal-highlight-shoulder.patch, metal-sharp-downscale.patch: the patched shaders as text, for the renderer to compile on iPhone Duo.
  (cd "$work/SDL/src/render/metal" && cp SDL_shaders_metal.metal sdl_shaders_source && xxd -i sdl_shaders_source |
    sed 's/^unsigned /static const unsigned /' > SDL_shaders_metal_source.h && rm sdl_shaders_source)
fi
fetch ffmpeg https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz 8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e
for change in "${ffmpeg_patches[@]}"; do
  patch -d "$work/ffmpeg" -p1 -f <"$change" >&2
  echo "ios-deps: FFmpeg patch applied: ${change##*/}" >&2
done
fetch opus https://ftp.osuosl.org/pub/xiph/releases/opus/opus-1.6.1.tar.gz 6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1
fetch dav1d https://code.videolan.org/videolan/dav1d/-/archive/1.5.4/dav1d-1.5.4.tar.bz2 2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011
# libde265: the HEVC software floor (media/sw_hevc.rs), built static into the prefix as dav1d is.
fetch de265 https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz 554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905

common_cflags="-arch $arch -isysroot $sysroot $min_flag -ffile-prefix-map=$work=/nightjar-media"

cmake_library() {
  local name=$1
  shift
  rm -rf "$work/build-$name"
  cmake -S "$work/$name" -B "$work/build-$name" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_SYSTEM_NAME="$cmake_sys" \
    -DCMAKE_OSX_SYSROOT="$sysroot" \
    -DCMAKE_OSX_ARCHITECTURES="$arch" \
    -DCMAKE_OSX_DEPLOYMENT_TARGET="$deploy" \
    -DCMAKE_C_COMPILER="$clang_bin" \
    -DCMAKE_C_FLAGS="$common_cflags" \
    -DCMAKE_OBJC_FLAGS="$common_cflags" \
    -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY \
    -DCMAKE_INSTALL_PREFIX="$prefix" \
    -DCMAKE_INSTALL_LIBDIR=lib \
    "$@"
  cmake --build "$work/build-$name" --parallel "$jobs"
  cmake --install "$work/build-$name"
}

cmake_library SDL \
  -DSDL_STATIC=ON -DSDL_SHARED=OFF -DSDL_FRAMEWORK=OFF \
  -DSDL_TEST_LIBRARY=OFF -DSDL_TESTS=OFF -DSDL_EXAMPLES=OFF \
  -DSDL_VULKAN=OFF -DSDL_OPENGLES=OFF

cmake_library opus \
  -DBUILD_SHARED_LIBS=OFF -DOPUS_BUILD_PROGRAMS=OFF -DOPUS_BUILD_TESTING=OFF

# Use the SDK's C++ driver so CMake links libc++ for C++ targets. In libde265 1.1.3
# ENABLE_DECODER controls the dec265 command alone. The de265 library is always built.
cmake_library de265 \
  -DCMAKE_CXX_COMPILER="$clangxx_bin" -DCMAKE_CXX_FLAGS="$common_cflags" \
  -DBUILD_SHARED_LIBS=OFF -DENABLE_SDL=OFF -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SHERLOCK265=OFF

cat > "$work/ios.ini" <<EOF
[binaries]
c = ['$clang_bin', '-arch', '$arch', '-isysroot', '$sysroot', '$min_flag']
ar = '$ar_bin'
strip = '$strip_bin'
[host_machine]
system = 'darwin'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
[properties]
needs_exe_wrapper = true
EOF

dav1d_asm=()
if [[ "$arch" == x86_64 ]]; then
  dav1d_asm=(-Denable_asm=false)
fi

rm -rf "$work/dav1d-build"
meson setup "$work/dav1d-build" "$work/dav1d" \
  --prefix "$prefix" --libdir lib \
  --buildtype release --default-library static \
  -Denable_tools=false -Denable_tests=false \
  --cross-file "$work/ios.ini" ${dav1d_asm[@]+"${dav1d_asm[@]}"}
meson install -C "$work/dav1d-build"

export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
unset PKG_CONFIG_PATH
rm -rf "$work/ffmpeg-build"
mkdir -p "$work/ffmpeg-build"
(
  cd "$work/ffmpeg-build"
  export prefix
  ffmpeg_asm=()
  if [[ "$arch" == x86_64 ]]; then
    ffmpeg_asm=(--disable-x86asm)
  fi
  "$work/ffmpeg/configure" \
    --enable-static --disable-shared --disable-everything \
    --disable-autodetect --disable-programs --disable-doc \
    --disable-avdevice --disable-avfilter --disable-avformat \
    --disable-swscale --disable-swresample --disable-network \
    --enable-pic --enable-avcodec --enable-avutil \
    --enable-videotoolbox --enable-libdav1d \
    --enable-decoder=h264,hevc,av1,libdav1d \
    --enable-parser=h264,hevc,av1 \
    --enable-hwaccel=h264_videotoolbox,hevc_videotoolbox,av1_videotoolbox \
    --enable-cross-compile --target-os=darwin --arch="$cpu" \
    --pkg-config=pkg-config --pkg-config-flags=--static \
    --cc="$clang_bin" --ar="$ar_bin" --ranlib="$ranlib_bin" --strip="$strip_bin" \
    --sysroot="$sysroot" \
    --extra-cflags="$common_cflags" \
    --extra-ldflags="-arch $arch -isysroot $sysroot $min_flag" \
    ${ffmpeg_asm[@]+"${ffmpeg_asm[@]}"}
  make -j"$jobs"
  make install
)

mkdir -p "$prefix/licenses"/{SDL,FFmpeg,Opus,dav1d,libde265}
cp "$work/SDL/LICENSE.txt" "$prefix/licenses/SDL/"
cp "$work/ffmpeg/COPYING.LGPLv2.1" "$work/ffmpeg/LICENSE.md" "$prefix/licenses/FFmpeg/"
cp "${ffmpeg_patches[@]}" "$prefix/licenses/FFmpeg/"
cp "$work/opus/COPYING" "$prefix/licenses/Opus/"
cp "$work/dav1d/COPYING" "$prefix/licenses/dav1d/"
cp "$work/de265/COPYING" "$prefix/licenses/libde265/"
touch "$prefix/.complete"
echo "NIGHTJAR_IOS_PREFIX=$prefix"
