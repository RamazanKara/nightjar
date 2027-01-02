"""Cross-platform unit tests for iOS packaging metadata, storyboard XML, icons, and verifier checks."""
import contextlib
import fnmatch
import importlib.util
import io
import json
from pathlib import Path
import plistlib
import re
import shutil
import struct
import sys
import tempfile
import unittest
import warnings
from unittest import mock
import xml.etree.ElementTree as ET

DESKTOP = Path(__file__).resolve().parent.parent


def _load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


package_ios = _load_module("package_ios", DESKTOP / "package-ios.py")
verify_ios_bundle = _load_module("verify_ios_bundle", DESKTOP / "tests/verify_ios_bundle.py")
# The strings of an Apple TV app that can switch to 120 Hz.
WITH_TV_MODES = b"x" + b"\0".join(name.encode() for name in verify_ios_bundle.UNDOCUMENTED) + b"\0"


def apple_tv_info(simulator=False):
    info = package_ios.build_info_plist("8.1.6", "17.0", simulator=simulator, platform="tvos")
    sdk = "appletvsimulator" if simulator else "appletvos"
    info.update(DTPlatformName=sdk, DTPlatformVersion="27.0", DTSDKName=f"{sdk}27.0", DTSDKBuild="test-build",
                TVTopShelfImage={"TVTopShelfPrimaryImage": "Top Shelf Image",
                                 "TVTopShelfPrimaryImageWide": "Top Shelf Image Wide"})
    return info


def build_mocked_top_shelf(app, info, sdk="appletvos", arch="arm64"):
    """Runs the packager's extension build without the Apple tools and returns the mocks."""
    with mock.patch.object(package_ios.subprocess, "run") as run, \
            mock.patch.object(package_ios, "output", return_value="/SDK"), \
            mock.patch.object(package_ios, "check_binary") as check, \
            mock.patch.object(package_ios, "check_extension_entry") as entry, \
            mock.patch.object(package_ios, "check_principal_class") as principal:
        package_ios.build_top_shelf(app, info, sdk, arch, app / "group")
    entry.assert_called_once_with(app / "PlugIns/NightjarTopShelf.appex/NightjarTopShelf")
    return run, check, principal


class TopShelfTests(unittest.TestCase):
    APPEX = "PlugIns/NightjarTopShelf.appex"

    @classmethod
    def setUpClass(cls):
        cls.work = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.work.cleanup)
        cls.info = apple_tv_info()
        cls.app = Path(cls.work.name) / "Nightjar.app"
        cls.app.mkdir()
        (cls.app / "Assets.car").write_bytes(b"car")
        cls.calls = build_mocked_top_shelf(cls.app, cls.info)

    def verify(self, mutate=None, *, top_shelf=True, images=("Top Shelf Image", "Top Shelf Image Wide")):
        """The verifier's extension checks on a copy of the built bundle, after `mutate(app, appex)`."""
        with tempfile.TemporaryDirectory() as work:
            app = Path(work) / "Nightjar.app"
            shutil.copytree(self.app, app)
            if mutate:
                mutate(app, app / self.APPEX)
            compiled = json.dumps([{"Name": name} for name in images])
            with mock.patch.object(verify_ios_bundle, "check_binary"), \
                    mock.patch.object(verify_ios_bundle, "check_top_shelf_links"), \
                    mock.patch.object(verify_ios_bundle, "check_extension_entry") as entry, \
                    mock.patch.object(verify_ios_bundle, "check_principal_class"), \
                    mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=compiled):
                info = plistlib.loads(plistlib.dumps(self.info))
                extension = verify_ios_bundle.check_tvos_extensions(
                    app, info, top_shelf=top_shelf, platform="tvos", arch="arm64", max_minos="17.0")
                self.assertEqual(extension, app / self.APPEX if top_shelf else None)
                self.assertEqual(entry.call_count, int(top_shelf))

    def test_extension_build_metadata_art_strings_and_signing(self):
        bundle = self.app / self.APPEX
        run, check, principal = self.calls
        command, sign = [call.args[0] for call in run.call_args_list]
        self.assertIn("arm64-apple-tvos17.0", command)
        self.assertIn("-application-extension", command)
        self.assertEqual(command[command.index("-e") - 1:command.index("-e") + 3],
                         ["-Xlinker", "-e", "-Xlinker", "_NSExtensionMain"])
        self.assertEqual(sign, ["codesign", "--force", "--sign", "-", "--entitlements", str(self.app / "group"), str(bundle)])
        check.assert_called_once_with(bundle / "NightjarTopShelf", "arm64", "tvos", False, "17.0")
        principal.assert_called_once_with(bundle / "NightjarTopShelf", "NightjarTopShelfProvider")
        metadata = plistlib.loads((bundle / "Info.plist").read_bytes())
        self.assertEqual(metadata["CFBundleIdentifier"], "io.github.ramazankara.nightjar.tvos.topshelf")
        self.assertEqual(metadata["CFBundlePackageType"], "XPC!")
        source = (DESKTOP / "packaging/tvos/NightjarTopShelf.swift").read_text(encoding="utf-8")
        self.assertIn(f"@objc({metadata['NSExtension']['NSExtensionPrincipalClass']})", source)
        self.assertEqual(len({(bundle / f"{card}-2x.png").read_bytes()
                              for card in ("continue", "games", "pcs")}), 3)
        self.assertEqual(plistlib.loads((bundle / "de.lproj/Localizable.strings").read_bytes()),
                         {"Continue": "Weiter", "Games": "Spiele", "PCs": "PCs",
                          "Recently played": "Zuletzt gespielt"})
        self.verify()

    def test_extension_targets_for_both_simulators(self):
        for arch in ("arm64", "x86_64"):
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as work, \
                    mock.patch.object(package_ios, "top_shelf_png"):
                run = build_mocked_top_shelf(Path(work), apple_tv_info(True), "appletvsimulator", arch)[0]
                self.assertIn(f"{arch}-apple-tvos17.0-simulator", run.call_args_list[0].args[0])

    def test_verifier_rejects_wrong_identity_point_class_and_metadata(self):
        metadata = plistlib.loads((self.app / self.APPEX / "Info.plist").read_bytes())
        point = metadata["NSExtension"]
        wrong = {
            "NSExtension": {**point, "NSExtensionPointIdentifier": "com.apple.widgetkit-extension"},
            "CFBundleIdentifier": self.info["CFBundleIdentifier"] + ".widget",
            "CFBundleExecutable": "Other", "CFBundlePackageType": "APPL", "CFBundleVersion": "1",
            "CFBundleShortVersionString": "1", "MinimumOSVersion": "16.0", "UIDeviceFamily": [1],
            "CFBundleSupportedPlatforms": ["iPhoneOS"], "DTPlatformName": "iphoneos",
            "DTPlatformVersion": "1", "DTSDKName": "iphoneos1", "DTSDKBuild": "other",
        }
        cases = list(wrong.items()) + [("NSExtension", {**point, "NSExtensionPrincipalClass": "Other"})]
        for key, value in cases:
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                verify_ios_bundle.check_top_shelf_info(self.info, {**metadata, key: value})

    def test_verifier_requires_exactly_the_expected_plugins(self):
        remove = lambda app, appex: shutil.rmtree(appex)
        self.verify(remove, top_shelf=False)
        with self.assertRaises(ValueError):
            self.verify(remove, top_shelf=False, images=())
        with self.assertRaises(ValueError):
            self.verify(remove)
        with self.assertRaises(ValueError):
            self.verify(top_shelf=False)
        for stray in ("PlugIns/stray.txt", "PlugIns/Other.appex/x", "Extensions/Other.appex/x"):
            def add(app, appex):
                (app / stray).parent.mkdir(parents=True, exist_ok=True)
                (app / stray).write_bytes(b"x")
            with self.subTest(stray=stray), self.assertRaises(ValueError):
                self.verify(add)

    def test_verifier_requires_art_strings_and_the_static_fallback(self):
        for name in ("continue-1x.png", "games-2x.png", "pcs-1x.png",
                     "en.lproj/Localizable.strings", "zh-Hant.lproj/Localizable.strings"):
            with self.subTest(missing=name), self.assertRaises(ValueError):
                self.verify(lambda app, appex: (appex / name).unlink())
        with self.assertRaises(ValueError):
            self.verify(lambda app, appex: (app / "Assets.car").unlink())
        with self.assertRaises(ValueError):
            self.verify(images=("Top Shelf Image",))
        info = dict(self.info)
        del info["TVTopShelfImage"]
        with self.assertRaises(ValueError):
            verify_ios_bundle.check_static_top_shelf(self.app, info)

    def test_principal_class_comes_from_the_class_list(self):
        listing = ("Contents of (__DATA_CONST,__objc_classlist) section\n"
                   "0000000100008040 0x10000c148\n"
                   "        name           0x100004f80 NightjarTopShelfProvider\n"
                   "            name    0x72e8 (0x10000c0b0)\n"
                   "            name    0x100004f81 SomeMethod\n"
                   "Contents of (__DATA_CONST,__objc_protolist) section\n"
                   "        name           0x100004f90 SomeProtocol\n")
        self.assertEqual(package_ios.objc_class_names(listing), {"NightjarTopShelfProvider"})
        with mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=listing):
            verify_ios_bundle.check_principal_class(Path("x"), "NightjarTopShelfProvider")
            for name in ("Nightjar", "SomeMethod", "SomeProtocol", "Other"):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    verify_ios_bundle.check_principal_class(Path("x"), name)
        with mock.patch.object(package_ios, "output", return_value=listing), self.assertRaises(RuntimeError):
            package_ios.check_principal_class(Path("x"), "Other")

    def test_tvos_provisioning_matches_signed_identifier_and_team(self):
        from datetime import datetime

        signed = {"application-identifier": "PREFIX.tv.app.topshelf",
                  "com.apple.developer.team-identifier": "TEAM"}
        profile = {"Platform": ["tvOS"], "TeamIdentifier": ["TEAM"],
                   "ExpirationDate": datetime(2099, 1, 1), "ApplicationIdentifierPrefix": ["PREFIX"],
                   "Entitlements": {"application-identifier": "PREFIX.tv.app.*"}}
        def check(profile, signed, identifier):
            return verify_ios_bundle.check_profile(profile, signed, identifier, platform="tvOS")

        self.assertEqual(check(profile, signed, "tv.app.topshelf"), "TEAM")
        for change in ({"Platform": ["iOS"]}, {"TeamIdentifier": ["OTHER"]},
                       {"Entitlements": {**signed, "com.apple.developer.team-identifier": "OTHER"}},
                       {"ExpirationDate": datetime(2000, 1, 1)},
                       {"Entitlements": {"application-identifier": "PREFIX.tv.app"}}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check({**profile, **change}, signed, "tv.app.topshelf")
        with self.assertRaises(ValueError):
            check(profile, signed, "tv.app")

    def test_app_groups_are_rejected(self):
        with mock.patch.object(verify_ios_bundle, "signed_entitlements",
                               return_value={verify_ios_bundle.APP_GROUPS: ["group.x"]}), \
                mock.patch.object(verify_ios_bundle.subprocess, "run"), \
                contextlib.redirect_stdout(io.StringIO()), self.assertRaises(ValueError):
            verify_ios_bundle.report_provisioning(self.app, platform="tvOS", resigned=False)

    def test_recent_games_and_three_offline_shortcuts(self):
        source = (DESKTOP / "packaging/tvos/NightjarTopShelf.swift").read_text(encoding="utf-8")
        self.assertEqual(re.findall(r"[a-z]+://[^\"\s]*", source),
                         [f"rubylight://nightjar/{card}" for card in ("continue", "games", "pcs")])
        self.assertIn("displayAction", source)
        self.assertIn("item.playAction = TVTopShelfAction(url: game.link)", source)
        self.assertIn("completionHandler(games() ?? shortcuts())", source)
        shortcuts = source.split("private func shortcuts()", 1)[1]
        self.assertIsNone(re.search(r"\bplayAction\b", shortcuts))
        for banned in ("URLSession", "import Network", "import Security", "SecItem",
                       "CFNetwork", "UserDefaults", "FileHandle", "NSHomeDirectory",
                       "NSSearchPath", "Keychain"):
            self.assertNotIn(banned, source)

    def test_top_shelf_link_verifier_rejects_security_and_network_frameworks(self):
        clean = (
            "NightjarTopShelf:\n"
            "\t/System/Library/Frameworks/Foundation.framework/Foundation (compatibility version 1.0.0)\n"
            "\t/System/Library/Frameworks/TVServices.framework/TVServices (compatibility version 1.0.0)\n"
        )
        with mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=clean):
            verify_ios_bundle.check_top_shelf_links(Path("NightjarTopShelf"))
        for fw in ("Security", "Network", "CFNetwork"):
            linked = clean + f"\t/System/Library/Frameworks/{fw}.framework/{fw} (compatibility version 1.0.0)\n"
            with self.subTest(framework=fw), \
                    mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=linked), \
                    self.assertRaises(ValueError):
                verify_ios_bundle.check_top_shelf_links(Path("NightjarTopShelf"))

    def test_only_the_top_shelf_build_matches_the_release_glob(self):
        target = Path("target")
        app, ipa = package_ios.output_paths(target, "8.1.7", "tvos", "arm64", True)
        self.assertEqual((app, ipa), (target / "Nightjar.app", target / "Nightjar-8.1.7-tvos-arm64.ipa"))
        single, static = package_ios.output_paths(target, "8.1.7", "tvos", "arm64", False)
        self.assertNotEqual(single, app)
        self.assertEqual(static.name, "Nightjar-8.1.7-tvos-static-arm64.ipa")
        self.assertTrue(fnmatch.fnmatchcase(ipa.name, "Nightjar-*-tvos-arm64.ipa"))
        self.assertFalse(fnmatch.fnmatchcase(static.name, "Nightjar-*-tvos-arm64.ipa"))

    def test_tv_verifier_requires_the_extension_by_default(self):
        for flag, required in (([], True), (["--top-shelf"], True), (["--no-top-shelf"], False)):
            argv = ["verify", "Nightjar.ipa", "--platform", "tvos", *flag]
            with mock.patch.object(sys, "argv", argv), mock.patch.object(verify_ios_bundle, "verify_ipa") as check:
                verify_ios_bundle.main()
                self.assertEqual(check.call_args.kwargs["top_shelf"], required)
                self.assertEqual(check.call_args.kwargs["max_minos"], (17, 0, 0))

    def test_resigned_phone_supports_a_new_bundle_identifier(self):
        argv = ["verify", "Nightjar.ipa", "--platform", "device", "--resigned", "--bundle-id", "org.test.phone"]
        with mock.patch.object(sys, "argv", argv), mock.patch.object(verify_ios_bundle, "verify_ipa") as check:
            verify_ios_bundle.main()
            self.assertTrue(check.call_args.kwargs["resigned"])
            self.assertEqual(check.call_args.kwargs["bundle_id"], "org.test.phone")

    def test_a_build_for_the_app_store_has_no_undocumented_interface(self):
        with_it, without = WITH_TV_MODES, b"x\0CADisplayLink\0displays\0nj_tv_display\0"
        verify_ios_bundle.check_undocumented(with_it, app_store=False)
        verify_ios_bundle.check_undocumented(without, app_store=True)
        leaks = [name.encode() + b"\0" for name in verify_ios_bundle.UNDOCUMENTED + verify_ios_bundle.UNDOCUMENTED_SYMBOLS]
        source = (DESKTOP.parent / "desktop-media/src/ios_bridge/tv_mode.m").read_text(encoding="utf-8")
        for name in verify_ios_bundle.UNDOCUMENTED + verify_ios_bundle.UNDOCUMENTED_SYMBOLS:
            self.assertRegex(source, rf'[" ]{re.escape(name)}["(]')
        for data, app_store in ((with_it, True), *((leak, True) for leak in leaks), (without, False)):
            with self.subTest(data=data), self.assertRaises(ValueError):
                verify_ios_bundle.check_undocumented(data, app_store=app_store)
        for flag, app_store in (([], False), (["--app-store"], True)):
            argv = ["verify", "Nightjar.ipa", "--platform", "tvos", *flag]
            with mock.patch.object(sys, "argv", argv), mock.patch.object(verify_ios_bundle, "verify_ipa") as check:
                verify_ios_bundle.main()
                self.assertEqual(check.call_args.kwargs["app_store"], app_store)

    def test_an_iphone_build_for_the_app_store_has_no_way_to_the_home_screen(self):
        check = verify_ios_bundle.check_home_screen
        without = b"quick_suspend\0Home Screen\0"
        with_it = without + b"suspend\0"
        check(with_it, app_store=False)
        check(without, app_store=True)
        leaks = (with_it, without + b"_nj_ios_go_home\0")
        for data, app_store in (*((leak, True) for leak in leaks), (without, False)):
            with self.subTest(data=data), self.assertRaises(ValueError):
                check(data, app_store=app_store)
        # An unstripped program's link table has "suspend" from Nightjar's own functions: no call, either way.
        header = b"\xcf\xfa\xed\xfe" + bytes(12) + struct.pack("<I", 2) + bytes(12)
        text = struct.pack("<II16s", 0x19, 24, b"__TEXT")
        end = len(header) + len(text) + 48
        table = struct.pack("<II16s3Q", 0x19, 48, b"__LINKEDIT", 0, 0, end + len(with_it))
        program = header + text + table
        self.assertEqual(len(program), end)
        check(program + with_it + b"\x03suspend\0", app_store=False)
        check(program + without.ljust(len(with_it), b"\0") + b"\x03suspend\0", app_store=True)
        for data, app_store in ((with_it, True), (without.ljust(len(with_it), b"\0") + b"\x03suspend\0", False)):
            with self.subTest(data=data), self.assertRaises(ValueError):
                check(program + data, app_store=app_store)
        with self.assertRaises(ValueError):
            check(program + without.ljust(len(with_it), b"\0") + b"_nj_ios_go_home\0", app_store=True)
        media = DESKTOP.parent / "desktop-media"
        self.assertIn('@"suspend"', (media / "src/ios_bridge/home_screen.m").read_text(encoding="utf-8"))
        self.assertNotIn('@"suspend"', (media / "src/ios_bridge.m").read_text(encoding="utf-8"))

    def test_top_shelf_flags_need_apple_tv(self):
        for module, argv in ((package_ios, ["package-ios.py", "--top-shelf"]),
                             (verify_ios_bundle, ["verify", "Nightjar.app", "--top-shelf"])):
            errors = io.StringIO()
            with self.subTest(argv=argv), mock.patch.object(sys, "argv", argv), \
                    contextlib.redirect_stderr(errors), self.assertRaises(SystemExit):
                module.main()
            self.assertIn("--top-shelf", errors.getvalue())

    @unittest.skipUnless(importlib.util.find_spec("fcntl"), "the packager locks its target with fcntl")
    @mock.patch.object(sys, "platform", "darwin")
    def test_packager_adds_the_extension_unless_opted_out(self):
        # The last is a build for the App Store that has the undocumented interface all the same.
        for top_shelf, leaks in ((False, False), (True, False), (False, True)):
            with self.subTest(top_shelf=top_shelf, leaks=leaks), tempfile.TemporaryDirectory() as work:
                root = Path(work)
                target = root / "aarch64-apple-tvos/release"
                target.mkdir(parents=True)
                (target / "nightjar").write_bytes(WITH_TV_MODES if top_shelf or leaks else b"binary")

                def run(command, **kwargs):
                    if command[0] == "cargo":
                        app_store.append(kwargs["env"].get("NIGHTJAR_APP_STORE"))
                    if command[0] == "bash":
                        kwargs["stdout"].write(f"{package_ios.IOS_PREFIX_TAG}{root}\n")
                    if command[0] == "ditto" and command[1] == "-c":
                        Path(command[-1]).write_bytes(b"ipa")
                    message = {"reason": "build-script-executed", "env": [["NIGHTJAR_VERSION", "8.1.6"]]}
                    return mock.Mock(returncode=0, stdout=json.dumps(message))

                app_store = []
                argv = ["package-ios.py", "--tvos", "--ipa"] + ([] if top_shelf else ["--no-top-shelf", "--app-store"])
                metadata = json.dumps({"target_directory": str(root)})
                sdk = mock.Mock()
                with mock.patch.object(sys, "argv", argv), \
                        mock.patch.dict(package_ios.os.environ, {"RUBYLIGHT_NETWORK_SDKS": "1" if top_shelf else "0", "NIGHTJAR_APP_STORE": "1"}), \
                        mock.patch.dict(sys.modules, {"apple_networks": sdk}), \
                        mock.patch.object(package_ios.subprocess, "run", side_effect=run), \
                        mock.patch.object(package_ios, "output", return_value=metadata), \
                        mock.patch.object(package_ios, "check_binary"), \
                        mock.patch.object(package_ios, "compile_tv_brand_assets", return_value=({}, True)), \
                        mock.patch.object(package_ios, "copy_licenses"), \
                        mock.patch.object(package_ios, "sdk_build_keys", return_value={}), \
                        mock.patch.object(package_ios, "build_top_shelf") as build, \
                        contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
                    # The packager holds its lock file until the process ends.
                    warnings.simplefilter("ignore", ResourceWarning)
                    if leaks:
                        with self.assertRaisesRegex(ValueError, "CADisplay"):
                            package_ios.main()
                        self.assertEqual(list(target.glob("*.ipa")), [])
                        continue
                    package_ios.main()
                self.assertEqual(build.call_count, int(top_shelf))
                self.assertEqual(app_store, [None if top_shelf else "1"])
                self.assertEqual(sdk.stage.call_count, int(top_shelf))
                if top_shelf:
                    sdk.Target.assert_called_once_with("appletvos", "arm64", "17.0")
                    self.assertFalse(sdk.stage.call_args.kwargs["smoke_test"])
                app, ipa = package_ios.output_paths(target, "8.1.6", "tvos", "arm64", top_shelf)
                self.assertTrue(app.is_dir() and ipa.is_file())
                self.assertFalse((app / "PlugIns").exists())
                self.assertEqual(sorted(path.name for path in target.glob("*.ipa")), [ipa.name])


class ProvisioningTests(unittest.TestCase):
    def verify(self, platform, *, resigned=True, top_shelf=True, app_team="TEAM", child_team="TEAM",
               app_signer="TEAM", child_signer="TEAM", grant_group=True):
        from datetime import datetime

        with tempfile.TemporaryDirectory() as work:
            app = Path(work) / "Nightjar.app"
            tv = platform == "tvos"
            child = app / "PlugIns" / ("NightjarTopShelf.appex" if tv else "NightjarWidget.appex")
            if tv and not top_shelf:
                child = None
            signed, signers = {}, {}
            for bundle, team, signer in ((app, app_team, app_signer), (child, child_team, child_signer)):
                if bundle is None:
                    continue
                bundle.mkdir(parents=True)
                identifier = "test." + bundle.stem
                (bundle / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": identifier}))
                signers[bundle] = signer
                signed[bundle] = {verify_ios_bundle.APP_GROUPS: ["group.test.Nightjar"]} if tv and child else {}
                if team:
                    signed[bundle] = {**signed[bundle], "application-identifier": f"PREFIX.{identifier}",
                                      "com.apple.developer.team-identifier": team}
                    profile = {"Platform": ["tvOS" if tv else "iOS"], "TeamIdentifier": [team],
                               "ExpirationDate": datetime(2099, 1, 1), "ApplicationIdentifierPrefix": ["PREFIX"],
                               "Entitlements": signed[bundle]}
                    if not grant_group and bundle == child:
                        profile["Entitlements"] = dict(signed[bundle])
                        profile["Entitlements"].pop(verify_ios_bundle.APP_GROUPS, None)
                    (bundle / "embedded.mobileprovision").write_bytes(plistlib.dumps(profile))

            def codesign(command, **kwargs):
                signer = signers[Path(command[-1])]
                return mock.Mock(stderr=f"TeamIdentifier={signer}\n" if signer else "Signature=adhoc\n")

            with mock.patch.object(verify_ios_bundle, "signed_entitlements", side_effect=signed.__getitem__), \
                    mock.patch.object(verify_ios_bundle.subprocess, "run", side_effect=codesign), \
                    mock.patch.object(verify_ios_bundle.subprocess, "check_output",
                                      side_effect=lambda command: Path(command[-1]).read_bytes()), \
                    contextlib.redirect_stdout(io.StringIO()):
                verify_ios_bundle.check_provisioning(app, child, platform=platform, resigned=resigned)

    def test_resigned_app_and_extension_require_profiles_and_matching_signatures(self):
        for platform in ("device", "tvos"):
            self.verify(platform)
            for change, error in (
                ({"app_team": None, "child_team": None}, "Nightjar.app lacks"),
                ({"child_team": None}, "appex lacks"),
                ({"app_signer": "OTHER"}, "Nightjar.app signing team"),
                ({"child_signer": "OTHER"}, "appex signing team"),
                ({"child_signer": None}, "appex signing team"),
                ({"child_signer": "OTHER", "child_team": "OTHER"}, "same team"),
            ):
                with self.subTest(platform=platform, change=change), self.assertRaisesRegex(ValueError, error):
                    self.verify(platform, **change)

    def test_extension_profile_must_grant_the_signed_group(self):
        with self.assertRaisesRegex(ValueError, "appex profile does not grant"):
            self.verify("tvos", grant_group=False)

    def test_resigned_device_verifier_requires_the_app_profile(self):
        with tempfile.TemporaryDirectory() as work:
            app = Path(work) / "Nightjar.app"
            widget = app / "PlugIns/NightjarWidget.appex"
            widget.mkdir(parents=True)
            (app / "Launch.storyboardc").mkdir()
            info = {"CFBundleExecutable": "nightjar", "MinimumOSVersion": "17.0",
                    "UILaunchStoryboardName": "Launch"}
            for bundle in (app, widget):
                (bundle / "Info.plist").write_bytes(plistlib.dumps(info))
            (app / "nightjar").write_bytes(WITH_TV_MODES + b"suspend\0")
            with (mock.patch.dict(sys.modules, {"apple_networks": mock.Mock()}),
                  mock.patch.object(verify_ios_bundle, "check_info_plist"),
                  mock.patch.object(verify_ios_bundle, "check_widget_info"),
                  mock.patch.object(verify_ios_bundle, "check_binary"),
                  mock.patch.object(verify_ios_bundle, "check_weak_link"),
                  mock.patch.object(verify_ios_bundle, "check_extension_entry") as entry,
                  mock.patch.object(verify_ios_bundle, "check_widget_main") as widget_main,
                  mock.patch.object(verify_ios_bundle, "check_widget_intents") as widget_intents,
                  mock.patch.object(verify_ios_bundle, "check_tvos_extensions", return_value=None),
                  mock.patch.object(verify_ios_bundle, "signed_entitlements", return_value={}),
                  mock.patch.object(verify_ios_bundle.subprocess, "run", return_value=mock.Mock(stderr="")),
                  contextlib.redirect_stdout(io.StringIO())):
                for platform in ("device", "tvos"):
                    with self.subTest(platform=platform), self.assertRaisesRegex(ValueError, "Nightjar.app lacks"):
                        verify_ios_bundle.verify_app(app, platform=platform, arch="arm64", resigned=True)
                entry.assert_called_once_with(widget / "nightjar")
                widget_main.assert_called_once_with(widget / "nightjar")
                widget_intents.assert_called_once_with(widget)

    def test_static_tv_still_requires_resigned_app_profile(self):
        self.verify("tvos", top_shelf=False)
        with self.assertRaisesRegex(ValueError, "Nightjar.app lacks"):
            self.verify("tvos", top_shelf=False, app_team=None)

    def test_ad_hoc_and_simulator_bundles_need_no_profiles(self):
        for platform in ("device", "tvos", "simulator"):
            self.verify(platform, resigned=False, app_team=None, child_team=None, app_signer=None, child_signer=None)


class IosPackagingTests(unittest.TestCase):
    def test_static_decoder_notices_ship_with_the_bundle(self):
        with tempfile.TemporaryDirectory() as work:
            prefix = Path(work) / "prefix"
            notices = Path(work) / "Nightjar.app/Licenses"
            codec = prefix / "licenses/libde265/COPYING"
            codec.parent.mkdir(parents=True)
            codec.write_bytes(b"libde265 license")
            package_ios.copy_licenses(notices, prefix)
            self.assertEqual((notices / "libde265/COPYING").read_bytes(), codec.read_bytes())
            text = (notices / "NOTICE-DECODERS.txt").read_text(encoding="utf-8")
            self.assertEqual(text, (DESKTOP / "assets/NOTICE-DECODERS.txt").read_text(encoding="utf-8"))
            for author in ("The ChromiumOS Authors", "Internet Security Research Group", "Cisco Systems", "Ralf Biedert"):
                self.assertIn(author, text)
            self.assertTrue((notices / "EguiFonts-LICENSES.txt").is_file())
            sounds = (notices / "NOTICE-SOUNDS.txt").read_text(encoding="utf-8")
            self.assertIn("Material Design product sounds by Google, CC BY 4.0", sounds)

    def test_the_licences_of_eguis_fonts_are_those_of_the_locked_version(self):
        """A new version can bring other fonts: compare its fonts/ folder with the text, then name it there."""
        text = (DESKTOP / "assets/EguiFonts-LICENSES.txt").read_text(encoding="utf-8")
        lock = (DESKTOP.parent / "Cargo.lock").read_text(encoding="utf-8")
        version = lock.split('name = "epaint_default_fonts"\nversion = "', 1)[1].split('"', 1)[0]
        self.assertIn(f"epaint_default_fonts {version}\n", text)
        for font in ("Hack-Regular.ttf", "NotoEmoji-Regular.ttf", "Ubuntu-Light.ttf", "egui-icons.ttf"):
            self.assertIn(font, text)

    def test_apple_tv_device_metadata_and_signer_platform(self):
        spec = package_ios.PLATFORMS["tvos"]
        self.assertEqual(spec["default_deploy"], "17.0")
        self.assertEqual(spec["cargo_args"], ["-Zbuild-std=std,panic_abort"])
        self.assertEqual(package_ios.PLATFORMS["ios"]["cargo_args"], [])
        sdk = spec["sdks"][0]
        triple = package_ios.RUST_TARGETS[sdk, "arm64"]
        self.assertEqual(triple, "aarch64-apple-tvos")
        env = package_ios.ios_build_env({}, triple, "17.0", spec["deploy_env"])
        self.assertEqual(env, {"TVOS_DEPLOYMENT_TARGET": "17.0"})
        info = package_ios.build_info_plist("7.9.4", "17.0", simulator=False, platform="tvos")
        with mock.patch.object(package_ios, "output", side_effect=["27.0", "test-build"]):
            info.update(package_ios.sdk_build_keys(sdk))
        verify_ios_bundle.check_info_plist(info, platform="tvos")
        self.assertNotIn("NSSupportsLiveActivities", info)
        self.assertNotIn("NSMicrophoneUsageDescription", info)
        self.assertNotIn("NSCameraUsageDescription", info)
        for key, wrong in (("DTPlatformName", "iphoneos"), ("UIDeviceFamily", [1, 2]),
                           ("CFBundleSupportedPlatforms", ["iPhoneOS"]), ("GCSupportedGameControllers", []),
                           ("GCSupportsControllerUserInteraction", False),
                           ("GCSupportsMultipleMicroGamepads", False),
                           ("NSMicrophoneUsageDescription", "mic"),
                           ("NSCameraUsageDescription", "cam"),
                           ("NSPhotoLibraryAddUsageDescription", "photos")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify_ios_bundle.check_info_plist({**info, key: wrong}, platform="tvos")

    def test_apple_tv_bundle_rejects_an_ios_binary_or_newer_minimum(self):
        for platform, minimum in (("TVOS", "17.0"), ("IOS", "17.0"), ("TVOS", "18.0")):
            build = f"platform {platform}\nminos {minimum}\n"
            with mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=build):
                if platform == "TVOS" and minimum == "17.0":
                    verify_ios_bundle.check_vtool(Path("nightjar"), platform="tvos", max_minos="17.0")
                else:
                    with self.assertRaises(ValueError):
                        verify_ios_bundle.check_vtool(Path("nightjar"), platform="tvos", max_minos="17.0")

    def test_only_intel_simulator_needs_portable_openh264(self):
        base = {"PATH": "/usr/bin"}
        intel = package_ios.ios_build_env(base, "x86_64-apple-ios", "16.0")
        self.assertEqual(intel["OPENH264_NO_ASM"], "1")
        self.assertEqual(intel["IPHONEOS_DEPLOYMENT_TARGET"], "16.0")
        self.assertEqual(intel["PATH"], base["PATH"])
        self.assertNotIn("OPENH264_NO_ASM", base)
        for triple in ("aarch64-apple-ios", "aarch64-apple-ios-sim"):
            self.assertNotIn("OPENH264_NO_ASM", package_ios.ios_build_env(base, triple, "16.0"))

    def test_launch_screen_storyboard_is_valid_xml_with_obsidian_ruby_background(self):
        root = ET.fromstring(package_ios.LAUNCH_SCREEN_STORYBOARD)
        self.assertEqual(root.tag, "document")
        self.assertEqual(root.attrib.get("launchScreen"), "YES")
        colors = list(root.iter("color"))
        self.assertTrue(colors, "storyboard must declare a background color")

    def test_device_and_simulator_info_plists_pass_verifier(self):
        dev = package_ios.build_info_plist("7.5.1", "16.0", simulator=False)
        verify_ios_bundle.check_info_plist(dev, platform="device")
        self.assertEqual(dev["CFBundleSupportedPlatforms"], ["iPhoneOS"])
        self.assertEqual(dev["UIDeviceFamily"], [1, 2])
        # iOS ends an app without this text when Save Video is chosen in its share sheet.
        self.assertTrue(dev["NSPhotoLibraryAddUsageDescription"])

        sim = package_ios.build_info_plist("7.5.1-rc.1", "16.0", simulator=True)
        verify_ios_bundle.check_info_plist(sim, platform="simulator")
        self.assertEqual(sim["CFBundleSupportedPlatforms"], ["iPhoneSimulator"])
        self.assertEqual(sim["CFBundleVersion"], "7.5.1")

    def test_info_plist_verifier_rejects_mismatched_platform_or_missing_keys(self):
        dev = package_ios.build_info_plist("7.5.1", "16.0", simulator=False)
        with self.assertRaises(ValueError):
            verify_ios_bundle.check_info_plist(dev, platform="simulator")
        broken = dict(dev)
        del broken["CADisableMinimumFrameDurationOnPhone"]
        with self.assertRaises(ValueError):
            verify_ios_bundle.check_info_plist(broken, platform="device")

    def test_widget_and_top_shelf_offer_the_same_local_pages(self):
        for path in ("ios/NightjarWidget.swift", "tvos/NightjarTopShelf.swift"):
            source = (DESKTOP / "packaging" / path).read_text(encoding="utf-8")
            self.assertCountEqual(re.findall(r'[a-z]+://[^"\s]*', source),
                                  [f"rubylight://nightjar/{page}" for page in ("continue", "games", "pcs")])

    def test_widget_build_and_localization_for_device_and_simulators(self):
        for sdk, arch in (("iphoneos", "arm64"), ("iphonesimulator", "arm64"), ("iphonesimulator", "x86_64")):
            with self.subTest(sdk=sdk, arch=arch), tempfile.TemporaryDirectory() as work:
                sim = sdk == "iphonesimulator"
                info = package_ios.build_info_plist("8.1.6", "16.0", simulator=sim)
                self.assertTrue(info["NSSupportsLiveActivities"])
                info["DTPlatformName"] = sdk
                app = Path(work)
                with mock.patch.object(package_ios.subprocess, "run") as run, \
                        mock.patch.object(package_ios, "output", return_value="/Xcode/usr/bin/swiftc"), \
                        mock.patch.object(package_ios, "check_extension_entry") as entry, \
                        mock.patch.object(package_ios, "check_binary") as check:
                    package_ios.build_widget(app, info, sdk, arch)
                bundle = app / "PlugIns/NightjarWidget.appex"
                widget = plistlib.loads((bundle / "Info.plist").read_bytes())
                verify_ios_bundle.check_widget_info(info, widget)
                command, const_vals, metadata_cmd, sign = [call.args[0] for call in run.call_args_list]
                self.assertIn(f"{arch}-apple-ios16.0" + ("-simulator" if sim else ""), command)
                self.assertIn("-application-extension", command)
                self.assertIn("NIGHTJAR_WIDGET", command)
                for fw in ("ActivityKit", "AppIntents", "_AppIntents_SwiftUI"):
                    self.assertIn(fw, command)
                self.assertEqual(command[command.index("-e") - 1:command.index("-e") + 3],
                                 ["-Xlinker", "-e", "-Xlinker", "_NSExtensionMain"])
                self.assertIn("-emit-const-values-path", const_vals)
                self.assertEqual(metadata_cmd[:2], ["xcrun", "appintentsmetadataprocessor"])
                self.assertEqual(metadata_cmd[metadata_cmd.index("--output") + 1], str(bundle))
                entry.assert_called_once_with(bundle / "NightjarWidget")
                self.assertTrue(all(Path(item).is_file() for item in command if item.endswith(".swift")))
                check.assert_called_once_with(bundle / "NightjarWidget", arch, "ios", sim, "16.0")
                self.assertEqual(sign, ["codesign", "--force", "--sign", "-", str(bundle)])
                locales = {path.stem for path in bundle.glob("*.lproj")}
                self.assertEqual(locales, {"en", "de", "es", "fr", "it", "ja", "ko", "pl", "pt-BR",
                                           "ru", "tr", "uk", "vi", "zh-Hans", "zh-Hant"})
                for locale in locales:
                    strings = plistlib.loads((bundle / f"{locale}.lproj/Localizable.strings").read_bytes())
                    for key in ("Continue", "Games", "PCs", "Recently played", "Streaming",
                                "Open", "Reconnecting…", "Return to stream", "Leave"):
                        self.assertTrue(strings[key])

    def test_rejects_mismatched_widget_identity_or_platform(self):
        info = package_ios.build_info_plist("8.1.6", "16.0", simulator=False)
        info["DTPlatformName"] = "iphoneos"
        widget = package_ios.widget_info_plist(info)
        for key in ("CFBundleIdentifier", "CFBundleVersion", "NSExtension", "DTPlatformName",
                    "UIDeviceFamily", "CFBundleSupportedPlatforms", "MinimumOSVersion"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify_ios_bundle.check_widget_info(info, {**widget, key: None})
        with self.assertRaises(ValueError):
            verify_ios_bundle.check_info_plist({**info, "NSSupportsLiveActivities": False}, platform="device")

    def test_top_shelf_build_for_device_and_simulator(self):
        for sdk in ("appletvos", "appletvsimulator"):
            with self.subTest(sdk=sdk), tempfile.TemporaryDirectory() as work:
                sim = sdk == "appletvsimulator"
                info = apple_tv_info(sim)
                app = Path(work)
                group = package_ios.write_app_group(app / "group", info)
                self.assertEqual(plistlib.loads(group.read_bytes()), {
                    "com.apple.security.application-groups": ["group.io.github.ramazankara.nightjar.tvos"]})
                with mock.patch.object(package_ios.subprocess, "run") as run, \
                        mock.patch.object(package_ios, "output", return_value="/SDK"), \
                        mock.patch.object(package_ios, "check_binary") as check:
                    with mock.patch.object(package_ios, "check_extension_entry"), \
                            mock.patch.object(package_ios, "check_principal_class"):
                        package_ios.build_top_shelf(app, info, sdk, "arm64", group)
                bundle = app / "PlugIns/NightjarTopShelf.appex"
                top_shelf = plistlib.loads((bundle / "Info.plist").read_bytes())
                verify_ios_bundle.check_top_shelf_info(info, top_shelf)
                with self.assertRaises(ValueError):
                    verify_ios_bundle.check_top_shelf_info(info, {**top_shelf, "NSExtension": None})
                command, sign = [call.args[0] for call in run.call_args_list]
                self.assertIn("arm64-apple-tvos17.0" + ("-simulator" if sim else ""), command)
                self.assertIn("_NSExtensionMain", command)
                self.assertEqual("__entitlements" in command, sim)
                source = next(Path(item) for item in command if item.endswith(".swift"))
                name = top_shelf["NSExtension"]["NSExtensionPrincipalClass"]
                self.assertIn(f"@objc({name})", source.read_text(encoding="utf-8"))
                check.assert_called_once_with(bundle / "NightjarTopShelf", "arm64", "tvos", sim, "17.0")
                self.assertEqual(sign, ["codesign", "--force", "--sign", "-",
                                        "--entitlements", str(group), str(bundle)])

    def test_a_bundle_without_the_app_group_is_rejected(self):
        info = {"CFBundleIdentifier": "io.github.ramazankara.nightjar.tvos"}
        key = "com.apple.security.application-groups"
        for groups, good in ((["group.io.github.ramazankara.nightjar.tvos"], True), (["group.other"], False), (None, False)):
            signed = {} if groups is None else {key: groups}
            with mock.patch.object(verify_ios_bundle, "signed_entitlements", return_value=signed):
                if good:
                    verify_ios_bundle.check_app_group(Path("Nightjar.app"), info)
                else:
                    with self.assertRaises(ValueError):
                        verify_ios_bundle.check_app_group(Path("Nightjar.app"), info)

    def test_siri_phrases_are_translated_and_match_the_swift_source(self):
        source = (package_ios.DESKTOP_MEDIA / "src/ios_bridge/Shortcuts.swift").read_text(encoding="utf-8")
        phrases = [phrase.replace("{}", "${applicationName}") for phrase in package_ios.SHORTCUT_PHRASES]
        self.assertCountEqual(
            [p.replace(r"\(.applicationName)", "${applicationName}")
             for p in re.findall(r'phrases: \["([^"]*)"\]', source)], phrases)
        shown = re.findall(r'(?:title: LocalizedStringResource =|shortTitle:) "([^"]*)"', source)
        self.assertEqual(len(shown), 6)
        with tempfile.TemporaryDirectory() as folder:
            app, work = Path(folder) / "Nightjar.app", Path(folder) / "work"
            app.mkdir()
            work.mkdir()
            info = package_ios.build_info_plist("8.1.6", "16.0", simulator=False)
            with mock.patch.object(package_ios.subprocess, "run"), \
                    mock.patch.object(package_ios, "output", return_value="/Xcode/usr/bin/swiftc"):
                package_ios.build_shortcuts(app, info, "iphoneos", "arm64", work)
            locales = list(app.glob("*.lproj"))
            self.assertEqual(len(locales), 15)
            for locale in locales:
                spoken = plistlib.loads((locale / "AppShortcuts.strings").read_bytes())
                self.assertCountEqual(spoken, phrases)
                # Siri drops a phrase without the app's name.
                self.assertTrue(all(text.count("${applicationName}") == 1 for text in spoken.values()))
                strings = plistlib.loads((locale / "Localizable.strings").read_bytes())
                self.assertTrue(all(strings[key] for key in (*shown, "Leave")))

    def test_a_bundle_without_its_siri_actions_is_rejected(self):
        leave = {
            "isDiscoverable": False,
            "openAppWhenRun": False,
            "parameters": [{"name": "token"}],
        }
        with tempfile.TemporaryDirectory() as folder:
            app = Path(folder)
            with self.assertRaisesRegex(ValueError, "metadata is missing"):
                verify_ios_bundle.check_shortcuts(app)
            path = app / "Metadata.appintents/extract.actionsdata"
            path.parent.mkdir()
            (app / "en.lproj/nlu.appintents").mkdir(parents=True)
            names = ["ContinueLastGame", "ShowGames", "ShowPCs"]
            for offered in (names, names[:2]):
                actions = {**dict.fromkeys(names, {}), "LeaveStreamIntent": dict(leave)}
                path.write_text(json.dumps({"actions": actions,
                                            "autoShortcuts": [{"actionIdentifier": n} for n in offered]}))
                if offered == names:
                    verify_ios_bundle.check_shortcuts(app)
                else:
                    with self.assertRaisesRegex(ValueError, "Unexpected"):
                        verify_ios_bundle.check_shortcuts(app)

            # Missing LeaveStreamIntent is rejected.
            path.write_text(json.dumps({"actions": dict.fromkeys(names, {}),
                                        "autoShortcuts": [{"actionIdentifier": n} for n in names]}))
            with self.assertRaisesRegex(ValueError, "Unexpected"):
                verify_ios_bundle.check_shortcuts(app)

            # Discoverable or openAppWhenRun or wrong-parameter LeaveStreamIntent is rejected.
            for bad_leave in (
                {**leave, "isDiscoverable": True},
                {**leave, "openAppWhenRun": True},
                {**leave, "parameters": [{"name": "game"}]},
                {**leave, "parameters": []},
            ):
                actions = {**dict.fromkeys(names, {}), "LeaveStreamIntent": bad_leave}
                path.write_text(json.dumps({"actions": actions,
                                            "autoShortcuts": [{"actionIdentifier": n} for n in names]}))
                with self.assertRaises(ValueError):
                    verify_ios_bundle.check_shortcuts(app)

            metadata = {"actions": {**{n: {} for n in names}, "LeaveStreamIntent": dict(leave)},
                        "autoShortcuts": [{"actionIdentifier": n} for n in names]}
            metadata["actions"]["ContinueLastGame"]["parameters"] = [{"name": "game"}]
            path.write_text(json.dumps(metadata))
            with self.assertRaisesRegex(ValueError, "no parameters"):
                verify_ios_bundle.check_shortcuts(app)
            metadata["actions"]["Other"] = {}
            path.write_text(json.dumps(metadata))
            with self.assertRaisesRegex(ValueError, "Unexpected"):
                verify_ios_bundle.check_shortcuts(app)

        with tempfile.TemporaryDirectory() as folder:
            widget = Path(folder)
            with self.assertRaisesRegex(ValueError, "metadata is missing"):
                verify_ios_bundle.check_widget_intents(widget)
            wpath = widget / "Metadata.appintents/extract.actionsdata"
            wpath.parent.mkdir()
            wpath.write_text(json.dumps({"actions": {"LeaveStreamIntent": dict(leave)}, "autoShortcuts": []}))
            verify_ios_bundle.check_widget_intents(widget)
            wpath.write_text(json.dumps({"actions": {"LeaveStreamIntent": {**leave, "openAppWhenRun": True}},
                                         "autoShortcuts": []}))
            with self.assertRaises(ValueError):
                verify_ios_bundle.check_widget_intents(widget)
            wpath.write_text(json.dumps({"actions": {"LeaveStreamIntent": dict(leave), "Other": {}},
                                         "autoShortcuts": []}))
            with self.assertRaisesRegex(ValueError, "Unexpected"):
                verify_ios_bundle.check_widget_intents(widget)

    def test_extensions_have_to_start_at_the_systems_entry_point(self):
        commands = ("Load command 1\n      cmd LC_SEGMENT_64\n  cmdsize 1032\n  segname __TEXT\n"
                    "   vmaddr 0x0000000100000000\n   vmsize 0x0000000000018000\n"
                    "Load command 11\n       cmd LC_MAIN\n   cmdsize 24\n  entryoff {}\n stacksize 0\n")
        imports = ("Indirect symbols for (__TEXT,__stubs) 2 entries\naddress            index name\n"
                   "0x000000010000c9f0  1053 _NSLog\n0x000000010000c9fc  1054 _NSExtensionMain\n"
                   "Indirect symbols for (__DATA_CONST,__got) 1 entries\naddress            index name\n"
                   "0x0000000100018620  1054 _NSExtensionMain\n")
        for start, listing, starts in ((0xc9fc, imports, True), (0x8c30, imports, False), (0xc9f0, imports, False),
                                       (0xc9fc, "", False)):
            def otool(command, start=start, listing=listing, **_):
                return commands.format(start) if command[1] == "-l" else listing
            with self.subTest(start=hex(start), starts=starts), \
                    mock.patch("subprocess.check_output", side_effect=otool):
                for module in (package_ios, verify_ios_bundle):
                    with contextlib.nullcontext() if starts else self.assertRaisesRegex(ValueError, "_NSExtensionMain"):
                        module.check_extension_entry(Path("NightjarWidget"))
        with mock.patch("subprocess.check_output", return_value=""), self.assertRaisesRegex(ValueError, "where"):
            verify_ios_bundle.check_extension_entry(Path("NightjarWidget"))

    def test_the_widget_needs_its_own_main(self):
        for listing, found in (("0000000100008c30 T _main\n", True), ("0000000100008c30 T _domain_main\n", False)):
            with self.subTest(found=found), mock.patch("subprocess.check_output", return_value=listing), \
                    contextlib.nullcontext() if found else self.assertRaisesRegex(ValueError, "@main"):
                verify_ios_bundle.check_widget_main(Path("NightjarWidget"))

    def test_activitykit_is_optional_on_ios_16_0(self):
        for command in ("LC_LOAD_WEAK_DYLIB", "LC_LOAD_DYLIB", None):
            link = "" if command is None else (
                f"Load command 16\n  cmd {command}\n"
                "  name /System/Library/Frameworks/ActivityKit.framework/ActivityKit (offset 24)\n"
            )
            with mock.patch.object(verify_ios_bundle.subprocess, "check_output", return_value=link):
                if command == "LC_LOAD_WEAK_DYLIB":
                    verify_ios_bundle.check_weak_link(Path("nightjar"), "ActivityKit")
                else:
                    with self.assertRaises(ValueError):
                        verify_ios_bundle.check_weak_link(Path("nightjar"), "ActivityKit")

    def test_committed_ios_icons_exist_and_have_no_alpha_channel(self):
        icons_dir = DESKTOP / "packaging/icons/ios"
        for size in (120, 152, 167, 180, 1024):
            path = icons_dir / f"{size}.png"
            self.assertTrue(path.is_file(), f"missing iOS icon {path}")
            data = path.read_bytes()
            self.assertTrue(data.startswith(b"\x89PNG\r\n\x1a\n"))
            # PNG IHDR: bytes 16..20 width, 20..24 height, byte 25 color type (2 = RGB, no alpha).
            width = int.from_bytes(data[16:20], "big")
            height = int.from_bytes(data[20:24], "big")
            color_type = data[25]
            self.assertEqual((width, height), (size, size))
            self.assertEqual(color_type, 2, f"{path.name} must be opaque RGB (color_type=2), got {color_type}")

    def test_version_tuple_normalization_across_packager_and_verifier(self):
        cases = [
            ("16", (16, 0, 0)),
            ("16.0", (16, 0, 0)),
            ("16.4.1", (16, 4, 1)),
            ("17.2.0", (17, 2, 0)),
        ]
        for raw, expected in cases:
            self.assertEqual(package_ios.parse_version_tuple(raw), expected)
            self.assertEqual(verify_ios_bundle.parse_version_tuple(raw), expected)
        self.assertEqual(verify_ios_bundle.parse_version_tuple((16, 0)), (16, 0, 0))
        self.assertLessEqual(
            package_ios.parse_version_tuple("16.0"),
            package_ios.parse_version_tuple("16.0.0"),
        )
        self.assertLess(
            package_ios.parse_version_tuple("16.0.0"),
            package_ios.parse_version_tuple("16.4.1"),
        )
        for bad in ("", "16.0.0.1", "ios16", "16.-1"):
            with self.assertRaises(ValueError):
                package_ios.parse_version_tuple(bad)
            with self.assertRaises(ValueError):
                verify_ios_bundle.parse_version_tuple(bad)

    def test_info_plist_omits_icon_name_in_fallback_mode_without_asset_catalog(self):
        with_car = package_ios.build_info_plist(
            "7.5.1", "16.0", simulator=False, has_asset_catalog=True
        )
        self.assertEqual(with_car.get("CFBundleIconName"), "AppIcon")

        fallback_icons = {
            "CFBundleIcons": {
                "CFBundlePrimaryIcon": {
                    "CFBundleIconFiles": ["AppIcon-120", "AppIcon-180", "AppIcon-1024"],
                }
            },
            "CFBundleIcons~ipad": {
                "CFBundlePrimaryIcon": {
                    "CFBundleIconFiles": ["AppIcon-152", "AppIcon-167", "AppIcon-1024"],
                }
            },
        }
        without_car = package_ios.build_info_plist(
            "7.5.1",
            "16.0",
            simulator=False,
            extra_icon_plist=fallback_icons,
            has_asset_catalog=False,
        )
        self.assertNotIn("CFBundleIconName", without_car)
        self.assertIn("CFBundleIcons", without_car)
        self.assertIn("CFBundleIcons~ipad", without_car)
        verify_ios_bundle.check_info_plist(without_car, platform="device")

    def test_parse_ios_prefix_uses_tagged_line_ignoring_trailing_noise(self):
        log = "\n".join(
            [
                "ios-deps: SDL patch applied: metal-command-queue.patch",
                "NIGHTJAR_IOS_PREFIX=/tmp/nightjar/ios-native/iphoneos-arm64-16.0-abc123/prefix",
                "warning: some trailing stderr message",
            ]
        )
        self.assertEqual(
            package_ios.parse_ios_prefix(log),
            Path("/tmp/nightjar/ios-native/iphoneos-arm64-16.0-abc123/prefix"),
        )
        with self.assertRaises(RuntimeError):
            package_ios.parse_ios_prefix("no prefix tag here\n/tmp/just-a-line\n")


if __name__ == "__main__":
    unittest.main()
