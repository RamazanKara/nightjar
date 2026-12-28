"""Exercise provider checks with synthetic Mach-O payloads, without Xcode."""

import hashlib
from pathlib import Path
import struct
import tempfile
import unittest

from macos_networks import verify
from verify_networks import REVISION, ROOT, TAGS

TS = "librltsnet.dylib"
ZT = "libzt.dylib"
PIN = next(line for line in (ROOT / "tsnet/go.sum").read_text().splitlines()
           if line.startswith("tailscale.com v1.106.8 "))
ZT_RECORD = f"""{REVISION}
c53c6bd9c320ea839c525972d8afba448a58606e ext/ZeroTierOne
32708c0a8b140efb545cc35101ee5fdeca6d6489 ext/lwip
4fd612c9c72dfcd1db6618bd59c1a17d9f5b55f8 ext/lwip-contrib
Rubylight changes, 2026-12-28
--- LICENSE.txt ---
Apache License, Yann Collet, Cameron Desrochers, Swedish Institute
"""


def thin(lib, cpu):
    header = struct.pack("<8I", 0xFEEDFACF, cpu, 0, 6, 0, 0, 0, 0)
    deps = b"\ndep\t" + PIN.replace(" ", "\t").encode() + b"\n" if lib == TS else b""
    return header + deps + b"signature"


def record(lib, arch):
    digest = f"{lib} SHA256 {'0' * 64}\n"
    if lib == ZT:
        return digest + ZT_RECORD
    return (digest + f"go1.27.5 darwin {arch}\nBuild tags {TAGS}\n{PIN}\n"
            "--- tailscale.com/LICENSE ---\nlicense\n--- go1.27.5/LICENSE ---\nGo license\n")


class MacNetworksTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.app = Path(temp.name) / "Nightjar.app"
        self.frameworks = self.app / "Contents/Frameworks"
        self.licenses = self.app / "Contents/Resources/Licenses"
        self.frameworks.mkdir(parents=True)
        self.licenses.mkdir(parents=True)

    def stage(self, arch):
        for lib in (TS, ZT):
            arm = thin(lib, 0x0100000C)
            intel = thin(lib, 0x01000007)
            if arch == "universal":
                # lipo may write the slices in the opposite order to the notices.
                data = (struct.pack(">II", 0xCAFEBABE, 2)
                        + struct.pack(">5I", 0x01000007, 0, 48, len(intel), 0)
                        + struct.pack(">5I", 0x0100000C, 0, 48 + len(intel), len(arm), 0)
                        + intel + arm)
                text = "arm64\n" + record(lib, "arm64") + "\nx86_64\n" + record(lib, "amd64")
            elif arch == "arm64":
                data, text = arm, record(lib, "arm64")
            else:
                data, text = intel, record(lib, "amd64")
            (self.frameworks / lib).write_bytes(data)
            (self.licenses / (lib + ".notices.txt")).write_text(text)

    def test_digest_follows_signed_slices(self):
        for arch in ("arm64", "x86_64", "universal"):
            self.stage(arch)
            with self.assertRaisesRegex(ValueError, "digest"):
                verify(self.app, arch)
            verify(self.app, arch, refresh=True)
            verify(self.app, arch)
            if arch == "universal":
                text = (self.licenses / (TS + ".notices.txt")).read_text()
                for label, cpu in (("x86_64", 0x01000007), ("arm64", 0x0100000C)):
                    digest = hashlib.sha256(thin(TS, cpu)).hexdigest()
                    self.assertIn(f"{label}\n{TS} SHA256 {digest}", text)
            path = self.frameworks / ZT
            path.write_bytes(path.read_bytes()[:-1] + b"!")
            with self.assertRaisesRegex(ValueError, "digest"):
                verify(self.app, arch)

    def test_refresh_rejects_bad_architecture_and_truncation(self):
        self.stage("arm64")
        with self.assertRaisesRegex(ValueError, "Mach-O"):
            verify(self.app, "x86_64", refresh=True)
        self.stage("universal")
        path = self.frameworks / TS
        data = path.read_bytes()
        # Mismatched cputype in the first inner header, or overlapping fat entries.
        wrong_cpu = data[:52] + struct.pack("<I", 0x0100000C) + data[56:]
        overlap = data[:36] + struct.pack(">I", 48) + data[40:]
        for broken in (data[:-1], data[:12], wrong_cpu, overlap):
            path.write_bytes(broken)
            with self.assertRaisesRegex(ValueError, "Mach-O"):
                verify(self.app, "universal", refresh=True)

    def test_both_inventories_checked_before_refresh(self):
        for lib, old, new in ((TS, "darwin amd64", "darwin arm64"), (TS, "x86_64\n", "arm64\n"),
                              (TS, PIN, PIN + "extra"), (ZT, "Yann Collet", "missing"),
                              (ZT, "SHA256 ", "SHA256 !"), (TS, PIN, PIN + "\nextra SHA256 bad")):
            self.stage("universal")
            path = self.licenses / (lib + ".notices.txt")
            path.write_text(path.read_text().replace(old, new, 1))
            first = self.licenses / (TS + ".notices.txt")
            original = first.read_bytes()
            with self.assertRaises(ValueError):
                verify(self.app, "universal", refresh=True)
            self.assertEqual(first.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
