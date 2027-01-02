"""Tests for client/scripts/headset_release.py (post-release headset alpha attachment)."""
import json
import pathlib
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import headset_release


class HeadsetReleaseTest(unittest.TestCase):
    def test_refuses_draft_final_or_missing_ordinary_apk_and_sums(self):
        base = {
            "tagName": "v8.3.2-beta.4",
            "isDraft": False,
            "isPrerelease": True,
            "body": "**[Download for Android](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.4/nightjar-8.3.2-beta.4.apk)**",
            "assets": [
                {"name": "nightjar-8.3.2-beta.4.apk", "state": "uploaded"},
                {"name": "SHA256SUMS-8.3.2-beta.4.txt", "state": "uploaded"},
            ],
        }
        headset_release.verify_ordinary_published(base, "v8.3.2-beta.4")

        for bad_patch in (
            {"isDraft": True},
            {"isPrerelease": False},
            {"assets": [{"name": "SHA256SUMS-8.3.2-beta.4.txt", "state": "uploaded"}]},
            {"assets": [{"name": "nightjar-8.3.2-beta.4.apk", "state": "uploaded"}]},
        ):
            broken = dict(base, **bad_patch)
            with self.assertRaises(SystemExit, msg=f"must refuse {bad_patch}"):
                headset_release.verify_ordinary_published(broken, "v8.3.2-beta.4")

    def test_with_headset_link_appends_to_download_line_idempotently(self):
        tag = "v8.3.2-beta.4"
        body = (
            "## Nightjar 8.3.2-beta.4\n\n"
            "**[Download for Android](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.4/nightjar-8.3.2-beta.4.apk)**"
            " · [LG TV](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.4/com.butterpollo.nightjar_8.3.2-beta.4_arm.ipk)\n\n"
            "Changes...\n"
        )
        once = headset_release.with_headset_link(body, tag)
        self.assertIn(
            " · [Quest and Steam Frame (alpha)](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.4/nightjar-headset-alpha-8.3.2-beta.4.apk)\n",
            once,
        )
        self.assertEqual(headset_release.with_headset_link(once, tag), once)

    def test_publish_writes_separate_headset_sums_uploads_and_updates_body(self):
        tag = "v8.3.2-beta.4"
        version = "8.3.2-beta.4"
        with tempfile.TemporaryDirectory() as tmp:
            d = pathlib.Path(tmp)
            (d / f"nightjar-headset-alpha-{version}.apk").write_bytes(b"headset-apk-bytes")
            (d / "nightjar-headset-alpha.apk").write_bytes(b"headset-apk-bytes")
            (d / f"nightjar-headset-alpha-{version}-mapping.txt").write_text("map\n", encoding="utf-8")

            calls = []
            rel_json = json.dumps({
                "tagName": tag,
                "isDraft": False,
                "isPrerelease": True,
                "body": "**[Download for Android](https://example/nightjar.apk)** · [LG TV](https://example/tv.ipk)\n",
                "assets": [
                    {"name": f"nightjar-{version}.apk", "state": "uploaded"},
                    {"name": f"SHA256SUMS-{version}.txt", "state": "uploaded"},
                ],
            })

            def fake_gh(*args):
                calls.append(args)
                if args[:2] == ("release", "view"):
                    return rel_json
                return ""

            with patch.object(headset_release, "gh", side_effect=fake_gh):
                headset_release.main(["publish", "--tag", tag, "--dir", str(d)])

            sums_path = d / f"SHA256SUMS-{version}-headset.txt"
            self.assertTrue(sums_path.is_file())
            sums_text = sums_path.read_text(encoding="utf-8")
            self.assertIn(f"nightjar-headset-alpha-{version}.apk", sums_text)
            self.assertIn("nightjar-headset-alpha.apk", sums_text)
            self.assertNotIn(f"nightjar-{version}.apk", sums_text)

            upload_calls = [c for c in calls if c[:2] == ("release", "upload")]
            self.assertEqual(len(upload_calls), 2)
            self.assertTrue(any(f"SHA256SUMS-{version}-headset.txt" in str(a) for a in upload_calls[1]))
            self.assertFalse(any(f"SHA256SUMS-{version}.txt" in str(a) for c in upload_calls for a in c))
            edit_calls = [c for c in calls if c[:2] == ("release", "edit")]
            self.assertEqual(len(edit_calls), 1)
            body_out = (d / "headset-body.md").read_text(encoding="utf-8")
            self.assertIn("[Quest and Steam Frame (alpha)]", body_out)

    def test_release_workflow_decouples_headset_and_isolates_signing_secrets(self):
        import yaml
        wf_path = pathlib.Path(__file__).resolve().parents[1] / ".github/workflows/release.yml"
        wf = yaml.safe_load(wf_path.read_text(encoding="utf-8"))
        jobs = wf["jobs"]

        # Finding 2 & 5: release must NEVER wait on or touch android-headset.
        self.assertNotIn("android-headset", jobs["release"]["needs"])
        release_text = json.dumps(jobs["release"])
        self.assertNotIn("nightjar-headset-alpha", release_text)
        self.assertNotIn("android-headset", release_text)

        # Finding 2: attach-headset runs strictly after release + android-headset, best-effort.
        attach = jobs["attach-headset"]
        self.assertEqual(set(attach["needs"]), {"preflight", "release", "android-headset"})
        self.assertTrue(attach.get("continue-on-error"))

        # Finding 3: only the pre-check and single isolated apksigner step in android-headset see signing secrets.
        secret_steps = [
            step.get("name", "")
            for step in jobs["android-headset"]["steps"]
            if "NIGHTJAR_KEYSTORE" in json.dumps(step) or "NIGHTJAR_KEY_" in json.dumps(step)
        ]
        self.assertEqual(
            secret_steps,
            ["Check the signing secrets", "Sign the verified headset alpha APK"],
        )

    def test_headset_doc_uses_app_help_path_and_no_experimental(self):
        doc = (pathlib.Path(__file__).resolve().parents[1] / "docs" / "headset.md").read_text(encoding="utf-8")
        self.assertNotIn("Settings → Help →", doc)
        self.assertIn("Settings → App → Help → Share problem report", doc)
        self.assertIn("Settings → App → Help → Headset XR Probe", doc)
        self.assertNotIn("experimental", doc.lower())


if __name__ == "__main__":
    unittest.main()
