"""Verify final package handling without signing or loading binaries."""

import hashlib
import struct
from pathlib import Path
import tarfile
import tempfile
import unittest
from zipfile import ZipFile

from test_macos_networks import ZT_RECORD
from verify_networks import ANDROID_TAGS, ROOT, TAGS, check_inventory, check_payload, verify, verify_linux, verify_linux_tar


class NetworkPayloadTest(unittest.TestCase):
    def setUp(self):
        pin = next(line for line in (ROOT / "tsnet/go.sum").read_text().splitlines()
                   if line.startswith("tailscale.com v1.106.8 "))
        self.inventory = (f"go1.27.5 windows amd64\nBuild tags {TAGS}\n{pin}\n"
                          "\n--- tailscale.com/LICENSE ---\nfixture license text\n"
                          "--- go1.27.5/LICENSE ---\nGo license text\n")
        linked = pin.replace(" ", "\t").encode()
        self.pe = b"MZ" + bytes(58) + b"\x40\0\0\0PE\0\0\x64\x86" + b"\ndep\t" + linked + b"\nsignature"

    def test_wrong_abi_or_missing_license(self):
        check_inventory("rltsnet.dll", self.pe, self.inventory, "amd64")
        check_inventory("rltsnet.dll", self.pe + self.pe, self.inventory, "amd64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            check_inventory("rltsnet.dll", self.pe, self.inventory, "arm64")
        for broken in (self.inventory.replace("h1:", "h1:a"), self.inventory.split("---")[0],
                       self.inventory.replace("tailscale.com/LICENSE", "tailscale.com/sub/LICENSE"),
                       self.inventory.replace("go1.27.5/LICENSE", "go1.27.5/PATENTS")):
            with self.assertRaisesRegex(ValueError, "license"):
                check_inventory("rltsnet.dll", self.pe, broken, "amd64")
        with self.assertRaisesRegex(ValueError, "empty license"):
            check_inventory("rltsnet.dll", self.pe, self.inventory.replace("fixture license text", ""), "amd64")
        with self.assertRaisesRegex(ValueError, "linked modules"):
            check_inventory("rltsnet.dll", self.pe + b"\ndep\tmissing\tv1\th1:other\n", self.inventory, "amd64")
        with self.assertRaisesRegex(ValueError, "missing"):
            check_inventory("libzt-shared.dll", self.pe, "--- LICENSE", "amd64")

    def test_windows_libzt_rejects_visual_cpp_runtime(self):
        for library, arch, imports in (
            ("butterpollo-rust-release/libzt-shared.dll", "amd64", ("MSVCP140.dll", "VCRUNTIME140.dll")),
            ("libzt-shared.dll", "amd64", ("VCRUNTIME140_1.dll", "msvcp140_atomic_wait.dll")),
            ("libzt-shared.dll", "arm64", ("msvcp140_2.DLL", "vcruntime140.dll", "ucrtbased.dll")),
        ):
            pe = self.pe if arch == "amd64" else self.pe.replace(b"PE\0\0\x64\x86", b"PE\0\0\x64\xaa")
            pe += b"\0KERNEL32.dll\0ucrtbase.dll\0msvcrt.dll\0"
            check_inventory(library, pe, ZT_RECORD, arch)
            for name in imports:
                with self.subTest(library=library, arch=arch, name=name):
                    with self.assertRaisesRegex(ValueError, r"Visual C\+\+ runtime") as error:
                        check_inventory(library, pe + name.encode() + b"\0", ZT_RECORD, arch)
                    self.assertIn(name, str(error.exception))

    def test_linux_targets_and_notice_integrity(self):
        for arch, machine in (("amd64", 62), ("arm64", 183)):
            elf = b"\x7fELF\x02\x01" + bytes(10) + bytes([3, 0, machine, 0]) + self.pe
            digest = hashlib.sha256(elf).hexdigest()
            inventory = self.inventory.replace("windows amd64", f"linux {arch}")
            name = "librltsnet.so"
            record = f"{name} SHA256 {digest}\n{inventory}".encode()
            check_payload(name, elf, record, arch, "linux")
            with self.assertRaisesRegex(ValueError, "architecture"):
                check_payload(name, elf, record, "amd64" if arch == "arm64" else "arm64", "linux")
            with self.assertRaisesRegex(ValueError, "does not match"):
                check_payload(name, elf + b"changed", record, arch, "linux")
            with self.assertRaisesRegex(ValueError, "unexpected tsnet build"):
                check_payload(name, elf, record.replace(b"linux", b"android"), arch, "linux")

    def test_mobile_apple_checks_the_signed_framework_and_go_target(self):
        for arch, cpu in (("arm64", 0x0100000C), ("amd64", 0x01000007)):
            binary = struct.pack("<II4xI", 0xFEEDFACF, cpu, 6) + self.pe
            inventory = self.inventory.replace("windows amd64", f"ios {arch}")
            digest = hashlib.sha256(binary).hexdigest()
            notice = f"rltsnet SHA256 {digest}\n{inventory}".encode()
            check_payload("rltsnet", binary, notice, arch, "ios")
            with self.assertRaisesRegex(ValueError, "does not match"):
                check_payload("rltsnet", binary + b"changed", notice, arch, "ios")
            with self.assertRaisesRegex(ValueError, "framework"):
                check_inventory("rltsnet", binary, inventory, "amd64" if arch == "arm64" else "arm64", "ios")

    def test_webos_requires_arm32_and_the_go_resolver(self):
        elf = b"\x7fELF\x01\x01" + bytes(10) + b"\x03\0\x28\0" + self.pe
        inventory = self.inventory.replace("windows amd64", "linux arm")
        name = "lib/librltsnet.so"
        check_inventory(name, elf, inventory.replace(TAGS, TAGS + ",netgo"), "arm", "webos")
        with self.assertRaisesRegex(ValueError, "unexpected tsnet build"):
            check_inventory(name, elf, inventory, "arm", "webos")
        with self.assertRaisesRegex(ValueError, "32-bit ARM"):
            check_inventory(name, elf[:4] + b"\x02" + elf[5:], inventory, "arm", "webos")

    def test_android_requires_its_own_tags_for_every_abi(self):
        for abi, arch, machine in (("arm64-v8a", "arm64", 183), ("armeabi-v7a", "arm", 40),
                                   ("x86", "386", 3), ("x86_64", "amd64", 62)):
            elf = b"\x7fELF" + bytes(14) + struct.pack("<H", machine) + self.pe
            name = f"lib/{abi}/librltsnet.so"
            inventory = self.inventory.replace("windows amd64", f"android {arch}")
            check_inventory(name, elf, inventory.replace(TAGS, ANDROID_TAGS), None)
            with self.assertRaisesRegex(ValueError, "unexpected tsnet build"):
                check_inventory(name, elf, inventory, None)

    def test_linux_rejects_symlinked_provider(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            (path / "librltsnet.so").symlink_to("elsewhere")
            with self.assertRaisesRegex(ValueError, "symlinked"):
                verify_linux(path, "amd64")
            tar = path / "nightjar.tar.gz"
            with tarfile.open(tar, "w:gz") as archive:
                archive.add(path / "librltsnet.so", "nightjar/librltsnet.so")
            with self.assertRaisesRegex(ValueError, "missing regular file"):
                verify_linux_tar(tar, "amd64")

    def test_windows_arm64_requires_native_library_and_inventory(self):
        pe = self.pe.replace(b"PE\0\0\x64\x86", b"PE\0\0\x64\xaa")
        check_inventory("rltsnet.dll", pe, self.inventory.replace("amd64", "arm64"), "arm64")
        with self.assertRaisesRegex(ValueError, "unexpected tsnet build"):
            check_inventory("rltsnet.dll", pe, self.inventory, "arm64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            check_inventory("libzt-shared.dll", self.pe, "", "arm64")

    def test_signature_changes_need_a_new_digest(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "nightjar.zip"
            digest = hashlib.sha256(self.pe).hexdigest()
            for header, error in [(f"Unsigned rltsnet.dll SHA256 {digest}", "does not match"),
                                  (f"rltsnet.dll SHA256 {digest}", "missing or empty libzt")]:
                with ZipFile(path, "w") as archive:
                    archive.writestr("rltsnet.dll", self.pe)
                    archive.writestr("rltsnet.dll.notices.txt", f"{header}\n{self.inventory}")
                with self.assertRaisesRegex(ValueError, error):
                    verify("windows", path)


if __name__ == "__main__":
    unittest.main()
