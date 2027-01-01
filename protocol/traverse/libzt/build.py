"""Build the pinned ZeroTier Sockets SDK for the current desktop or one Android ABI."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

REVISION = "a707ea6ae0910efdc1125d04758c411e2e9ea4f9"
REPO = "https://github.com/zerotier/libzt.git"


def write_licenses(work, windows, notices):
    for license_file in (
        "LICENSE.txt", "ext/ZeroTierOne/LICENSE.txt", "ext/ZeroTierOne/COPYING",
        "ext/ZeroTierOne/ext/redis-plus-plus-1.3.3/LICENSE",  # Full Apache 2.0 text
        "ext/ZeroTierOne/ext/prometheus-cpp-lite-1.0/LICENSE",
        "ext/ZeroTierOne/ext/nlohmann/LICENSE.MIT",
        "ext/ZeroTierOne/ext/libnatpmp/LICENSE", "ext/ZeroTierOne/ext/miniupnpc/LICENSE",
        "ext/concurrentqueue/LICENSE.md", "ext/lwip/COPYING",
    ):
        print(f"\n--- {license_file} ---\n", file=notices)
        print((work / license_file).read_text(encoding="utf-8"), file=notices)

    # LZ4 is embedded in Packet.cpp. lwIP has individual contributor notices
    # in addition to the project COPYING file, including platform-specific ports.
    port = "win32" if windows else "unix/port"
    port_root = f"ext/lwip-contrib/ports/{port}"
    seen = set()
    for pattern in (
        "ext/ZeroTierOne/node/Packet.cpp", "src/lwipopts.h", f"{port_root}/sys_arch.c",
        f"{port_root}/include/**/*.h", "ext/lwip/src/core/**/*.c", "ext/lwip/src/api/*.c",
        "ext/lwip/src/netif/*.c", "ext/lwip/src/include/lwip/*.h",
        "ext/lwip/src/include/lwip/priv/*.h", "ext/lwip/src/include/lwip/prot/*.h",
        "ext/lwip/src/include/netif/*.h",
    ):
        for source in sorted(work.glob(pattern)):
            text = source.read_text(encoding="utf-8")
            for block in re.findall(r"/\*.*?\*/", text, re.S):
                key = " ".join(block.split())
                if "Redistribution" in block and "Copyright" in block and key not in seen:
                    seen.add(key)
                    print(f"\n--- {source.relative_to(work).as_posix()} ---\n", file=notices)
                    print(block, file=notices)
    if not any("Yann Collet" in key for key in seen) or not any("Swedish Institute" in key for key in seen):
        raise SystemExit("Missing LZ4 or lwIP source notices")


def checkout(work):
    def git(*args):
        subprocess.run(["git", *args], cwd=work, check=True)

    git("init", "--quiet")
    git("fetch", "--depth=1", REPO, REVISION)
    git("-c", "core.autocrlf=false", "checkout", "--detach", REVISION)
    git("-c", "core.autocrlf=false", "submodule", "update", "--init", "--depth=1", "--jobs=3")
    # Use the platform SDK's <net/route.h> on macOS.
    shutil.rmtree(work / "include/net")
    modules = subprocess.check_output(["git", "submodule", "status"], cwd=work, text=True)
    records = []
    for line in modules.splitlines():
        if not line.startswith(" "):
            raise SystemExit(f"Unexpected libzt submodule status: {line}")
        commit, path = line.split()[:2]
        records.append(f"{commit} {path}")
    (work / "REVISIONS").write_text("\n".join(records) + "\n", encoding="utf-8")


def prepare(work):
    cached = os.getenv("RUBYLIGHT_CI_LIBZT") if os.getenv("RUBYLIGHT_CI_LIBZT_REVISION") == REVISION else None
    if cached or os.getenv("NETWORK_SDK_OFFLINE") == "1":
        shutil.copytree(cached or Path(__file__).with_name("upstream"), work, dirs_exist_ok=True)
        subprocess.run(["git", "init", "--quiet"], cwd=work, check=True)
    else:
        checkout(work)
    # Normalize line endings for Windows checkouts of the client mirror.
    patch = Path(__file__).with_name("rubylight.patch").read_text(encoding="utf-8")
    subprocess.run(["git", "apply", "-"], cwd=work, input=patch.encode(), check=True)


def strip_android(library):
    """Strip the library in place and keep the unstripped copy in debug-symbols/ beside it."""
    symbols = library.with_name("debug-symbols")
    symbols.mkdir(exist_ok=True)
    shutil.copy2(library, symbols)
    ndk = Path(os.environ["ANDROID_NDK_HOME"])
    (strip,) = ndk.glob("toolchains/llvm/prebuilt/*/bin/llvm-strip*")
    subprocess.run([strip, "--strip-unneeded", library], check=True)


def write_notices(work, destination, notices, windows=False, extra_changes=None):
    print(destination.name, "SHA256", hashlib.sha256(destination.read_bytes()).hexdigest(),
          file=notices)
    print(REPO, REVISION, file=notices)
    print((work / "REVISIONS").read_text(encoding="utf-8"), end="", file=notices)
    print("Rubylight changes, 2026-12-28: build flags, service teardown, Windows UTF-8 paths and socket ABI checks.",
          file=notices)
    print("Rubylight changes, 2026-12-29: per-network socket binding and IPv4 subnet routes.", file=notices)
    if extra_changes:
        print(extra_changes, file=notices)
    write_licenses(work, windows, notices)


def build(work, output, android_abi, webos=False):
    def run(*args):
        subprocess.run(args, cwd=work, check=True)

    prepare(work)
    native = not (android_abi or webos)
    windows = sys.platform == "win32" and native
    options = [
        "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_POLICY_VERSION_MINIMUM=3.5",
        "-DALLOW_INSTALL_TARGET=OFF", "-DBUILD_STATIC_LIB=OFF",
        "-DBUILD_HOST_SELFTEST=OFF", "-DZTS_DISABLE_CENTRAL_API=ON",
        # The bundled prometheus-cpp-lite needs this header on new compilers.
        # Upstream sets OMIT_JSON_SUPPORT only for non-Windows builds. This SDK
        # omits the controller on all targets and has no nlohmann include path.
        "-DCMAKE_CXX_FLAGS=" + ("/std:c++17 /FIstdexcept /DOMIT_JSON_SUPPORT=1" if windows else "-include stdexcept"),
    ]
    arch = os.getenv("GOARCH")
    if sys.platform == "darwin" and native and arch:
        target = {"amd64": "x86_64", "arm64": "arm64"}[arch]
        options.append(f"-DCMAKE_OSX_ARCHITECTURES={target}")
    if windows:
        # A clean PC may have no Visual C++ Redistributable. libzt requests
        # CMake 3.0, so select CMP0091 before its first project() call.
        options.extend(["-DCMAKE_POLICY_DEFAULT_CMP0091=NEW",
                        "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded"])
        if arch == "arm64":
            options.extend(["-A", "ARM64"])
    if android_abi:
        ndk = Path(os.environ["ANDROID_NDK_HOME"]).resolve()
        options.extend([
            f"-DCMAKE_TOOLCHAIN_FILE={ndk}/build/cmake/android.toolchain.cmake",
            f"-DANDROID_ABI={android_abi}", "-DANDROID_PLATFORM=android-25",
            "-DZTS_NDK_ONLY=ON", "-DANDROID_STL=c++_static",
        ])

    # The packaging scripts put MSYS2 first for Rust and cgo. libzt uses MSVC.
    cmake_exe = os.environ.get("NETWORK_CMAKE", "cmake") if windows else "cmake"
    run(cmake_exe, "-S", ".", "-B", "build", *options)
    run(cmake_exe, "--build", "build", "--config", "Release", "--target", "zt-shared",
        "--parallel", os.getenv("CMAKE_BUILD_PARALLEL_LEVEL", "4"))
    name = "libzt.so"
    if windows:
        name = "zt-shared.dll"
    elif sys.platform == "darwin" and native:
        name = "libzt.dylib"
    (library,) = (work / "build").rglob(name)
    destination = output / ("libzt-shared.dll" if windows else name)
    shutil.copy2(library, destination)
    if android_abi:
        # Before the notices, which record the hash of the packaged bytes.
        strip_android(destination)
    with (output / (destination.name + ".notices.txt")).open("w", encoding="utf-8") as notices:
        write_notices(work, destination, notices, windows)
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--android-abi", choices=["arm64-v8a", "armeabi-v7a", "x86", "x86_64"])
    parser.add_argument("--webos", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output, prefix="zt-") as directory:
        build(Path(directory).resolve(), args.output.resolve(), args.android_abi, args.webos)
