#!/usr/bin/env python3
"""Tests for gen_homebrew_cask.py and packaging/homebrew/Casks/nightjar.rb.in."""

from __future__ import annotations

import hashlib
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS_DIR))
import gen_homebrew_cask  # noqa: E402


class GenHomebrewCaskTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_renders_universal_dmg_cask_from_sha256sums_file(self):
        uni_sha = "d" * 64
        sums = self.root / "SHA256SUMS-7.4.0.txt"
        sums.write_text(
            f"{uni_sha}  nightjar-desktop-7.4.0-macos-universal.dmg\n"
            f"{'c' * 64}  nightjar-7.4.0.apk\n",
            encoding="utf-8",
            newline="\n",
        )
        out = self.root / "Casks" / "nightjar.rb"
        gen_homebrew_cask.main(["--version", "7.4.0", "--sha256sums", str(sums), "--out", str(out)])

        text = out.read_text(encoding="utf-8")
        self.assertNotIn("\r", text)
        self.assertIn('cask "nightjar" do\n', text)
        self.assertNotIn('arch arm:', text)
        self.assertIn('version "7.4.0"\n', text)
        self.assertIn(f'sha256 "{uni_sha}"\n', text)
        self.assertIn(
            'url "https://github.com/RamazanKara/nightjar/releases/download/v#{version}/nightjar-desktop-#{version}-macos-universal.dmg"\n',
            text,
        )
        # The app replaces itself (Update now), so a plain `brew upgrade` leaves it alone.
        self.assertIn('  auto_updates true\n  depends_on macos: :ventura\n', text)
        self.assertIn('app "Nightjar.app"\n', text)
        self.assertIn("Open Anyway", text)
        self.assertNotIn("--no-quarantine", text)
        self.assertNotIn("@VERSION@", text)
        self.assertNotIn("@SHA256@", text)
        # A zap removes the USB helper an administrator installed; an upgrade, which uninstalls
        # the old app first, must not.
        self.assertIn('  zap launchctl: "io.github.ramazankara.nightjar.usb-helper",\n', text)
        for left in (
            "/Library/Application Support/Nightjar/usb-approved",
            "/Library/LaunchDaemons/io.github.ramazankara.nightjar.usb-helper.plist",
            "/Library/PrivilegedHelperTools/io.github.ramazankara.nightjar.usb-helper",
        ):
            self.assertIn(f'        "{left}",\n', text)
        self.assertNotIn("\n  uninstall ", text)

    def test_hashes_universal_dmg_file_directly(self):
        dmg = self.root / "Nightjar-7.4.0-macos-universal.dmg"
        dmg.write_bytes(b"universal-dmg-bytes")
        out = self.root / "nightjar.rb"

        gen_homebrew_cask.main(
            [
                "--version",
                "7.4.0",
                "--universal-dmg",
                str(dmg),
                "--out",
                str(out),
            ]
        )
        text = out.read_text(encoding="utf-8")
        self.assertIn(f'sha256 "{hashlib.sha256(b"universal-dmg-bytes").hexdigest()}"\n', text)
        self.assertIn("macos-universal.dmg", text)

    def test_renders_legacy_split_arch_cask_from_sha256sums_file(self):
        arm_sha = "a" * 64
        intel_sha = "b" * 64
        sums = self.root / "SHA256SUMS-7.2.0.txt"
        sums.write_text(
            f"{arm_sha}  nightjar-desktop-7.2.0-macos-arm64.zip\n"
            f"{intel_sha}  nightjar-desktop-7.2.0-macos-x86_64.zip\n"
            f"{'c' * 64}  nightjar-7.2.0.apk\n",
            encoding="utf-8",
            newline="\n",
        )
        out = self.root / "Casks" / "nightjar.rb"
        gen_homebrew_cask.main(["--version", "7.2.0", "--sha256sums", str(sums), "--out", str(out)])

        text = out.read_text(encoding="utf-8")
        self.assertNotIn("\r", text)
        self.assertIn('cask "nightjar" do\n', text)
        self.assertIn('arch arm: "arm64", intel: "x86_64"\n', text)
        self.assertIn('version "7.2.0"\n', text)
        self.assertIn(f'sha256 arm:   "{arm_sha}",\n', text)
        self.assertIn(f'intel: "{intel_sha}"\n', text)
        self.assertIn(
            'url "https://github.com/RamazanKara/nightjar/releases/download/v#{version}/nightjar-desktop-#{version}-macos-#{arch}.zip"\n',
            text,
        )
        self.assertIn('depends_on macos: :ventura\n', text)
        self.assertIn('app "Nightjar.app"\n', text)
        self.assertIn("Open Anyway", text)
        self.assertNotIn("--no-quarantine", text)
        self.assertNotIn("@VERSION@", text)
        self.assertNotIn("@SHA256_ARM64@", text)
        self.assertNotIn("@SHA256_X86_64@", text)

    def test_hashes_legacy_zip_files_directly(self):
        arm_zip = self.root / "nightjar-desktop-7.2.0-macos-arm64.zip"
        intel_zip = self.root / "nightjar-desktop-7.2.0-macos-x86_64.zip"
        arm_zip.write_bytes(b"arm64-zip-bytes")
        intel_zip.write_bytes(b"intel-zip-bytes")
        out = self.root / "nightjar.rb"

        gen_homebrew_cask.main(
            [
                "--version",
                "7.2.0",
                "--arm64-zip",
                str(arm_zip),
                "--x86_64-zip",
                str(intel_zip),
                "--out",
                str(out),
            ]
        )
        text = out.read_text(encoding="utf-8")
        self.assertIn(hashlib.sha256(b"arm64-zip-bytes").hexdigest(), text)
        self.assertIn(hashlib.sha256(b"intel-zip-bytes").hexdigest(), text)

    def test_rejects_bad_version_bad_hash_or_missing_macos_entry(self):
        with self.assertRaisesRegex(ValueError, "invalid release version"):
            gen_homebrew_cask.render_cask(version="v7.4.0", sha256_universal="a" * 64)
        with self.assertRaisesRegex(ValueError, "64-character hex"):
            gen_homebrew_cask.render_cask(version="7.4.0", sha256_universal="not-a-hash")
        with self.assertRaisesRegex(ValueError, "64-character hex"):
            gen_homebrew_cask.render_cask(version="7.2.0", sha256_arm64="not-a-hash", sha256_x86_64="b" * 64)

        incomplete = self.root / "SHA256SUMS.txt"
        incomplete.write_text(f"{'a' * 64}  nightjar-desktop-7.2.0-macos-arm64.zip\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "macos-x86_64.zip"):
            gen_homebrew_cask.parse_sha256sums(incomplete, "7.2.0")


if __name__ == "__main__":
    unittest.main()
