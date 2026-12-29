"""Bundle both SDKs' build inputs for all supported targets, using a Linux builder."""

import argparse
import gzip
import io
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

from build_networks import ANDROID_TAGS, ROOT, TAGS, WEBOS_TAGS, prepare_go
from libzt.build import checkout


def collect_go(sdk):
    tsnet = sdk / "tsnet"
    env = dict(os.environ, GOTOOLCHAIN="local", GOWORK="off", CGO_ENABLED="1")
    prepare_go(tsnet, env)
    subprocess.run(["go", "mod", "vendor"], cwd=tsnet, env=env, check=True)
    for lock in ("go.mod", "go.sum"):
        if (tsnet / lock).read_bytes() != (ROOT / "tsnet" / lock).read_bytes():
            raise SystemExit(f"Unexpected update to {lock}")

    # go mod vendor considers all tags, including the omitted web and debug UIs.
    vendor = tsnet / "vendor"
    shutil.rmtree(vendor / "github.com/tailscale/web-client-prebuilt")
    shutil.rmtree(vendor / "tailscale.com/util/eventbus/assets")
    (vendor / "github.com/go-json-experiment/json/api.png").unlink()
    for system in ("windows", "darwin", "ios", "linux", "android"):
        archs = ("amd64", "arm64", "arm", "386") if system == "android" else ("amd64", "arm64")
        if system == "linux":
            archs += ("arm",)
        for arch in archs:
            tags = ANDROID_TAGS if system == "android" else TAGS
            if (system, arch) == ("linux", "arm"):
                tags = WEBOS_TAGS
            subprocess.run(["go", "list", "-mod=vendor", "-deps", "-tags", tags, "."],
                           cwd=tsnet, env=dict(env, GOOS=system, GOARCH=arch, GOARM="7", GOPROXY="off"),
                           check=True, stdout=subprocess.DEVNULL)


def collect_libzt(work, sdk):
    checkout(work)
    # Copy only the SDK's CMake inputs. The core checkout also contains a
    # controller, prebuilt executables and unrelated third-party libraries.
    upstream = sdk / "libzt/upstream"
    core = "ext/ZeroTierOne/"
    patterns = [
        ".gitmodules", "REVISIONS", "LICENSE.txt", "CMakeLists.txt", "include/ZeroTierSockets.h",
        "src/*.cpp", "src/*.hpp", "src/*.h", "ext/THIRDPARTY.txt", "ext/concurrentqueue/*",
        "ext/lwip/COPYING", "ext/lwip/src/include/**/*.h", "ext/lwip/src/api/*.c",
        "ext/lwip/src/netif/*.c", "ext/lwip/src/core/**/*.c",
        "ext/lwip-contrib/ports/unix/port/include/**/*.h", "ext/lwip-contrib/ports/unix/port/sys_arch.c",
        "ext/lwip-contrib/ports/win32/include/**/*.h", "ext/lwip-contrib/ports/win32/sys_arch.c",
    ]
    patterns.extend(core + pattern for pattern in (
        "LICENSE.txt", "COPYING", "AUTHORS.md", "version.h", "include/*.h", "node/*",
        "osdep/*.hpp", "osdep/OSUtils.cpp", "osdep/PortMapper.cpp",
        "ext/libnatpmp/*.[ch]", "ext/libnatpmp/LICENSE", "ext/miniupnpc/*.[ch]",
        "ext/miniupnpc/LICENSE", "ext/nlohmann/LICENSE.MIT", "ext/nlohmann/json.hpp",
        "ext/prometheus-cpp-lite-1.0/*/include/**/*.h", "ext/prometheus-cpp-lite-1.0/LICENSE",
        "ext/redis-plus-plus-1.3.3/LICENSE",
    ))
    for pattern in patterns:
        files = list(work.glob(pattern))
        if not files:
            raise SystemExit(f"Missing libzt source: {pattern}")
        for path in files:
            dest = upstream / path.relative_to(work)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, dest)


def archive(sdk, output):
    # Normalize gzip, member ordering and metadata for reproducible checksums.
    with gzip.GzipFile(filename="", mode="wb", fileobj=output, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as tar:
            for path in sorted(sdk.rglob("*")):
                if path.is_dir():
                    continue
                info = tarfile.TarInfo(path.relative_to(sdk.parent).as_posix())
                data = path.read_bytes()
                if b"\0" in data:
                    raise SystemExit(f"Unexpected binary in SDK source: {info.name}")
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))


def bundle(output):
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        sdk = Path(temp) / "network-sdk-sources"
        for name in (
            "build_networks.py", "build_android.py", "webos_networks.py", "apple_networks.py",
            "libzt/build.py", "libzt/rubylight.patch",
            "libzt/README.md", "tsnet/README.md", "tsnet/notices.py", "tsnet/go.mod",
            "tsnet/go.sum", "tsnet/main.go", "tsnet/pairing.go", "tsnet/interfaces_android.go", "tsnet/main_test.go",
        ):
            (sdk / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, sdk / name)
        shutil.copyfile(ROOT.parents[1] / "LICENSE.txt", sdk / "LICENSE.txt")
        shutil.copyfile(ROOT / "libzt/SOURCES.md", sdk / "README.md")
        collect_go(sdk)
        work = Path(temp) / "libzt"
        work.mkdir()
        collect_libzt(work, sdk)
        staged = Path(temp) / "sources.tar.gz"
        with staged.open("wb") as stream:
            archive(sdk, stream)
        staged.replace(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="output .tar.gz path")
    bundle(parser.parse_args().output.resolve())
