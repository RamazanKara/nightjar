"""Run AppRun against the package's fallback layout and a partial system library cache."""

import os
import sys
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


@unittest.skipUnless(sys.platform == "linux", "AppImage launcher needs a shell")
class AppRunTests(unittest.TestCase):
    def test_only_missing_libraries_come_from_the_image(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            shutil.copy(HERE / "AppRun", root)
            recipe = (HERE / "build-packages.sh").read_text()
            for soname, folder in re.findall(r"([\w.-]+):(lib/fallback/[\w.-]+)", recipe):
                (root / folder).mkdir(parents=True, exist_ok=True)
                (root / folder / soname).touch()
            for name, body in {
                "ldconfig": 'printf "%s" "$CACHE"',
                "nightjar": 'echo "$LD_LIBRARY_PATH"',
            }.items():
                (root / name).write_text("#!/bin/sh\n" + body + "\n")
                (root / name).chmod(0o755)
            libs = {"libva.so.2", "libva-drm.so.2", "libdrm.so.2"}
            for missing in [set(), libs, *({lib} for lib in libs)]:
                with self.subTest(missing=missing):
                    cache = "".join(f"\t{lib} (libc6,x86-64) => /usr/lib/{lib}\n" for lib in libs - missing)
                    env = {"PATH": f"{root}:{os.defpath}", "CACHE": cache, "LD_LIBRARY_PATH": "/existing"}
                    paths = subprocess.check_output([root / "AppRun"], env=env, text=True).strip().split(":")
                    self.assertEqual(paths.pop(), "/existing")
                    self.assertEqual({lib.name for path in paths for lib in Path(path).iterdir()}, missing)
