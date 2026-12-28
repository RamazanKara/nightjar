"""Exercise Windows SDK tool selection without relying on the runner's PATH."""

import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import windows_network_tools as tools


class NetworkToolsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.env = root / "github_env"
        self.compiler = root / "ucrt64/bin/gcc.exe"
        self.vswhere = root / "Microsoft Visual Studio/Installer/vswhere.exe"
        for path in (self.compiler, self.vswhere):
            path.parent.mkdir(parents=True)
            path.touch()
        self.enterContext(patch.dict(os.environ, {
            "ProgramFiles": str(root), "ProgramFiles(x86)": str(root),
            "MSYS_ROOT": str(root), "NETWORK_CC": "ucrt64/bin/gcc.exe",
            "GITHUB_ENV": str(self.env),
        }))

    @patch.object(tools.subprocess, "check_output")
    def test_prefers_standalone(self, locate):
        cmake = self.env.parent / "CMake/bin/cmake.exe"
        cmake.parent.mkdir(parents=True)
        cmake.touch()
        tools.main()
        locate.assert_not_called()
        self.assertIn(f"NETWORK_CMAKE={cmake}", self.env.read_text(encoding="utf-8").splitlines())

    @patch.object(tools.subprocess, "check_output")
    def test_visual_studio_only(self, locate):
        cmake = self.env.parent / "Visual Studio/BuildTools/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe"
        cmake.parent.mkdir(parents=True)
        cmake.touch()
        locate.return_value = f"{cmake}\r\n"
        tools.main()
        args = locate.call_args.args[0]
        self.assertEqual(args[0], self.vswhere)
        self.assertEqual(args[args.index("-find") + 1], r"Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe")
        self.assertEqual(self.env.read_text(encoding="utf-8").splitlines(),
                         [f"NETWORK_CMAKE={cmake}", f"NETWORK_CC={self.compiler}"])

    @patch.object(tools.subprocess, "check_output", return_value="")
    def test_missing_native_cmake(self, locate):
        for installed in (True, False):
            if not installed:
                self.vswhere.unlink()
            with self.subTest(vswhere=installed), self.assertRaisesRegex(SystemExit, "Missing native CMake"):
                tools.main()
            self.assertFalse(self.env.exists())
        locate.assert_called_once()


if __name__ == "__main__":
    unittest.main()
