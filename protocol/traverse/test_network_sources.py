"""Check that the generated SDK archive matches this checkout and contains only source."""

from pathlib import Path
import sys
import tarfile

from build_networks import ROOT
from libzt.build import REVISION


def check(path):
    with tarfile.open(path, "r:gz") as tar:
        names = set()
        for entry in tar:
            name = Path(entry.name).relative_to("network-sdk-sources")
            if not entry.isfile() or ".." in name.parts or name in names:
                raise ValueError(f"Unexpected archive member: {name}")
            if set(name.parts) & {".git", "controller", "nonfree", "web-client-prebuilt"}:
                raise ValueError(f"Unexpected upstream material: {name}")
            if b"\0" in tar.extractfile(entry).read():
                raise ValueError(f"Unexpected binary: {name}")
            names.add(name)

        def content(name):
            return tar.extractfile("network-sdk-sources/" + name).read()

        for name in ("build_networks.py", "build_android.py", "webos_networks.py", "apple_networks.py",
                     "libzt/build.py", "libzt/rubylight.patch",
                     "tsnet/main.go", "tsnet/pairing.go", "tsnet/interfaces_android.go", "tsnet/go.mod", "tsnet/go.sum"):
            if content(name) != (ROOT / name).read_bytes():
                raise ValueError(f"Stale {name}")
        for name in ("LICENSE.txt", "tsnet/vendor/tailscale.com/tsnet/tsnet.go",
                     "tsnet/vendor/tailscale.com/LICENSE", "libzt/upstream/src/Controls.cpp",
                     "libzt/upstream/ext/ZeroTierOne/node/Packet.cpp",
                     "libzt/upstream/ext/lwip/src/core/init.c",
                     "libzt/upstream/ext/lwip-contrib/ports/win32/sys_arch.c"):
            if not content(name):
                raise ValueError(f"Empty {name}")
        if REVISION.encode() not in content("README.md"):
            raise ValueError("Missing libzt revision")
        if Path("libzt/upstream/include/net/route.h") in names:
            raise ValueError("Use the platform SDK's route header")
        print(f"Checked {len(names)} files in {path}")


if __name__ == "__main__":
    check(sys.argv[1])
