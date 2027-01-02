"""Every setting a Nightjar app shows is read by the code that acts on it, and the settings reference
lists the desktop app's rows as they are.

A setting nothing reads looks fine in every other test: the row is drawn, saved and reset. These
checks read the sources only, so they run without a build.
"""

import pathlib
import re
import tomllib
import unittest

CLIENT = pathlib.Path(__file__).resolve().parent.parent
PROTOCOL = CLIENT / "protocol"
JAVA = CLIENT / "app/src/main/java"
SETTINGS_UI = PROTOCOL / "desktop-ui/src/ui"

# Desktop keys no code reads, and why each may stay.
UNREAD_DESKTOP = {
    "settings_version": "the marker of the settings file's own migration (config/migrate.rs)",
    "simple_smoothness": "Recommended writes what it stands for into Video and Display & image",
    "simple_picture": "as simple_smoothness",
    "show_debug_settings": "the settings page's own: whether it lists Debug",
}
# Rows an LG TV shows whose value the app's own source does not name: where the shared code reads it.
WEBOS_READ_IN = {
    "show_debug_settings": "desktop-ui/src/ui/settings.rs",
    "theme": "desktop-ui/src/ui/navigation.rs",
    "high_contrast": "desktop-ui/src/ui/navigation.rs",
    "reduce_motion": "desktop-ui/src/ui/navigation.rs",
    "language": "desktop-ui/src/ui/navigation.rs",
    "quick_resume": "desktop-ui/src/ui/pcs.rs",
    "home_card_size": "desktop-ui/src/ui/plugins.rs",
    "home_artwork": "desktop-ui/src/ui/home/hero.rs",
    "deadzone": "desktop-config/src/gamepad_types.rs",
    "stick_outer_deadzone": "desktop-config/src/gamepad_types.rs",
    "trigger_deadzone": "desktop-config/src/gamepad_types.rs",
}
# Fields of Android's PreferenceConfiguration no other class reads, and why.
UNREAD_FIELDS = {
    "internetPlay": "read where a PC is polled, before a stream has a configuration",
    "jumboFrames": "read by PreferenceConfiguration.jumboFrames(Context), also before a stream",
}


def catalog():
    base = PROTOCOL / "policy/settings.toml"
    parts = [base.read_text(encoding="utf-8")]
    split_dir = base.with_name("settings.d")
    if split_dir.is_dir():
        parts.extend(p.read_text(encoding="utf-8") for p in sorted(split_dir.glob("*.toml")))
    return tomllib.loads("\n".join(parts))


def is_test(path):
    name = path.name
    return "tests" in path.parts or "test" in path.parts or name.endswith(("tests.rs", "test.rs")) or name.startswith("tests_")


def rust(*crates):
    """The code that ships of these crates: {path: text}, without test modules."""
    out = {}
    for crate in crates:
        for path in sorted((PROTOCOL / crate / "src").rglob("*.rs")):
            if is_test(path):
                continue
            text = path.read_text(encoding="utf-8")
            tests = re.search(r"#\[cfg\(test\)\]\s*(?:pub )?mod \w+ \{", text)
            out[path] = text[: tests.start()] if tests else text
    return out


def reads(texts):
    """Every `.name` that is no call."""
    return {name for text in texts for name in re.findall(r"\.(\w+)\b(?!\()", text)}


def list_of(path, name):
    """The strings of a Rust `const NAME: … = &[…];`."""
    text = path.read_text(encoding="utf-8")
    body = re.search(r"const " + name + r": [^=]*= &?\[(.*?)\];", text, re.S).group(1)
    return re.findall(r'"([^"]+)"', body)


def rows_by_section():
    """The desktop settings page's rows (their keys), section by section (`SECTION_KEYS`)."""
    text = (SETTINGS_UI / "settings.rs").read_text(encoding="utf-8")
    body = text[text.index("SECTION_KEYS: ["):]
    body = body[: body.index("\n];")]
    sections = [
        [re.findall(r'"(\w+)"', keys) for keys in re.findall(r"&\[(\s*\"[^\]]+)\]", part)]
        for part in re.split(r"\n    &\[", body)[1:]
    ]
    # Quick settings shares its translated label with navigation and the page itself.
    essentials = (SETTINGS_UI / "settings/essentials.rs").read_text(encoding="utf-8")
    labels = dict(re.findall(r'const (\w+): &str = en\("([^"]+)"\);', essentials))
    names = text[text.index("SETTINGS_SECTIONS: ["):]
    names = [
        title or labels[symbol]
        for title, symbol in re.findall(r'^\s*(?:en\("([^"]+)"\)|(\w+)),', names[: names.index("];")], re.M)
    ]
    assert len(names) == len(sections), "SETTINGS_SECTIONS and SECTION_KEYS differ"
    return dict(zip(names, sections))


class SettingsAreReadTest(unittest.TestCase):
    def test_every_desktop_setting_is_read_outside_its_own_page(self):
        code = rust("desktop", "desktop-media", "desktop-ui", "webos", "desktop-config")
        acting = [
            text
            for path, text in code.items()
            if SETTINGS_UI / "settings" not in path.parents
            and path != SETTINGS_UI / "settings.rs"
            and path.name not in ("override_fields.rs", "defaults_gen.rs", "migrate.rs")
            and not (path.parent.name == "src" and path.name == "config.rs")
        ]
        read = reads(acting)
        unread = {s["key"] for s in catalog()["desktop_setting"] if s["key"] not in read}
        self.assertEqual(unread, set(UNREAD_DESKTOP), "read by nothing, or an exemption that is not needed")

    def test_an_lg_tv_shows_only_settings_its_app_reads(self):
        tv = SETTINGS_UI / "settings/tv.rs"
        hidden = set(list_of(tv, "HIDDEN"))
        hidden_sections = set(list_of(tv, "HIDDEN_SECTIONS"))
        ios_only = set(list_of(SETTINGS_UI / "settings/ios.rs", "IOS_ONLY_KEYS"))
        apple_tv_only = set(list_of(tv, "APPLE_TV_ONLY"))
        read = reads(rust("webos").values())
        unread = set()
        for section, rows in rows_by_section().items():
            if section in hidden_sections:
                continue
            for keys in rows:
                if keys[0] in hidden | ios_only | apple_tv_only or keys[0].startswith("simple_"):
                    continue
                if not read & set(keys):
                    unread.add(keys[0])
        self.assertEqual(unread, set(WEBOS_READ_IN), "shown on an LG TV and not read there")
        for key, path in WEBOS_READ_IN.items():
            self.assertIn(key, reads([(PROTOCOL / path).read_text(encoding="utf-8")]), path)

    def test_every_android_setting_shown_is_read(self):
        shown = set(re.findall(r'android:key="([^"]+)"', (CLIENT / "app/src/main/res/xml/preferences.xml").read_text(encoding="utf-8")))
        code = {}
        for path in sorted(JAVA.rglob("*")):
            if path.suffix in (".java", ".kt") and path.name != "SettingsCatalogGen.java":
                code[path] = path.read_text(encoding="utf-8")
        names = {}
        for const in catalog()["android_const"]:
            if const["type"] == "String":
                names.setdefault(const["value"], set()).add(const["name"])
        for text in code.values():
            for name, value in re.findall(r'String (\w+)\s*=\s*"([^"]+)"', text):
                names.setdefault(value, set()).add(name)
        # Rows of the page itself (its folds, the line on controller shortcuts, Reset layout and "Show debug settings") and the four
        # Control Center buttons, whose keys StreamMenuCatalog puts together.
        own = re.compile(r"more_\w+|controller_shortcuts_help|reset_osc|checkbox_show_debug_settings|list_stream_menu_button_(y|x|lb|rb)")
        pages = ("SettingRules", "SettingsSearch", "SettingsRail", "SettingsPreview")
        words = set()
        for path, text in code.items():
            if path.name.startswith(pages):
                continue
            text = re.sub(r'String \w+\s*=\s*"[^"]+"', "", text)
            words |= set(re.findall(r'"([\w.]+)"', text)) | set(re.findall(r"\b[A-Z][A-Z0-9_]{3,}\b", text))
        keys = [s["key"] for s in catalog()["android_setting"] if s["key"] in shown and not own.fullmatch(s["key"])]
        self.assertGreater(len(keys), 150)
        self.assertEqual([k for k in keys if k not in words and not names.get(k, set()) & words], [])

    def test_every_field_of_androids_settings_is_used(self):
        prefs = JAVA / "com/limelight/preferences"
        text = (prefs / "PreferenceConfiguration.java").read_text(encoding="utf-8")
        fields = {
            name.strip()
            for names in re.findall(r"^    public (?!static|class|enum|interface|final class)(?:volatile )?[\w.<>\[\]]+ ([\w, ]+);", text, re.M)
            for name in names.split(",")
        }
        self.assertGreater(len(fields), 100)
        # What the configuration itself works out from a field, not where it sets one.
        code = re.sub(r"//[^\n]*|/\*.*?\*/|^    public [^(;]*;", "", text, flags=re.M | re.S)
        used = set(re.findall(r"\b(\w+)\b(?!\s*=[^=])(?!\()", code)) & fields
        for path in JAVA.rglob("*.java"):
            if path.name not in ("PreferenceReader.java", "PreferenceConfiguration.java"):
                used |= set(re.findall(r"\.(\w+)\b(?!\s*=[^=])(?!\()", path.read_text(encoding="utf-8")))
        self.assertEqual(fields - used, set(UNREAD_FIELDS), "saved and read back, but nothing acts on it")


class SettingsReferenceTest(unittest.TestCase):
    """client/docs/settings.md, "Nightjar for Windows and Linux": written by hand from the app's rows."""

    def test_the_desktop_tables_list_the_rows_in_order_with_their_defaults(self):
        text = (CLIENT / "docs/settings.md").read_text(encoding="utf-8")
        text = text[text.index("## Nightjar for Windows and Linux"):]
        defaults = {s["key"]: s for s in catalog()["desktop_setting"]}
        ios_only = set(list_of(SETTINGS_UI / "settings/ios.rs", "IOS_ONLY_KEYS"))
        # A computer with a touch screen has these two of an iPhone's rows.
        ios_only -= set(list_of(SETTINGS_UI / "settings/finger_tap_rows.rs", "KEYS"))
        # An Apple TV's own rows are in docs/tvos.md.
        ios_only |= set(list_of(SETTINGS_UI / "settings/tv.rs", "APPLE_TV_ONLY"))
        for section, rows in rows_by_section().items():
            part = text[text.index(f"\n### {section}\n"):]
            part = part[: part.index("\n### ", 5)]
            listed = re.findall(r"^\| [^|]*<br>`(\w+)`(?: and `(\w+)`)? \| \w+ \| ([^|]*) \|", part, re.M)
            # The side bar's side is offered on an iPhone Duo alone.
            drawn = [k for k in rows if k[0] not in ios_only and k[0] != "duo_rail_right"]
            self.assertEqual([key for key, _, _ in listed], [keys[0] for keys in drawn], section)
            for (key, second, default), keys in zip(listed, drawn):
                if second:
                    self.assertEqual([key, second], keys, section)
                value = defaults[key]["default_expr"]
                if defaults[key]["rust_type"] == "bool" and default in ("On", "Off"):
                    self.assertEqual(default, {"true": "On", "false": "Off"}.get(value, default), key)


if __name__ == "__main__":
    unittest.main()
