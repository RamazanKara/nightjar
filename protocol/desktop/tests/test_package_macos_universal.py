#!/usr/bin/env python3
"""Cross-platform unit tests for package-macos-universal.py and verify_macos_bundle.py."""

from __future__ import annotations

import importlib.util
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

TESTS_DIR = Path(__file__).resolve().parent
DESKTOP_DIR = TESTS_DIR.parent


def _load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


_load_module("macos_dmg", DESKTOP_DIR / "macos_dmg.py")
pkg_macos = _load_module("package_macos", DESKTOP_DIR / "package-macos.py")
pkg_univ = _load_module("package_macos_universal", DESKTOP_DIR / "package-macos-universal.py")
verify_mod = _load_module("verify_macos_bundle", TESTS_DIR / "verify_macos_bundle.py")

MACHO_64_LE = bytes.fromhex("cffaedfe") + b"\x00" * 12


def _make_bundle(
    root: Path,
    arch: str,
    *,
    version: str = "7.4.0",
    min_os: str = "13.0",
    with_kosmickrisp: bool = False,
) -> Path:
    app = root / f"Nightjar-{arch}.app"
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Frameworks").mkdir(parents=True)
    (contents / "Resources" / "Licenses" / "FFmpeg").mkdir(parents=True)
    (contents / "_CodeSignature").mkdir(parents=True)
    (contents / "_CodeSignature" / "CodeResources").write_text("old-sig", encoding="utf-8")

    binary = contents / "MacOS" / "nightjar"
    binary.write_bytes(MACHO_64_LE + arch.encode())
    binary.chmod(0o755)

    helper = contents / "MacOS" / "nightjar-usb-helper"
    helper.write_bytes(MACHO_64_LE + b"helper-" + arch.encode())
    helper.chmod(0o755)

    sdl = contents / "Frameworks" / "libSDL3.0.dylib"
    sdl.write_bytes(MACHO_64_LE + b"sdl-" + arch.encode())
    sdl.chmod(0o755)

    (contents / "Resources" / "Nightjar.icns").write_bytes(b"icns\x00\x00\x00\x08")
    (contents / "Resources" / "Licenses" / "FFmpeg" / "0001.patch").write_text("patch", encoding="utf-8")

    if with_kosmickrisp:
        for name in ("libvulkan.1.dylib", "libvulkan_kosmickrisp.dylib", "libpyrowave-shared.dylib"):
            lib = contents / "Frameworks" / name
            lib.write_bytes(MACHO_64_LE + name.encode())
            lib.chmod(0o755)
        icd_dir = contents / "Resources" / "vulkan" / "icd.d"
        icd_dir.mkdir(parents=True)
        (icd_dir / "kosmickrisp_icd.json").write_text('{"ICD":{"library_path":"../../../Frameworks/libvulkan_kosmickrisp.dylib"}}\n', encoding="utf-8")
        for lic in (
            "Mesa/MIT",
            "Mesa/KosmicKrisp-copyright.txt",
            "SPIRV-Tools/LICENSE",
            "SPIRV-Headers/LICENSE",
            "Vulkan-Loader/LICENSE.txt",
            "PyroWave-SDK-LICENSE",
        ):
            target = contents / "Resources" / "Licenses" / lic
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("license", encoding="utf-8")

    info = {
        "CFBundleExecutable": "nightjar",
        "CFBundleIdentifier": "io.github.ramazankara.nightjar.macos",
        "CFBundleShortVersionString": version,
        "LSMinimumSystemVersion": min_os,
        "DTXcode": "1600" if arch == "arm64" else "1540",
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    return app


class PackageMacosUniversalTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_arm64_only_allowlist_permits_kosmickrisp_and_rejects_shared_libs(self):
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Frameworks/libvulkan.1.dylib")))
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Frameworks/libvulkan_kosmickrisp.dylib")))
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Frameworks/libpyrowave-shared.dylib")))
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Resources/vulkan/icd.d/kosmickrisp_icd.json")))
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Resources/Licenses/Mesa/MIT")))
        self.assertTrue(pkg_univ.is_arm64_only_allowed(Path("Contents/Resources/Licenses/PyroWave-SDK-MIT")))
        self.assertFalse(pkg_univ.is_arm64_only_allowed(Path("Contents/Frameworks/libSDL3.0.dylib")))
        self.assertFalse(pkg_univ.is_arm64_only_allowed(Path("Contents/MacOS/nightjar")))
        self.assertFalse(pkg_univ.is_arm64_only_allowed(Path("Contents/Resources/unexpected.txt")))

    def test_merge_bundles_combines_shared_macho_and_preserves_arm64_kosmickrisp(self):
        arm = _make_bundle(self.root, "arm64", min_os="13.0", with_kosmickrisp=True)
        intel = _make_bundle(self.root, "x86_64", min_os="13.2", with_kosmickrisp=False)
        networks = ("librltsnet.dylib", "libzt.dylib")
        for app, arch in ((arm, "arm64"), (intel, "x86_64")):
            for name in networks:
                (app / "Contents/Frameworks" / name).write_bytes(MACHO_64_LE + arch.encode())
                notice = app / "Contents/Resources/Licenses" / f"{name}.notices.txt"
                notice.write_text(f"{arch} inventory", encoding="utf-8")
        out_app = self.root / "out" / "Nightjar.app"
        commands: list[list[str]] = []

        def fake_output(cmd: list[str]) -> str:
            if cmd[:2] == ["lipo", "-archs"]:
                target = Path(cmd[2])
                if "Nightjar-x86_64.app" in target.parts:
                    return "x86_64"
                return "arm64"
            raise AssertionError(f"unexpected cmd_output: {cmd}")

        def fake_run(cmd: list[str]) -> None:
            commands.append(cmd)
            if cmd[:2] == ["lipo", "-create"]:
                out_idx = cmd.index("-output") + 1
                Path(cmd[out_idx]).write_bytes(MACHO_64_LE + b"universal")

        summary = pkg_univ.merge_bundles(
            arm,
            intel,
            out_app,
            sign_identity="-",
            run_cmd=fake_run,
            cmd_output=fake_output,
        )

        self.assertEqual(summary["version"], "7.4.0")
        self.assertEqual(
            sorted(summary["universal_macho"]),
            ["Contents/Frameworks/libSDL3.0.dylib", "Contents/Frameworks/librltsnet.dylib",
             "Contents/Frameworks/libzt.dylib", "Contents/MacOS/nightjar", "Contents/MacOS/nightjar-usb-helper"],
        )
        self.assertEqual(
            sorted(summary["arm64_only_macho"]),
            [
                "Contents/Frameworks/libpyrowave-shared.dylib",
                "Contents/Frameworks/libvulkan.1.dylib",
                "Contents/Frameworks/libvulkan_kosmickrisp.dylib",
            ],
        )
        self.assertFalse((out_app / "Contents/_CodeSignature").exists())
        self.assertTrue((out_app / "Contents/Resources/vulkan/icd.d/kosmickrisp_icd.json").is_file())
        merged_info = plistlib.loads((out_app / "Contents/Info.plist").read_bytes())
        self.assertEqual(merged_info["LSMinimumSystemVersion"], "13.2")

        # Verify nested dylibs are signed before the bundle and strict verification runs last.
        sign_cmds = [c for c in commands if c[0] == "codesign" and "--force" in c]
        refresh = next(i for i, cmd in enumerate(commands) if cmd[-2:] == ["universal", "--refresh"])
        self.assertLess(refresh, commands.index(sign_cmds[-1]))
        for name in networks:
            signed = next(c for c in sign_cmds if c[-1].endswith(name))
            self.assertLess(commands.index(signed), refresh)
            notice = out_app / "Contents/Resources/Licenses" / f"{name}.notices.txt"
            for arch in ("arm64", "x86_64"):
                self.assertIn(f"{arch} inventory", notice.read_text(encoding="utf-8"))
        self.assertTrue(any(c[-1].endswith("libSDL3.0.dylib") for c in sign_cmds))
        self.assertTrue(any(c[-1].endswith("libvulkan_kosmickrisp.dylib") for c in sign_cmds))
        # The USB helper is signed under its own name, the last thing before the bundle.
        self.assertEqual(Path(sign_cmds[-2][-1]).parts[-3:], ("Contents", "MacOS", "nightjar-usb-helper"))
        self.assertEqual(sign_cmds[-2][-3:-1], ["--identifier", "io.github.ramazankara.nightjar.usb-helper"])
        self.assertEqual(sign_cmds[-1][-3:-1], ["--identifier", "io.github.ramazankara.nightjar.macos"])
        self.assertTrue(sign_cmds[-1][-1].endswith("Nightjar.app"))
        self.assertEqual(commands[-1][:4], ["codesign", "--verify", "--deep", "--strict"])

    def test_merge_bundles_rejects_unexpected_arm64_or_intel_only_files_and_plist_mismatch(self):
        arm = _make_bundle(self.root / "case1", "arm64")
        intel = _make_bundle(self.root / "case1", "x86_64")
        (arm / "Contents/Resources/stray.bin").write_bytes(b"oops")
        with self.assertRaisesRegex(ValueError, "Unexpected arm64-only"):
            pkg_univ.merge_bundles(arm, intel, self.root / "case1/Universal.app")

        arm2 = _make_bundle(self.root / "case2", "arm64")
        intel2 = _make_bundle(self.root / "case2", "x86_64")
        (intel2 / "Contents/Resources/intel-only.txt").write_text("x", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Unexpected x86_64-only"):
            pkg_univ.merge_bundles(arm2, intel2, self.root / "case2/Universal.app")

        arm3 = _make_bundle(self.root / "case3", "arm64", version="7.4.0")
        intel3 = _make_bundle(self.root / "case3", "x86_64", version="7.3.0")
        with self.assertRaisesRegex(ValueError, "mismatched Info.plist keys"):
            pkg_univ.merge_bundles(
                arm3,
                intel3,
                self.root / "case3/Universal.app",
                run_cmd=lambda cmd: (
                    Path(cmd[cmd.index("-output") + 1]).write_bytes(MACHO_64_LE)
                    if cmd[:2] == ["lipo", "-create"]
                    else None
                ),
                cmd_output=lambda cmd: "x86_64" if "x86_64" in cmd[2] else "arm64",
            )

    def test_create_dmg_stages_app_applications_symlink_and_runs_hdiutil(self):
        app = _make_bundle(self.root, "arm64")
        renamed = self.root / "Nightjar.app"
        app.rename(renamed)
        dmg_out = self.root / "dist" / "Nightjar-7.4.0-macos-universal.dmg"
        recorded: list[list[str]] = []
        staged_snapshot: dict[str, object] = {}

        symlinks: list[tuple[str, Path]] = []

        def fake_symlink(target: str, link_path: Path) -> None:
            symlinks.append((target, link_path))

        def fake_run(cmd: list[str]) -> None:
            recorded.append(cmd)
            if cmd[0] == "ditto":
                shutil.copytree(cmd[1], cmd[2])
            elif cmd[:2] == ["hdiutil", "create"]:
                src_dir = Path(cmd[cmd.index("-srcfolder") + 1])
                staged_snapshot["has_app"] = (src_dir / "Nightjar.app").is_dir()
                staged_snapshot["has_apps_symlink"] = any(
                    target == "/Applications" and link == src_dir / "Applications"
                    for target, link in symlinks
                )
                staged_snapshot["has_volicon"] = (src_dir / ".VolumeIcon.icns").is_file()
                Path(cmd[-1]).write_bytes(b"fake-udzo-dmg")

        result = pkg_univ.create_dmg(
            renamed,
            dmg_out,
            run_cmd=fake_run,
            symlink_fn=fake_symlink,
            setfile_bin=None,
        )
        self.assertEqual(result, dmg_out)
        self.assertTrue(dmg_out.is_file())
        self.assertEqual(staged_snapshot, {"has_app": True, "has_apps_symlink": True, "has_volicon": True})
        self.assertEqual(recorded[0][0], "ditto")
        self.assertEqual(recorded[1][:2], ["hdiutil", "create"])
        self.assertIn("UDZO", recorded[1])
        self.assertEqual(recorded[2][:2], ["hdiutil", "verify"])

    def test_a_busy_disk_image_is_tried_again_and_a_broken_one_ends_the_run(self):
        app = _make_bundle(self.root, "arm64")
        renamed = self.root / "Nightjar.app"
        app.rename(renamed)
        for busy, ends in ((2, False), (99, True)):
            with self.subTest(busy=busy):
                tries: list[int] = []
                pauses: list[float] = []

                def fake_run(cmd: list[str]) -> None:
                    if cmd[0] == "ditto":
                        shutil.copytree(cmd[1], cmd[2])
                    elif cmd[:2] == ["hdiutil", "create"]:
                        tries.append(1)
                        if len(tries) <= busy:
                            raise subprocess.CalledProcessError(1, cmd)
                        Path(cmd[-1]).write_bytes(b"fake-udzo-dmg")

                out = self.root / f"dist-{busy}" / "Nightjar.dmg"
                make = lambda: pkg_univ.create_dmg(
                    renamed, out, run_cmd=fake_run, symlink_fn=lambda *_: None, setfile_bin=None, sleep=pauses.append
                )
                if ends:
                    with self.assertRaises(subprocess.CalledProcessError):
                        make()
                    self.assertFalse(out.exists())
                    self.assertEqual((len(tries), len(pauses)), (5, 4))
                else:
                    self.assertEqual(make(), out)
                    self.assertEqual((len(tries), len(pauses)), (3, 2))

    def test_verify_bundle_expected_slices_for_universal_and_single_arch(self):
        self.assertEqual(
            verify_mod.expected_slices("nightjar", "universal", executable=True),
            {"arm64", "x86_64"},
        )
        self.assertEqual(
            verify_mod.expected_slices("libSDL3.0.dylib", "universal", executable=False),
            {"arm64", "x86_64"},
        )
        self.assertEqual(
            verify_mod.expected_slices("libvulkan_kosmickrisp.dylib", "universal", executable=False),
            {"arm64"},
        )
        self.assertEqual(
            verify_mod.expected_slices("libvulkan.1.dylib", "universal", executable=False),
            {"arm64"},
        )
        self.assertEqual(
            verify_mod.expected_slices("libpyrowave-shared.dylib", "universal", executable=False),
            {"arm64"},
        )
        self.assertEqual(
            verify_mod.expected_slices("libSDL3.0.dylib", "x86_64", executable=False),
            {"x86_64"},
        )

    def test_macos_info_plist_disables_game_mode_and_passes_bundle_validation(self):
        info = pkg_macos.build_info_plist("8.0.1", (13, 0, 0))
        self.assertEqual(info["LSApplicationCategoryType"], "public.app-category.utilities")
        self.assertIs(info["LSSupportsGameMode"], False)
        self.assertIs(info["GCSupportsGameMode"], False)
        verify_mod.validate_info_plist(info)

        bad_category = dict(info, LSApplicationCategoryType="public.app-category.games")
        with self.assertRaisesRegex(ValueError, "games LSApplicationCategoryType"):
            verify_mod.validate_info_plist(bad_category)

        missing_ls_flag = dict(info)
        missing_ls_flag.pop("LSSupportsGameMode")
        with self.assertRaisesRegex(ValueError, "LSSupportsGameMode=False"):
            verify_mod.validate_info_plist(missing_ls_flag)

        enabled_gc_flag = dict(info, GCSupportsGameMode=True)
        with self.assertRaisesRegex(ValueError, "GCSupportsGameMode=False"):
            verify_mod.validate_info_plist(enabled_gc_flag)

        # Pre-release versions still keep a strictly numeric CFBundleVersion.
        rc_info = pkg_macos.build_info_plist("8.1.0-rc.2", (13, 0, 0))
        self.assertEqual(rc_info["CFBundleVersion"], "8.1.0")
        verify_mod.validate_info_plist(rc_info)

    def test_validate_info_plist_enforces_bundle_identity_permissions_and_metadata(self):
        info = pkg_macos.build_info_plist("8.1.0", (13, 0, 0))
        verify_mod.validate_info_plist(info)

        with self.assertRaisesRegex(ValueError, "CFBundleIdentifier"):
            verify_mod.validate_info_plist(dict(info, CFBundleIdentifier="com.example.other"))

        with self.assertRaisesRegex(ValueError, "CFBundleExecutable"):
            verify_mod.validate_info_plist(dict(info, CFBundleExecutable="other"))

        with self.assertRaisesRegex(ValueError, "CFBundleVersion"):
            verify_mod.validate_info_plist(dict(info, CFBundleVersion="8.1.0-rc.1"))

        with self.assertRaisesRegex(ValueError, "LSMinimumSystemVersion"):
            verify_mod.validate_info_plist(dict(info, LSMinimumSystemVersion="12.0"))

        with self.assertRaisesRegex(ValueError, "NSHighResolutionCapable"):
            verify_mod.validate_info_plist(dict(info, NSHighResolutionCapable=False))

        with self.assertRaisesRegex(ValueError, "NSCameraUsageDescription"):
            verify_mod.validate_info_plist(dict(info, NSCameraUsageDescription="Unused"))

        with self.assertRaisesRegex(ValueError, "NSBonjourServices"):
            verify_mod.validate_info_plist(dict(info, NSBonjourServices=[]))

        with self.assertRaisesRegex(ValueError, "CFBundleURLTypes"):
            verify_mod.validate_info_plist(dict(info, CFBundleURLTypes=[]))

        for tcc_key in sorted(verify_mod.TCC_USAGE_KEYS):
            missing = dict(info)
            missing.pop(tcc_key)
            with self.assertRaisesRegex(ValueError, tcc_key):
                verify_mod.validate_info_plist(missing)

    def test_merge_info_plist_rejects_non_canonical_bundle_identifier(self):
        bad = plistlib.dumps(
            {
                "CFBundleExecutable": "nightjar",
                "CFBundleIdentifier": "io.github.ramazankara.nightjar.wrong",
                "CFBundleShortVersionString": "8.1.0",
                "LSMinimumSystemVersion": "13.0",
            }
        )
        with self.assertRaisesRegex(ValueError, "unexpected CFBundleIdentifier"):
            pkg_univ.merge_info_plist(bad, bad)

    def test_codesign_command_and_entitlements_support_adhoc_and_notarization_ready_developer_id(self):
        entitlements_path = DESKTOP_DIR / "packaging" / "macos" / "entitlements.plist"
        entitlements = plistlib.loads(entitlements_path.read_bytes())
        self.assertEqual(
            entitlements,
            {
                "com.apple.security.device.audio-input": True,
                "com.apple.security.device.bluetooth": True,
            },
        )

        app = Path("/tmp/Nightjar.app")
        dev_id = "Developer ID Application: Example (TEAM123456)"
        for module in (pkg_macos, pkg_univ):
            adhoc = module.codesign_command("-", app, identifier=module.BUNDLE_ID, entitlements=entitlements_path)
            self.assertEqual(
                adhoc,
                ["codesign", "--force", "--sign", "-", "--identifier", module.BUNDLE_ID, str(app)],
            )
            self.assertNotIn("--options", adhoc)
            self.assertNotIn("--timestamp", adhoc)
            self.assertNotIn("--entitlements", adhoc)

            signed = module.codesign_command(dev_id, app, identifier=module.BUNDLE_ID, entitlements=entitlements_path)
            self.assertIn("--options", signed)
            self.assertEqual(signed[signed.index("--options") + 1], "runtime")
            self.assertIn("--timestamp", signed)
            self.assertEqual(signed[signed.index("--entitlements") + 1], str(entitlements_path))
            self.assertEqual(signed[signed.index("--identifier") + 1], module.BUNDLE_ID)

        # Universal merge with a Developer ID applies Hardened Runtime, timestamp, and entitlements.
        arm = _make_bundle(self.root / "devid", "arm64")
        intel = _make_bundle(self.root / "devid", "x86_64")
        commands: list[list[str]] = []

        def fake_run(cmd: list[str]) -> None:
            commands.append(cmd)
            if cmd[:2] == ["lipo", "-create"]:
                Path(cmd[cmd.index("-output") + 1]).write_bytes(MACHO_64_LE + b"universal")

        pkg_univ.merge_bundles(
            arm,
            intel,
            self.root / "devid" / "Universal.app",
            sign_identity=dev_id,
            run_cmd=fake_run,
            cmd_output=lambda cmd: "x86_64" if "x86_64" in cmd[2] else "arm64",
        )
        sign_cmds = [c for c in commands if c[0] == "codesign" and "--force" in c]
        self.assertTrue(all("--options" in c and "runtime" in c and "--timestamp" in c for c in sign_cmds))
        self.assertIn("--entitlements", sign_cmds[-1])
        self.assertNotIn("--entitlements", sign_cmds[-2])

    def test_check_codesign_identity_verifies_identifier_and_notarization_flags(self):
        adhoc_out = (
            "Executable=/tmp/Nightjar.app/Contents/MacOS/nightjar\n"
            "Identifier=io.github.ramazankara.nightjar.macos\n"
            "Format=app bundle with Mach-O universal (x86_64 arm64)\n"
            "CodeDirectory v=20400 size=512 flags=0x2(adhoc) hashes=9+7 location=embedded\n"
            "Signature=adhoc\n"
        )
        details = verify_mod.check_codesign_identity(
            Path("Nightjar.app"),
            verify_mod.BUNDLE_ID,
            run_codesign=lambda _: adhoc_out,
        )
        self.assertEqual(details["identifier"], verify_mod.BUNDLE_ID)

        with self.assertRaisesRegex(ValueError, "codesign Identifier"):
            verify_mod.check_codesign_identity(
                Path("Nightjar.app"),
                "io.github.ramazankara.nightjar.other",
                run_codesign=lambda _: adhoc_out,
            )

        with self.assertRaisesRegex(ValueError, "ad-hoc signature cannot be notarized"):
            verify_mod.check_codesign_identity(
                Path("Nightjar.app"),
                verify_mod.BUNDLE_ID,
                require_notarization_ready=True,
                run_codesign=lambda _: adhoc_out,
            )

        dev_out = (
            "Executable=/tmp/Nightjar.app/Contents/MacOS/nightjar\n"
            "Identifier=io.github.ramazankara.nightjar.macos\n"
            "CodeDirectory v=20500 size=512 flags=0x10000(runtime) hashes=9+7 location=embedded\n"
            "Authority=Developer ID Application: Example (TEAM123456)\n"
            "Authority=Developer ID Certification Authority\n"
            "Authority=Apple Root CA\n"
            "Timestamp=2026-12-29 04:00:00 +0000\n"
        )
        dev_details = verify_mod.check_codesign_identity(
            Path("Nightjar.app"),
            verify_mod.BUNDLE_ID,
            require_notarization_ready=True,
            run_codesign=lambda _: dev_out,
        )
        self.assertIn("runtime", dev_details["flags"])
        self.assertTrue(dev_details["timestamp"])

        no_runtime = dev_out.replace("flags=0x10000(runtime)", "flags=0x0(none)")
        with self.assertRaisesRegex(ValueError, "Hardened Runtime"):
            verify_mod.check_codesign_identity(
                Path("Nightjar.app"),
                verify_mod.BUNDLE_ID,
                require_notarization_ready=True,
                run_codesign=lambda _: no_runtime,
            )

        no_timestamp = "\n".join(line for line in dev_out.splitlines() if not line.startswith("Timestamp="))
        with self.assertRaisesRegex(ValueError, "secure timestamp"):
            verify_mod.check_codesign_identity(
                Path("Nightjar.app"),
                verify_mod.BUNDLE_ID,
                require_notarization_ready=True,
                run_codesign=lambda _: no_timestamp,
            )

    def test_bundle_and_helper_identifiers_stay_consistent_across_macos_upgrade_paths(self):
        client_root = DESKTOP_DIR.parent.parent
        self.assertEqual(pkg_macos.BUNDLE_ID, verify_mod.BUNDLE_ID)
        self.assertEqual(pkg_univ.BUNDLE_ID, verify_mod.BUNDLE_ID)
        self.assertEqual(pkg_macos.USB_HELPER_ID, verify_mod.USB_HELPER_ID)
        self.assertEqual(pkg_univ.USB_HELPER_ID, verify_mod.USB_HELPER_ID)
        for rel_path in (
            DESKTOP_DIR / "src" / "self_update" / "mac_app.rs",
            DESKTOP_DIR / "src" / "autostart.rs",
            client_root / "packaging" / "homebrew" / "Casks" / "nightjar.rb.in",
        ):
            self.assertIn(verify_mod.BUNDLE_ID, rel_path.read_text(encoding="utf-8"), str(rel_path))
        self.assertIn(
            verify_mod.USB_HELPER_ID,
            (client_root / "packaging" / "homebrew" / "Casks" / "nightjar.rb.in").read_text(encoding="utf-8"),
        )

    def test_only_distributed_bundles_remap_cargo_paths(self):
        target = Path("target")
        with mock.patch.object(pkg_macos, "output", return_value="sysroot") as output:
            with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": ""}):
                debug = pkg_macos.macos_cargo_command(debug=True, triple=None, target_root=target)
            output.assert_not_called()
            self.assertNotIn("--config", debug)
            self.assertNotIn("--target", debug)
            self.assertNotIn("--release", debug)
            with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}):
                ci_debug = pkg_macos.macos_cargo_command(debug=True, triple=None, target_root=target)
                ci_release = pkg_macos.macos_cargo_command(debug=False, triple=None, target_root=target)
            fast_ui = ["--config", "profile.dev.package.nightjar-desktop-ui.opt-level=0"]
            self.assertEqual(ci_debug, debug + fast_ui)
            self.assertNotIn(fast_ui[1], ci_release)
            triple = "x86_64-apple-darwin"
            release = pkg_macos.macos_cargo_command(debug=False, triple=triple, target_root=target)
            self.assertEqual(release[release.index("--target") + 1], triple)
            self.assertIn("--release", release)
            self.assertIn("--remap-path-prefix=sysroot=/rust", release[release.index("--config") + 1])


if __name__ == "__main__":
    unittest.main()
