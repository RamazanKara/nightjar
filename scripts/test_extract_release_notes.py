"""Unit tests for client/scripts/extract_release_notes.py."""

import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import extract_release_notes as ern  # noqa: E402


SAMPLE_NOTES = """# Nightjar release notes

## New in 8.1.0

One-sentence upgrade summary.

Thanks to **Alex Example** (@alex, https://github.com/RamazanKara/nightjar/pull/500).

## What's new

- Feature A.

## 5.1 surround

- Surround speaker alignment fix stays inside 8.1.0.

<details><summary>Under the hood</summary>

- Internal tuning.

</details>

## New in 8.0.1

-

## 8.0.0

Shorthand heading works too.
"""


class ExtractReleaseNotesTests(unittest.TestCase):
    def test_prefers_matching_release_notes_section(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            rn = root / "RELEASE_NOTES.md"
            rn.write_text(SAMPLE_NOTES, encoding="utf-8")
            changelogs = root / "changelogs"
            changelogs.mkdir()
            (changelogs / "456.txt").write_text("• Short Play text\n", encoding="utf-8")
            out = root / "out.md"

            rc = ern.main([
                "--version", "v8.1.0",
                "--version-code", "456",
                "--signing-note", "Signed note.",
                "--release-notes", str(rn),
                "--changelogs-dir", str(changelogs),
                "--out", str(out),
            ])
            self.assertEqual(rc, 0)
            raw = out.read_bytes()
            self.assertNotIn(b"\r\n", raw)
            text = raw.decode("utf-8")
            self.assertIn("One-sentence upgrade summary.", text)
            self.assertIn("Thanks to **Alex Example**", text)
            self.assertIn("## 5.1 surround", text)
            self.assertIn("Surround speaker alignment fix stays inside 8.1.0.", text)
            self.assertIn("<details><summary>Under the hood</summary>", text)
            self.assertNotIn("Short Play text", text)
            self.assertTrue(text.endswith("\n\n---\n\nSigned note.\n"))

    def test_supports_shorthand_version_heading(self):
        body = ern.extract_section(SAMPLE_NOTES, "8.0.0")
        self.assertEqual(body, "Shorthand heading works too.")

    def test_placeholder_section_falls_back_to_fastlane_changelog(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            rn = root / "RELEASE_NOTES.md"
            rn.write_text(SAMPLE_NOTES, encoding="utf-8")
            changelogs = root / "changelogs"
            changelogs.mkdir()
            (changelogs / "455.txt").write_text("• Play fallback line\r\n", encoding="utf-8")

            body, source = ern.build_release_body(
                version="8.0.1",
                version_code="455",
                signing_note="Signed note.",
                release_notes_path=rn,
                changelogs_dir=changelogs,
            )
            self.assertEqual(source, str(changelogs / "455.txt"))
            self.assertEqual(body, "## What's new\n\n• Play fallback line\n\n---\n\nSigned note.\n")

    def test_missing_release_notes_and_changelog_uses_signing_note_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            body, source = ern.build_release_body(
                version="9.9.9",
                version_code="999",
                signing_note="Signed note.",
                release_notes_path=root / "RELEASE_NOTES.md",
                changelogs_dir=root / "changelogs",
            )
            self.assertEqual(source, "signing-note-only")
            self.assertEqual(body, "Signed note.\n")

    def test_exact_version_match_does_not_match_prefix(self):
        notes = "## New in 8.1.0-rc.1\n\nRC notes.\n"
        self.assertIsNone(ern.extract_section(notes, "8.1.0"))
        self.assertEqual(ern.extract_section(notes, "8.1.0-rc.1"), "RC notes.")

    def test_the_notes_thank_people(self):
        for thanks in ("### Thank you!\n\n- **Alex** (@alex) fixed it.\n", "#### Thank you\n\nTo all of you.\n",
                       "### Thank You! 🎉\n\n#### Code\n\n- **Alex** (@alex) fixed it.\n", "### Thanks\n\nAlex.\n"):
            self.assertEqual(ern.section_problems(f"Summary.\n\n{thanks}\n### Fixes\n\n- One.\n"), [])
        for section in ("Thank you!\n\n### Fixes\n\n- One.", "### Thank you!\n\n### Fixes\n\n- One.", "### Thank you!",
                        "### Thank you!\n\n<!-- who? -->\n-\n\n### Fixes\n\n- One.", "### Thank you!\n\n#### Code\n\n### Fixes\n\n- One."):
            with self.subTest(section=section):
                self.assertIn("no `Thank you!` section", " ".join(ern.section_problems(section)))

    def test_the_notes_never_say_what_we_tested_with(self):
        thanks = "### Thank you!\n\n- **Alex** (@alex) tested it on an NVIDIA Shield, 3 ms faster.\n\n### Fixes\n\n"
        for line in (
            "It cuts uneven pictures to 20 % on a Retroid Pocket 6",
            "RX 9070 XT: 5.1 ms, down from 19",
            "Hardware validation on RX 7900XT passed",
            "On our TV it took 3 ms",
            "The stream runs 60 s with our Radeon",
            "On a Steam Deck a picture takes 3 ms less",
            "TCL C6K: the delay falls by 30 %",
            "On the 9070 XT: 5 ms",
            "Nearly halved in our test streams on a Radeon RX 7900 XT, from 197 to 103",
            "At 4K and 120 fps on an M6, a picture is on its way after 8 ms",
            "Measured on a Radeon",
            "Tested with a GeForce",
            "On our Retroid handheld, the stream came back by itself",
            "In our tests on an Intel laptop, it was smoother",
            "On an RX 7000 a picture takes 0.5 ms longer",
            "On an RTX 5080 we measured less",
            "Measurements on a Radeon show it",
        ):
            with self.subTest(line=line):
                self.assertIn("what we tested with", " ".join(ern.section_problems(f"{thanks}- One. {line}.")))
        for line in (
            "Late pictures nearly halved in our test streams, from 197 to 103",
            "In our measurements on Android about 4 ms sooner than with Low latency",
            "The fast lane is now on NVIDIA and every Radeon graphics card, until now only the RX 7000 had it",
            "AV1 needs a Radeon RX 7000 or newer",
            "Faster on the Exynos 1380, such as the Galaxy Tab S9 FE",
            "For the Radeon RX 7900 XT: no more black screen",
            "The picture no longer stays black on an M1",
            "Retroid Pocket 6: the back buttons work",
            "The download is verified with Rubylight's key",
            "Read more on our website and in our TV app",
            "On the NVIDIA Shield, the picture no longer stops for 500 ms",
            "NVIDIA Shield no longer shows only half the picture",
            "AV1 needs a Radeon RX 7000 or newer, and saves half the bitrate",
            "No more standstill on TCL Google TVs",
            "Assassin's Creed Odyssey no longer stops for 500 ms",
            "Files from our Mac build are signed",
        ):
            with self.subTest(line=line):
                self.assertEqual(ern.section_problems(f"{thanks}- One. {line}."), [])

    def test_what_follows_the_thank_you_is_looked_at_too(self):
        for rest in ("#### Fixes\n\n- Measured on a Radeon.", "**Tested.** On a Retroid it took 3 ms."):
            with self.subTest(rest=rest):
                problems = ern.section_problems(f"### Thank you!\n\n- **Alex** (@alex) fixed it.\n\n{rest}")
                self.assertIn("what we tested with", " ".join(problems))


if __name__ == "__main__":
    unittest.main()
