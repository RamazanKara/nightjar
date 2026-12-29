"""Stage both providers with stand-ins for Go, CMake and the NDK's llvm-strip."""

import hashlib
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import build_networks
from libzt import build as libzt

CODE, SYMBOLS = b"code", b" and symbols"
ABI = "arm64-v8a"


class BuildAndroidTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.sdk = Path(temp.name).resolve() / "sdk"
        ndk = self.sdk.parent / "ndk"
        self.strip = ndk / "toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip"
        self.strip.parent.mkdir(parents=True)
        self.strip.touch()
        self.stripped = []
        for patcher in (
            patch.dict(os.environ, ANDROID_NDK_HOME=str(ndk)),
            patch.object(sys, "platform", "linux"),
            patch.object(build_networks, "prepare_go"),
            patch.object(libzt, "prepare", lambda work: (work / "REVISIONS").touch()),
            patch.object(libzt, "write_licenses"),
            patch("subprocess.run", self.run_tool),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)

    def run_tool(self, command, cwd=None, stdout=None, **_):
        if command[:2] == ("go", "build"):
            command[command.index("-o") + 1].write_bytes(CODE + SYMBOLS)
        elif command[0] == self.strip:
            self.assertEqual(command[1], "--strip-unneeded")
            self.stripped.append(command[2].name)
            command[2].write_bytes(command[2].read_bytes().removesuffix(SYMBOLS))
        elif command[0] == "cmake":
            (cwd / "build").mkdir(exist_ok=True)
            (cwd / "build/libzt.so").write_bytes(CODE + SYMBOLS)
        elif command[1].name == "notices.py":
            digest = hashlib.sha256(command[2].read_bytes()).hexdigest()
            stdout.write(f"{command[2].name} SHA256 {digest}\n".encode())
        else:
            self.assertEqual(command[1].name, "build.py")
            work = command[2] / "work"
            work.mkdir()
            libzt.build(work, command[2], ABI if "--android-abi" in command else None)

    def test_notices_hash_the_stripped_libraries_and_symbols_are_kept(self):
        build_networks.stage(self.sdk, ABI)
        self.assertEqual(self.stripped, ["librltsnet.so", "libzt.so"])
        for name in self.stripped:
            packaged = (self.sdk / "jniLibs" / ABI / name).read_bytes()
            self.assertEqual(packaged, CODE)
            notice = (self.sdk / "assets/overlay-notices" / ABI / (name + ".notices.txt")).read_text()
            self.assertEqual(notice.splitlines()[0], f"{name} SHA256 {hashlib.sha256(CODE).hexdigest()}")
            self.assertEqual((self.sdk / "debug-symbols" / ABI / name).read_bytes(), CODE + SYMBOLS)
        files = {path.relative_to(self.sdk).as_posix() for path in self.sdk.rglob("*") if path.is_file()}
        self.assertEqual(files, {f"{folder}/{ABI}/{name}{suffix}" for name in self.stripped for folder, suffix in (
            ("jniLibs", ""), ("assets/overlay-notices", ".notices.txt"), ("debug-symbols", ""))})

    def test_desktop_libraries_are_left_as_built(self):
        build_networks.stage(self.sdk)
        self.assertEqual(self.stripped, [])
        self.assertEqual({path.name for path in self.sdk.iterdir()}, {
            "librltsnet.so", "librltsnet.so.notices.txt", "libzt.so", "libzt.so.notices.txt"})
        self.assertEqual((self.sdk / "libzt.so").read_bytes(), CODE + SYMBOLS)


if __name__ == "__main__":
    unittest.main()
