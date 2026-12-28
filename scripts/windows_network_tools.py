"""Select the MSYS2 cgo compiler and a native Windows CMake for the SDK jobs."""

import os
from pathlib import Path
import subprocess


def native_cmake():
    # PATH may resolve MSYS2's cmake, which lacks the Visual Studio generator.
    standalone = Path(os.environ["ProgramFiles"]) / "CMake/bin/cmake.exe"
    if standalone.is_file():
        return standalone
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    if vswhere.is_file():
        found = subprocess.check_output([
            vswhere, "-products", "*", "-utf8", "-find",
            r"Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe",
        ], encoding="utf-8-sig")
        for path in found.splitlines():
            if Path(path).is_file():
                return Path(path)
    raise SystemExit("Missing native CMake. Install standalone CMake or Visual Studio C++ CMake tools.")


def main():
    compiler = Path(os.environ["MSYS_ROOT"]) / os.environ["NETWORK_CC"]
    if not compiler.is_file():
        raise SystemExit(f"Missing cgo compiler: {compiler}")
    cmake = native_cmake()
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as env:
        print(f"NETWORK_CMAKE={cmake}", file=env)
        print(f"NETWORK_CC={compiler}", file=env)


if __name__ == "__main__":
    main()
