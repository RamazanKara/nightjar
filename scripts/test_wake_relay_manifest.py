"""Check the TV relay's manifest overlay without a release signing key."""

from pathlib import Path
import unittest
from xml.etree import ElementTree

SRC = Path(__file__).resolve().parents[1] / "app/src"
ANDROID = "{http://schemas.android.com/apk/res/android}"
TOOLS = "{http://schemas.android.com/tools}"


class WakeRelayManifestTest(unittest.TestCase):
    def test_store_removes_each_github_declaration_at_its_original_path(self):
        main = ElementTree.parse(SRC / "main/AndroidManifest.xml")
        store = ElementTree.parse(SRC / "store/AndroidManifest.xml")
        for path, name in (
            ("application/service", ".computers.WakeRelayService"),
            ("application/receiver", ".computers.WakeRelayBootReceiver"),
            ("uses-permission", "android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE"),
            ("uses-permission", "android.permission.RECEIVE_BOOT_COMPLETED"),
        ):
            with self.subTest(name=name):
                selector = f"{path}[@{ANDROID}name='{name}']"
                declared = main.findall(selector)
                self.assertEqual(len(declared), 1)
                if path.startswith("application/"):
                    self.assertEqual(declared[0].get(ANDROID + "exported"), "false")
                if path == "application/service":
                    self.assertEqual(declared[0].get(ANDROID + "foregroundServiceType"), "connectedDevice")
                self.assertEqual([entry.get(TOOLS + "node") for entry in store.findall(selector)], ["remove"])


if __name__ == "__main__":
    unittest.main()
