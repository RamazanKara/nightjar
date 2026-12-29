"""Stage Android overlay libraries and notices for Gradle's -PoverlaySdk directory."""

import argparse
import os
from pathlib import Path
import platform
from build_networks import ANDROID_TAGS, stage

ABIS = {
    "arm64-v8a": ("arm64", "aarch64-linux-android"),
    "armeabi-v7a": ("arm", "armv7a-linux-androideabi"),
    "x86": ("386", "i686-linux-android"),
    "x86_64": ("amd64", "x86_64-linux-android"),
}


def compiler_env(abi):
    arch, triple = ABIS[abi]
    host = {"Linux": "linux", "Darwin": "darwin", "Windows": "windows"}[platform.system()]
    ndk = Path(os.environ["ANDROID_NDK_HOME"]).resolve()
    cc = ndk / "toolchains/llvm/prebuilt" / (host + "-x86_64") / "bin" / (triple + "25-clang")
    if host == "windows":
        cc = cc.with_suffix(".cmd")
    if not cc.is_file():
        raise SystemExit(f"Missing NDK compiler {cc}")
    env = dict(GOOS="android", GOARCH=arch, CC=str(cc))
    if arch == "arm":
        env["GOARM"] = "7"
    return env


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--abi", choices=ABIS, action="append", help="repeat to select ABIs")
    args = parser.parse_args()
    for abi in args.abi or ABIS:
        stage(args.output, abi, compiler_env(abi), tags=ANDROID_TAGS)
