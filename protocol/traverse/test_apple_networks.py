"""Check the mobile SDK build contract without Xcode."""

from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

import apple_networks as apple


class AppleNetworksTest(unittest.TestCase):
    def test_mobile_targets(self):
        for sdk, triple in (
            ("iphoneos", "arm64-apple-ios16.0"),
            ("iphonesimulator", "arm64-apple-ios16.0-simulator"),
            ("appletvos", "arm64-apple-tvos16.0"),
            ("appletvsimulator", "arm64-apple-tvos16.0-simulator"),
        ):
            self.assertEqual(apple.Target(sdk, "arm64", "16.0").triple, triple)
            intel = apple.Target(sdk, "x86_64", "16.0")
            if sdk.endswith("simulator"):
                self.assertEqual(intel.triple, triple.replace("arm64", "x86_64"))
            else:
                with self.assertRaises(ValueError):
                    _ = intel.triple

    def test_all_rust_imports_are_exercised(self):
        overlay = apple.ROOT / "src/overlay"
        ts = (overlay / "tailscale.rs").read_text(encoding="utf-8")
        zt = (overlay / "zerotier.rs").read_text(encoding="utf-8")
        symbols = {
            "rltsnet": re.findall(r'lib\.get\(b"(\w+)"\)', ts),
            "zt": re.findall(r'(?m)^    (\w+)\(', zt.split("api! {")[1].split("}")[0]),
        }
        for name, imports in symbols.items():
            self.assertCountEqual(apple.EXPORTS[name], imports)
            source = apple.smoke_source([name])
            self.assertIn(f"Frameworks/{name}.framework/{name}", source)
            for symbol in imports:
                self.assertIn(f'"{symbol}"', source)

    def test_macho_metadata_and_exports(self):
        target = apple.Target("appletvsimulator", "arm64", "17.0")
        expected = ["arm64", "    platform TVOSSIMULATOR\n    minos 17.0.0",
                    "zt:\n  @rpath/zt.framework/zt (compatibility version 0.0.0)\n  /usr/lib/libc++.1.dylib",
                    "\n".join("_" + symbol for symbol in apple.EXPORTS["zt"])]
        with patch.object(apple, "output", side_effect=expected):
            apple.check_binary(Path("zt"), target)
        for index, value in (
            (0, "x86_64"), (1, "platform TVOS\nminos 17.0"), (1, "platform TVOSSIMULATOR\nminos 17.1"),
            (2, "zt:\n  /tmp/libzt.dylib"), (2, expected[2] + "\n  /tmp/libfoo.dylib"),
            (3, expected[3].replace("_rubylight_zt_idle", "")),
        ):
            invalid = expected.copy()
            invalid[index] = value
            with patch.object(apple, "output", side_effect=invalid), self.assertRaises(ValueError):
                apple.check_binary(Path("zt"), target)

    def test_cgo_uses_tv_sdk_for_compile_and_link(self):
        target = apple.Target("appletvsimulator", "x86_64", "17.0")
        flags = ["-target", target.triple, "-isysroot", "/Xcode/AppleTVSimulator.sdk"]
        with patch.object(apple, "prepare_go"), patch.object(apple.subprocess, "run") as run:
            _, env = apple.build_tsnet(Path("."), target, flags)
        self.assertEqual((env["GOOS"], env["GOARCH"]), ("ios", "amd64"))
        for key in ("CGO_CFLAGS", "CGO_LDFLAGS"):
            self.assertEqual(env[key], " ".join(flags))
        self.assertIn("-buildmode=c-archive", run.call_args.args[0])

    def test_independent_simulator_proof(self):
        target = apple.Target("iphonesimulator", "arm64", "16.0")
        with tempfile.TemporaryDirectory() as temp, patch.object(apple, "output", return_value="sdk"), \
                patch.object(apple, "framework") as framework, patch.object(apple.subprocess, "run") as run, \
                patch.object(apple, "sign"), patch.object(apple, "check_binary"):
            apple.stage(Path(temp), target, "zerotier")
            self.assertEqual([call.args[-1] for call in framework.call_args_list], ["zt"])
            source = run.call_args.kwargs["input"]
            self.assertIn("rubylight_zt_idle", source)
            self.assertNotIn("rltsnet", source)


if __name__ == "__main__":
    unittest.main()
