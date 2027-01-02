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

    def test_store_removes_keyboard_accessibility_service_and_bind_permission(self):
        main = ElementTree.parse(SRC / "main/AndroidManifest.xml")
        store = ElementTree.parse(SRC / "store/AndroidManifest.xml")
        selector = f"application/service[@{ANDROID}name='.binding.input.KeyboardAccessibilityService']"
        declared = main.findall(selector)
        self.assertEqual(len(declared), 1)
        self.assertEqual(declared[0].get(ANDROID + "exported"), "true")
        self.assertEqual(
            declared[0].get(ANDROID + "permission"),
            "android.permission.BIND_ACCESSIBILITY_SERVICE",
        )
        self.assertEqual([entry.get(TOOLS + "node") for entry in store.findall(selector)], ["remove"])
        # No other service in main declares BIND_ACCESSIBILITY_SERVICE that store would leave behind.
        all_bind = main.findall(
            f"application/service[@{ANDROID}permission='android.permission.BIND_ACCESSIBILITY_SERVICE']"
        )
        self.assertEqual([s.get(ANDROID + "name") for s in all_bind], [".binding.input.KeyboardAccessibilityService"])

    def test_store_caps_legacy_bluetooth_permission_at_api_30(self):
        main = ElementTree.parse(SRC / "main/AndroidManifest.xml")
        store = ElementTree.parse(SRC / "store/AndroidManifest.xml")
        selector = f"uses-permission[@{ANDROID}name='android.permission.BLUETOOTH']"
        main_bt = main.findall(selector)
        store_bt = store.findall(selector)
        self.assertEqual(len(main_bt), 1)
        self.assertIsNone(main_bt[0].get(ANDROID + "maxSdkVersion"))
        self.assertEqual(len(store_bt), 1)
        self.assertEqual(store_bt[0].get(ANDROID + "maxSdkVersion"), "30")


if __name__ == "__main__":
    unittest.main()
