"""Regression test for Decky's frozen Python (nightjar#340).

Decky runs plugin backends on a PyInstaller Python without `xml.etree` or `shlex`, so the
plugin crashed at import time. This test runs the host probe and launcher quote in a fresh
interpreter with both modules blocked, the way Decky's Python presents them.
"""

from __future__ import annotations

import subprocess
import sys
import unittest
from pathlib import Path

PY_MODULES = str(Path(__file__).resolve().parents[1] / "py_modules")

SCRIPT = r"""
import sys

class Blocker:
    BLOCKED = {"xml.etree", "xml.etree.ElementTree", "shlex"}

    def find_spec(self, fullname, path=None, target=None):
        if fullname in self.BLOCKED:
            raise ImportError(f"blocked in Decky-like Python: {fullname}")
        return None

sys.meta_path.insert(0, Blocker())
for name in list(sys.modules):
    if name == "shlex" or name == "xml.etree" or name.startswith("xml.etree."):
        del sys.modules[name]

sys.path.insert(0, __PY_MODULES__)

from nightjar_decky import host_probe, launcher

assert host_probe.ET.ParseError is not None
parsed = host_probe.parse_serverinfo_xml(
    b"<root><state>SUNSHINE_SERVER_BUSY</state><currentgame>7</currentgame>"
    b"<hostname>Deck PC</hostname><HttpsPort>47984</HttpsPort></root>"
)
assert parsed["hostname"] == "Deck PC", parsed
assert parsed["current_game"] == 7, parsed
apps = host_probe.parse_applist_xml(
    b"<root><App><ID>1</ID><AppTitle>Game One</AppTitle><UUID>u1</UUID></App></root>"
)
assert len(apps) == 1 and apps[0].name == "Game One", apps
assert host_probe.parse_serverinfo_xml(b"<root><state>") is None

from nightjar_decky._compat import shlex_join

joined = shlex_join(["flatpak", "run", "--host=My PC", "it's"])
assert joined == "flatpak run '--host=My PC' 'it'\"'\"'s'", joined

seen = {}
class FakePopen:
    pid = 4242
    def __init__(self, argv, **kwargs):
        seen["argv"] = argv
        seen["env"] = kwargs.get("env", {})

result = launcher.launch_flatpak(
    host_ref="My PC",
    popen=FakePopen,
    env={"GAMESCOPE_WAYLAND_DISPLAY": "gamescope-0", "PATH": "/usr/bin"},
)
assert result["ok"], result
assert result["argv"][2:4] == ["--nosocket=wayland", "--socket=x11"], result["argv"]
assert seen["argv"] == result["argv"], seen

print("compat-ok")
"""


class CompatTests(unittest.TestCase):
    def test_plugin_imports_and_parses_without_xml_etree_or_shlex(self) -> None:
        res = subprocess.run(
            [sys.executable, "-c", SCRIPT.replace("__PY_MODULES__", repr(PY_MODULES))],
            capture_output=True,
            text=True,
            timeout=60,
        )
        self.assertEqual(res.returncode, 0, f"stdout:\n{res.stdout}\nstderr:\n{res.stderr}")
        self.assertIn("compat-ok", res.stdout)


if __name__ == "__main__":
    unittest.main()
