"""Standalone unit tests for Nightjar's declarative settings.toml catalog and generate-settings.py."""

import importlib.util
import json
import pathlib
import shutil
import tempfile
import tomllib
import unittest

SCRIPTS_DIR = pathlib.Path(__file__).resolve().parent
CLIENT_ROOT = SCRIPTS_DIR.parent


def _load_generator():
    spec = importlib.util.spec_from_file_location("generate_settings", SCRIPTS_DIR / "generate-settings.py")
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


GEN = _load_generator()


class NightjarSettingsCatalogTest(unittest.TestCase):
    def test_catalog_parses_with_stdlib_tomllib_and_valid_cross_refs(self):
        parsed = GEN.read_split_toml(CLIENT_ROOT / "protocol/policy/settings.toml")
        for section in ("constants", "android", "retired", "renamed", "android_const", "android_setting", "desktop_setting"):
            self.assertIn(section, parsed)
        cat = GEN.load_catalog(CLIENT_ROOT)
        self.assertGreaterEqual(len(cat["android_const"]), 200)
        self.assertGreaterEqual(len(cat["android_setting"]), 150)
        self.assertGreaterEqual(len(cat["desktop_setting"]), 110)
        self.assertGreaterEqual(len(cat["retired"]), 70)
        self.assertGreaterEqual(len(cat["renamed"]), 1)
        a_pairs = {(s["key"], s["desktop_key"]) for s in cat["android_setting"] if "desktop_key" in s}
        d_pairs = {(s["android_key"], s["key"]) for s in cat["desktop_setting"] if "android_key" in s}
        self.assertEqual(a_pairs, d_pairs)

    def test_search_words_are_few_plain_and_rare(self):
        for words, message in (
            ({"a": ["Dark mode"]}, "plain lower case"),
            ({"a": ["v-sync"]}, "plain lower case"),
            ({"a": ["1", "2", "3", "4", "5", "6", "7"]}, "1 to 6"),
            ({"a": ["lag", "lag"]}, "1 to 6"),
            ({key: ["lag"] for key in "abcde"}, "more than 4"),
        ):
            with self.assertRaisesRegex(ValueError, message):
                GEN.check_search_words("test", words)
        cat = GEN.load_catalog(CLIENT_ROOT)
        # Shared rows take their Android words; a row's own come first.
        self.assertEqual(cat["_search"]["desktop"]["clipboard_sync"], cat["_search"]["android"]["checkbox_clipboard_sync"])
        self.assertIn("vsync", cat["_search"]["android"]["frame_pacing"])
        self.assertNotIn("vsync", cat["_search"]["desktop"]["frame_pacing"])

    def test_search_questions_name_known_rows(self):
        questions = json.loads((CLIENT_ROOT / "protocol/policy/search-questions.json").read_text(encoding="utf-8"))
        self.assertGreater(len(questions), 0)
        self.assertEqual(len({q["ask"] for q in questions}), len(questions))
        cat = GEN.load_catalog(CLIENT_ROOT)
        android = set(cat["_android_by_key"])
        rows = (CLIENT_ROOT / "protocol/desktop-ui/src/ui/settings/rows.rs").read_text(encoding="utf-8")
        for question in questions:
            self.assertLessEqual(set(question.get("android", [])), android, question["ask"])
            for row in question.get("desktop", []):
                known = row in cat["_desktop_by_key"] or row in cat["search"]["desktop_rows"] or f'"{row}"' in rows
                self.assertTrue(known, f"{question['ask']}: {row}")

    def test_load_catalog_rejects_asymmetric_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            dst = root / "protocol/policy/settings.toml"
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(CLIENT_ROOT / "protocol/policy/settings.toml", dst)
            shutil.copytree(CLIENT_ROOT / "protocol/policy/settings.d", root / "protocol/policy/settings.d")
            target = root / "protocol/policy/settings.d/04-input-controller.toml"
            text = target.read_text(encoding="utf-8")
            broken = text.replace('desktop_key = "touch_mode"\n', "", 1)
            self.assertNotEqual(broken, text)
            target.write_text(broken, encoding="utf-8", newline="\n")
            with self.assertRaisesRegex(ValueError, "Asymmetric mapping"):
                GEN.load_catalog(root)

    def test_all_generated_targets_are_current_lf_and_headed(self):
        stale = GEN.run(check=True, root=CLIENT_ROOT)
        self.assertEqual(stale, [], f"stale Nightjar settings targets: {stale}")
        for rel in GEN.ALL_TARGETS:
            raw = (CLIENT_ROOT / rel).read_bytes()
            self.assertNotIn(b"\r\n", raw, f"{rel} has CRLF line endings")
            text = raw.decode("utf-8")
            if rel.endswith(".rs"):
                self.assertTrue(text.startswith("//! "), f"{rel} missing //! module header")
            if rel.endswith(".java"):
                self.assertIn("/**\n", text.split("public class", 1)[0], f"{rel} missing Javadoc header")

    def test_check_detects_staleness_without_mutating_and_regen_fixes_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            # Copy settings.toml, generated targets, and Android/policy inputs used by docs/settings.md.
            copy_files = [
                "protocol/policy/settings.toml",
                "protocol/policy/src/video_pacing.rs",
                "protocol/policy/src/quality.rs",
                "protocol/policy/src/recovery.rs",
                "app/src/main/res/xml/preferences.xml",
                "app/src/main/res/xml/preferences_root.xml",
                "app/src/main/java/com/limelight/preferences/StreamSettings.java",
                "app/src/main/java/com/limelight/preferences/SeekBarPreference.java",
                "app/src/main/java/com/limelight/preferences/StreamPreset.java",
                "app/src/main/java/com/limelight/preferences/PreferenceMigrations.java",
                "app/src/main/java/com/limelight/nvstream/StreamConfiguration.java",
                *GEN.ALL_TARGETS,
            ]
            for val_xml in (CLIENT_ROOT / "app/src/main/res/values").glob("*.xml"):
                copy_files.append(str(val_xml.relative_to(CLIENT_ROOT)).replace("\\", "/"))
            for rel in copy_files:
                dst = root / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(CLIENT_ROOT / rel, dst)
            shutil.copytree(CLIENT_ROOT / "protocol/policy/settings.d", root / "protocol/policy/settings.d")

            self.assertEqual(GEN.run(check=True, root=root), [])

            tampered_java = root / GEN.TARGET_ANDROID_JAVA
            bad_java = tampered_java.read_text(encoding="utf-8") + "// drift\n"
            tampered_java.write_text(bad_java, encoding="utf-8", newline="\n")

            tampered_md = root / GEN.TARGET_SETTINGS_MD
            bad_md = tampered_md.read_text(encoding="utf-8").replace("## Presets", "## Stale Presets", 1)
            tampered_md.write_text(bad_md, encoding="utf-8", newline="\n")

            expected_stale = sorted([GEN.TARGET_ANDROID_JAVA, GEN.TARGET_SETTINGS_MD])
            self.assertEqual(sorted(GEN.run(check=True, root=root)), expected_stale)
            # --check must not modify files on disk.
            self.assertEqual(tampered_java.read_text(encoding="utf-8"), bad_java)
            self.assertEqual(tampered_md.read_text(encoding="utf-8"), bad_md)

            # Regenerating fixes only stale targets and restores exact byte parity.
            self.assertEqual(sorted(GEN.run(check=False, root=root)), expected_stale)
            self.assertEqual(GEN.run(check=True, root=root), [])
            for rel in expected_stale:
                self.assertEqual((root / rel).read_bytes(), (CLIENT_ROOT / rel).read_bytes(), rel)


if __name__ == "__main__":
    unittest.main()
