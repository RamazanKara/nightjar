#!/usr/bin/env python3
"""Tests for standalone headset.yml workflow and client/scripts/headset_release.py."""
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import headset_release as hr


class HeadsetReleaseTest(unittest.TestCase):
    def test_refuses_duplicate_release_or_tag(self):
        with patch.object(hr, "find_releases_for_tag", return_value=[{"id": 1, "tag_name": "headset-alpha-8.3.2-beta.4", "draft": False}]), \
             patch.object(hr, "tag_ref_exists", return_value=False):
            with self.assertRaises(SystemExit):
                hr.ensure_absent("v8.3.2-beta.4")

        with patch.object(hr, "find_releases_for_tag", return_value=[]), \
             patch.object(hr, "tag_ref_exists", return_value=True):
            with self.assertRaises(SystemExit):
                hr.ensure_absent("v8.3.2-beta.4")

        with patch.object(hr, "find_releases_for_tag", return_value=[]), \
             patch.object(hr, "tag_ref_exists", return_value=False):
            self.assertEqual(hr.ensure_absent("v8.3.2-beta.4"), ("8.3.2-beta.4", "headset-alpha-8.3.2-beta.4"))

    def test_publish_creates_draft_uploads_verifies_and_publishes_prerelease(self):
        calls = []
        with tempfile.TemporaryDirectory() as tmp:
            d = pathlib.Path(tmp)
            (d / "nightjar-headset-alpha-8.3.2-beta.4.apk").write_bytes(b"headset-apk-bytes")
            (d / "nightjar-headset-alpha.apk").write_bytes(b"headset-apk-bytes")
            (d / "nightjar-headset-alpha-8.3.2-beta.4-mapping.txt").write_text("map\n", encoding="utf-8")

            expected_apk_sha = hr.digest(d / "nightjar-headset-alpha.apk")
            state = {"created": False}

            def fake_gh(*args):
                calls.append(args)
                if args[:2] == ("api", "repos/RamazanKara/nightjar/releases?per_page=100"):
                    if not state["created"]:
                        return "[]"
                    sums_sha = hr.digest(d / "SHA256SUMS-8.3.2-beta.4-headset.txt")
                    return json.dumps([{
                        "id": 77,
                        "tag_name": "headset-alpha-8.3.2-beta.4",
                        "draft": True,
                        "assets": [
                            {"name": "nightjar-headset-alpha-8.3.2-beta.4.apk", "state": "uploaded", "digest": f"sha256:{expected_apk_sha}"},
                            {"name": "nightjar-headset-alpha.apk", "state": "uploaded", "digest": f"sha256:{expected_apk_sha}"},
                            {"name": "SHA256SUMS-8.3.2-beta.4-headset.txt", "state": "uploaded", "digest": f"sha256:{sums_sha}"},
                        ],
                    }])
                if args[:2] == ("api", "repos/RamazanKara/nightjar/git/matching-refs/tags/headset-alpha-8.3.2-beta.4"):
                    return "[]"
                if args[:3] == ("release", "create", "headset-alpha-8.3.2-beta.4"):
                    state["created"] = True
                    return ""
                return ""

            marker = d / "draft-marker.json"
            with patch.object(hr, "gh", side_effect=fake_gh):
                hr.main(["publish", "--beta-tag", "v8.3.2-beta.4", "--target", "deadbeef", "--dir", str(d), "--marker", str(marker)])
            self.assertFalse(marker.exists())

            create_call = next(c for c in calls if c[:2] == ("release", "create"))
            self.assertIn("--draft", create_call)
            self.assertIn("--prerelease", create_call)
            self.assertIn("--latest=false", create_call)
            edit_call = next(c for c in calls if c[:2] == ("release", "edit"))
            self.assertIn("--draft=false", edit_call)
            self.assertIn("--prerelease", edit_call)
            self.assertIn("--latest=false", edit_call)
            sums = (d / "SHA256SUMS-8.3.2-beta.4-headset.txt").read_text(encoding="utf-8")
            self.assertIn("nightjar-headset-alpha-8.3.2-beta.4.apk", sums)
            self.assertIn("nightjar-headset-alpha.apk", sums)

    def test_failed_upload_deletes_half_made_draft_and_tag(self):
        calls = []
        with tempfile.TemporaryDirectory() as tmp:
            d = pathlib.Path(tmp)
            (d / "nightjar-headset-alpha-8.3.2-beta.4.apk").write_bytes(b"apk")
            (d / "nightjar-headset-alpha.apk").write_bytes(b"apk")
            state = {"created": False}

            def fake_gh(*args):
                calls.append(args)
                if args[:2] == ("api", "repos/RamazanKara/nightjar/releases?per_page=100"):
                    if not state["created"]:
                        return "[]"
                    return json.dumps([{"id": 99, "tag_name": "headset-alpha-8.3.2-beta.4", "draft": True}])
                if args[:2] == ("api", "repos/RamazanKara/nightjar/git/matching-refs/tags/headset-alpha-8.3.2-beta.4"):
                    return json.dumps([{"ref": "refs/tags/headset-alpha-8.3.2-beta.4"}]) if state["created"] else "[]"
                if args[:2] == ("release", "create"):
                    state["created"] = True
                    return ""
                if args[:2] == ("release", "upload"):
                    raise subprocess.CalledProcessError(1, ["gh", "release", "upload"], stderr="network boom")
                return ""

            marker = d / "draft-marker.json"
            with patch.object(hr, "gh", side_effect=fake_gh):
                with self.assertRaises(subprocess.CalledProcessError):
                    hr.main(["publish", "--beta-tag", "v8.3.2-beta.4", "--target", "deadbeef", "--dir", str(d), "--marker", str(marker)])

            self.assertIn(("api", "-X", "DELETE", "repos/RamazanKara/nightjar/releases/99"), calls)
            self.assertIn(("api", "-X", "DELETE", "repos/RamazanKara/nightjar/git/refs/tags/headset-alpha-8.3.2-beta.4"), calls)
            self.assertFalse(marker.exists())

    def test_refused_start_with_foreign_draft_or_tag_leaves_both_untouched_on_cleanup(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = pathlib.Path(tmp)
            (d / "nightjar-headset-alpha-8.3.2-beta.4.apk").write_bytes(b"apk")
            (d / "nightjar-headset-alpha.apk").write_bytes(b"apk")
            marker = d / "draft-marker.json"

            # Scenario A: pre-existing foreign draft release; Scenario B: pre-existing orphan tag.
            for foreign_releases, foreign_tags in [
                ([{"id": 555, "tag_name": "headset-alpha-8.3.2-beta.4", "draft": True}], []),
                ([], [{"ref": "refs/tags/headset-alpha-8.3.2-beta.4"}]),
            ]:
                calls = []

                def fake_gh(*args):
                    calls.append(args)
                    if args[:2] == ("api", "repos/RamazanKara/nightjar/releases?per_page=100"):
                        return json.dumps(foreign_releases)
                    if args[:2] == ("api", "repos/RamazanKara/nightjar/git/matching-refs/tags/headset-alpha-8.3.2-beta.4"):
                        return json.dumps(foreign_tags)
                    raise AssertionError(f"unexpected mutating gh call: {args}")

                with patch.object(hr, "gh", side_effect=fake_gh):
                    with self.assertRaises(SystemExit):
                        hr.main(["publish", "--beta-tag", "v8.3.2-beta.4", "--target", "deadbeef", "--dir", str(d), "--marker", str(marker)])
                    self.assertFalse(marker.exists())
                    # Workflow failure cleanup step runs immediately after refused publish: must delete nothing.
                    hr.main(["cleanup", "--beta-tag", "v8.3.2-beta.4", "--marker", str(marker)])
                self.assertFalse(any("DELETE" in c for c in calls))

    def test_cleanup_by_marker_deletes_only_recorded_release_id(self):
        calls = []
        with tempfile.TemporaryDirectory() as tmp:
            marker = pathlib.Path(tmp) / "draft-marker.json"
            hr.write_marker(marker, 99, "headset-alpha-8.3.2-beta.4")

            def fake_gh(*args):
                calls.append(args)
                if args[:2] == ("api", "repos/RamazanKara/nightjar/releases?per_page=100"):
                    return json.dumps([
                        {"id": 99, "tag_name": "headset-alpha-8.3.2-beta.4", "draft": True},
                        {"id": 100, "tag_name": "headset-alpha-8.3.2-beta.4", "draft": True},
                    ])
                if args[:2] == ("api", "repos/RamazanKara/nightjar/git/matching-refs/tags/headset-alpha-8.3.2-beta.4"):
                    return "[]"
                return ""

            with patch.object(hr, "gh", side_effect=fake_gh):
                hr.main(["cleanup", "--beta-tag", "v8.3.2-beta.4", "--marker", str(marker)])
            self.assertIn(("api", "-X", "DELETE", "repos/RamazanKara/nightjar/releases/99"), calls)
            self.assertNotIn(("api", "-X", "DELETE", "repos/RamazanKara/nightjar/releases/100"), calls)
            self.assertFalse(marker.exists())

    def test_verify_uploaded_fails_closed_when_digest_is_missing(self):
        with patch.object(hr, "find_releases_for_tag", return_value=[{
            "id": 77,
            "tag_name": "headset-alpha-8.3.2-beta.4",
            "draft": True,
            "assets": [
                {"name": "nightjar-headset-alpha-8.3.2-beta.4.apk", "state": "uploaded", "digest": None},
            ],
        }]):
            with self.assertRaisesRegex(RuntimeError, "digest mismatch or missing"):
                hr.verify_uploaded("headset-alpha-8.3.2-beta.4", {"nightjar-headset-alpha-8.3.2-beta.4.apk": "deadbeef"})

    def test_headset_workflow_is_manual_isolated_and_release_yml_has_no_headset(self):
        client_root = pathlib.Path(__file__).resolve().parents[1]
        headset_wf = yaml.safe_load((client_root / ".github" / "workflows" / "headset.yml").read_text(encoding="utf-8"))
        triggers = headset_wf.get("on", headset_wf.get(True))
        self.assertEqual(list(triggers.keys()), ["workflow_dispatch"])

        steps = headset_wf["jobs"]["headset-alpha"]["steps"]
        secret_steps = [
            step.get("name", "<unnamed>")
            for step in steps
            if "secrets." in json.dumps(step)
        ]
        self.assertEqual(secret_steps, ["Sign the verified headset alpha APK"])
        publish_step = next(s for s in steps if s.get("id") == "publish")
        cleanup_step = next(s for s in steps if s.get("name") == "Clean up half-made draft release on failure")
        self.assertIn("--marker", publish_step["run"])
        self.assertIn("--marker", cleanup_step["run"])

        # Ordinary release.yml must have zero headset references.
        release_text = (client_root / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
        self.assertNotIn("headset", release_text.lower())

    def test_headset_doc_uses_app_help_path_and_no_experimental(self):
        doc = (pathlib.Path(__file__).resolve().parents[1] / "docs" / "headset.md").read_text(encoding="utf-8")
        self.assertNotIn("Settings → Help →", doc)
        self.assertIn("Settings → App → Help → Share problem report", doc)
        self.assertIn("Settings → App → Help → Headset XR Probe", doc)
        self.assertNotIn("experimental", doc.lower())


if __name__ == "__main__":
    unittest.main()
