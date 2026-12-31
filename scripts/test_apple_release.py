#!/usr/bin/env python3
"""Tests for the Apple packages that follow a release."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import types
import unittest
from unittest import mock

import apple_release as apple

VERSION = "8.0.3"
DMG, IPA, TV = (name for name, _ in apple.packages(VERSION).values())
SUMS = "SHA256SUMS-8.0.3-apple.txt"


def run(sha, conclusion="success", status="completed"):
    return dict(head_sha=sha, status=status, conclusion=conclusion, html_url="https://example.org")


class TextTest(unittest.TestCase):
    def test_a_new_release_says_that_the_apple_packages_follow(self):
        body = apple.with_text("Notes\n\n---\nHashes.\n", VERSION, [])
        self.assertTrue(body.startswith("Notes\n\n---\nHashes.\n\n<!-- apple -->\n**Mac, iPhone/iPad and Apple TV:**"))
        self.assertNotIn(SUMS, body)

    def test_each_package_replaces_only_its_own_part(self):
        body = apple.with_text("Notes", VERSION, []) + "Added by hand.\n"
        body = apple.with_text(body, VERSION, ["ios"])
        self.assertIn("iOS/iPadOS .ipa: ad-hoc signature, not notarized. SHA-256 hashes are in " + SUMS, body)
        self.assertIn("**Mac and Apple TV:**", body)
        body = apple.with_text(body, VERSION, ["mac", "ios", "tvos"])
        self.assertNotIn("follows", body)
        self.assertEqual((body.count(apple.BEGIN), body.count(apple.END)), (1, 1))
        self.assertTrue(body.startswith("Notes\n"))
        self.assertTrue(body.endswith("Added by hand.\n"))


    def test_a_candidates_text_promises_no_package_that_a_newer_one_replaces(self):
        body = apple.with_text("Notes", "8.3.1-rc.4", [])
        self.assertIn("the 8.3.1-rc.4 download follows here once its tests have passed, unless a newer beta comes first.", body)
        # plan compares this text with what published releases say.
        self.assertIn("follows here as soon as it is built and tested.", apple.with_text("Notes", VERSION, []))


class VerdictTest(unittest.TestCase):
    """r: the release, o: older with the same Mac files, x: too old, n: newer."""

    def verdict(self, *runs):
        with contextlib.redirect_stdout(io.StringIO()):
            return apple.verdict(iter(runs), dict(r="same", o="older", x="outdated", n=None).get)

    def test_a_run_of_the_released_code_decides(self):
        self.assertEqual(self.verdict(run("n", "failure"), run("r"), run("o", "failure")), "passed")
        self.assertEqual(self.verdict(run("n"), run("r", "failure"), run("o")), "failed")
        self.assertEqual(self.verdict(run("r", None, "in_progress"), run("o")), "waiting")
        # One that passed stays valid when a later run of the same code is cancelled.
        self.assertEqual(self.verdict(run("r", "cancelled"), run("r"), run("o")), "passed")
        self.assertEqual(self.verdict(run("n"), run("r", "cancelled"), run("o")), "failed")

    def test_older_code_answers_only_while_no_mac_file_changed(self):
        self.assertEqual(self.verdict(run("n"), run("o"), run("x", "failure")), "passed")
        self.assertEqual(self.verdict(run("o", "failure"), run("o")), "failed")
        self.assertEqual(self.verdict(run("n"), run("x")), "failed")
        self.assertEqual(self.verdict(), "failed")


class PlanTest(unittest.TestCase):
    def plan(self, *assets, tested="", tag="v8.0.3", results=("passed", "passed"), wait=False, draft=False, body="", tried=None):
        found = dict(tagName=tag, isDraft=draft, body=body, assets=[name if isinstance(name, dict) else dict(name=name) for name in assets])
        with tempfile.TemporaryDirectory() as folder, \
             mock.patch.object(apple, "release", return_value=found), \
             mock.patch.object(apple, "tests", **(dict(side_effect=results) if isinstance(results, type) else dict(return_value=dict(zip(apple.WORKFLOWS, results))))) as tests, \
             mock.patch.object(apple, "tried", return_value=tried), \
             mock.patch.dict(os.environ, GITHUB_OUTPUT=f"{folder}/out"), contextlib.redirect_stdout(io.StringIO()):
            apple.plan(types.SimpleNamespace(tag="", wait_for_tests=wait, tested=tested))
            self.tested = tests.call_args
            return dict(line.split("=", 1) for line in Path(folder, "out").read_text().splitlines())

    def test_only_what_the_release_lacks_is_built(self):
        self.assertEqual(self.plan(DMG), dict(tag="v8.0.3", version="8.0.3", mac="false", ios="true", tvos="true",
                                             repair="false", cask="true"))
        self.assertEqual(self.tested.args, ("v8.0.3", False, ""))
        full = self.plan(DMG, IPA, TV)
        self.assertEqual((full["mac"], full["cask"], self.tested), ("false", "true", None))

    def test_a_mac_run_of_other_code_builds_nothing(self):
        result = self.plan(DMG, tested="newer", results=apple.Untested)
        self.assertEqual((result["ios"], result["tvos"], result["repair"]), ("false", "false", "false"))

    def test_an_upload_that_broke_off_counts_as_missing(self):
        self.assertEqual(self.plan(dict(name=DMG, state="starter"), IPA, TV)["mac"], "true")

    def test_a_publish_that_broke_off_is_repeated(self):
        done = apple.with_text("Notes", VERSION, ["mac", "ios"]).replace("\n", "\r\n")
        self.assertEqual(self.plan(DMG, IPA, body=done)["repair"], "false")
        self.assertEqual(self.plan(DMG, IPA, TV, body=done)["repair"], "true")
        self.assertEqual(self.plan(body=apple.with_text("Notes", VERSION, []))["repair"], "false")
        # A release from before this workflow keeps its text.
        self.assertEqual(self.plan(DMG, IPA, TV, body="Notes")["repair"], "false")

    def test_candidates_and_drafts_never_reach_homebrew(self):
        self.assertEqual(self.plan(tag="v8.0.3-rc.4")["cask"], "false")
        self.assertEqual(self.tested.args, ("v8.0.3-rc.4", True, ""))
        self.assertEqual(self.plan(draft=True)["cask"], "false")

    def test_nothing_is_built_before_the_mac_tests_passed(self):
        with self.assertRaisesRegex(SystemExit, "iPhone, iPad and Apple TV did not pass"):
            self.plan(results=("waiting", "failed"), wait=True)
        with self.assertRaisesRegex(SystemExit, "have not finished"):
            self.plan(results=("passed", "waiting"))
        self.assertEqual(self.plan(results=("passed", "waiting"), wait=True)["ios"], "false")

    def test_failed_tests_leave_a_candidate_without_packages_and_nothing_red(self):
        for results in (("failed", "passed"), ("waiting", "failed")):
            self.assertEqual(self.plan(tag="v8.0.3-rc.4", results=results, wait=True)["mac"], "false")
        # Whoever starts it by hand is told.
        with self.assertRaisesRegex(SystemExit, "did not pass"):
            self.plan(tag="v8.0.3-rc.4", results=("failed", "passed"))

    def test_a_candidate_gets_one_try_without_a_person(self):
        self.assertEqual(self.plan(tag="v8.0.3-rc.4", wait=True)["mac"], "true")
        self.assertEqual(self.plan(tag="v8.0.3-rc.4", wait=True, tried="https://example.org/run")["mac"], "false")
        self.assertEqual(self.plan(tag="v8.0.3-rc.4", tried="https://example.org/run")["mac"], "true")
        self.assertEqual(self.plan(wait=True, tried="https://example.org/run")["mac"], "true")

    def test_a_foreign_tag_is_refused(self):
        with self.assertRaisesRegex(SystemExit, "no release tag"):
            self.plan(tag="nightly")


class PublishTest(unittest.TestCase):
    def publish(self, built, assets=(), prerelease=False):
        """The gh commands, the checksum file and the release text that publishing `built` leaves."""
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(folder)
            for name in built:
                (folder / name).write_text(name)
            found = dict(isPrerelease=prerelease, body=apple.with_text("Notes", VERSION, []),
                         assets=[dict(name=name, digest=digest, state="uploaded" if digest != "broken" else "starter") for name, digest in assets])
            with mock.patch.object(apple, "release", return_value=found), mock.patch.object(apple, "gh") as gh:
                apple.publish(types.SimpleNamespace(tag="v8.0.3", dir=folder))
            calls = [[arg.removeprefix(f"{folder}{os.sep}") for arg in call.args] for call in gh.call_args_list]
            return calls, (folder / SUMS).read_text(), (folder / "body.md").read_text()

    def test_what_was_built_is_published_with_its_checksums(self):
        calls, sums, body = self.publish([IPA, apple.IOS_SOURCE])
        self.assertEqual(calls, [
            ["release", "upload", "v8.0.3", IPA],
            ["release", "upload", "v8.0.3", "--clobber", SUMS, apple.IOS_SOURCE],
            ["release", "edit", "v8.0.3", "--notes-file", "body.md"],
        ])
        self.assertRegex(sums, rf"^[0-9a-f]{{64}}  {IPA}\n$")
        self.assertIn("**Mac and Apple TV:**", body)

    def test_a_published_package_is_never_replaced(self):
        calls, sums, body = self.publish([DMG, IPA], [(DMG, "sha256:" + "a" * 64)])
        self.assertEqual(calls[0], ["release", "upload", "v8.0.3", IPA])
        self.assertNotIn("--clobber", calls[0])
        self.assertIn(f"{'a' * 64}  {DMG}\n", sums)
        self.assertIn("**Apple TV:**", body)
        # Everything but the packages again, after a publish that broke off.
        calls, sums, body = self.publish([IPA, apple.IOS_SOURCE], [(DMG, "sha256:" + "a" * 64), (IPA, "sha256:" + "b" * 64)])
        self.assertEqual([call[3] for call in calls], ["--clobber", "--notes-file"])
        self.assertIn(f"{'b' * 64}  {IPA}\n", sums)
        self.assertIn("**Apple TV:**", body)
        with self.assertRaisesRegex(SystemExit, "no Apple package to publish"):
            self.publish([])
        with self.assertRaisesRegex(SystemExit, "no SHA-256"):
            self.publish([IPA], [(DMG, None)])

    def test_an_upload_that_broke_off_is_replaced(self):
        calls, _, _ = self.publish([DMG], [(DMG, "broken")])
        self.assertEqual(calls[0], ["release", "delete-asset", "v8.0.3", DMG, "--yes"])
        self.assertEqual(calls[1], ["release", "upload", "v8.0.3", DMG])

    def test_a_candidate_leaves_the_altstore_source_alone(self):
        calls, _, _ = self.publish([IPA, apple.IOS_SOURCE], prerelease=True)
        self.assertEqual(calls[1], ["release", "upload", "v8.0.3", "--clobber", SUMS])

    def test_publish_rejects_foreign_tags_and_normalizes_uppercase_digests(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(SystemExit, "no release tag"):
                apple.publish(types.SimpleNamespace(tag="8.0.3", dir=Path(folder)))
        calls, sums, _ = self.publish([IPA], [(DMG, "sha256:" + "A" * 64)])
        self.assertEqual(calls[0], ["release", "upload", "v8.0.3", IPA])
        self.assertIn(f"{'a' * 64}  {DMG}\n", sums)


class CandidateTest(unittest.TestCase):
    TAG = "v8.3.1-rc.4"

    def tried(self, title=f"Apple packages for {TAG}", number=2, attempt=1, conclusion="failure", mac="failure"):
        def api(path):
            if path.endswith("/runs/2/jobs?per_page=100"):
                return dict(jobs=[dict(name="plan", conclusion="success"), dict(name="mac", conclusion=mac)])
            self.assertIn("/workflows/release-apple.yml/runs?", path)
            return dict(workflow_runs=[dict(id=number, display_title=title, run_attempt=attempt, conclusion=conclusion, html_url="page")])

        with mock.patch.object(apple, "api", side_effect=api), \
             mock.patch.dict(os.environ, GITHUB_REPOSITORY="RamazanKara/nightjar", GITHUB_RUN_ID="1"):
            return apple.tried(self.TAG)

    def test_only_a_run_that_needed_a_mac_was_a_try(self):
        self.assertEqual(self.tried(), "page")
        self.assertEqual(self.tried(conclusion="cancelled", mac="cancelled"), "page")
        # retry-apple-runner.yml has just started it again.
        self.assertEqual(self.tried(attempt=2, conclusion=None, mac=None), "page")
        self.assertIsNone(self.tried(mac="skipped"))
        self.assertIsNone(self.tried(conclusion="success"))
        self.assertIsNone(self.tried(conclusion=None, mac=None))
        self.assertIsNone(self.tried(title="Apple packages for v8.3.1-rc.40"))
        self.assertIsNone(self.tried(number=1))

    def main(self, tag, answer, failing="release not found"):
        """Publishes with a release that disappears after `answer`."""
        def gh(*args):
            if args[:2] == ("release", "view") and answer:
                return answer.pop()
            raise subprocess.CalledProcessError(1, ["gh", *args], stderr=failing)

        with tempfile.TemporaryDirectory() as folder, mock.patch.object(apple, "gh", side_effect=gh), \
             mock.patch("sys.argv", ["", "publish", "--tag", tag, "--dir", folder]), \
             contextlib.redirect_stdout(io.StringIO()) as out:
            Path(folder, apple.packages(tag[1:])["mac"][0]).write_text("image")
            apple.main()
            return out.getvalue()

    def test_a_candidate_that_a_full_release_deleted_ends_quietly(self):
        there = json.dumps(dict(tagName=self.TAG, isPrerelease=True, body="Notes", assets=[]))
        self.assertIn("is gone", self.main(self.TAG, []))
        self.assertIn("is gone", self.main(self.TAG, [there]))
        for tag, answer, failing in (("v8.3.1", [], "release not found"), (self.TAG, [], "HTTP 502"), (self.TAG, [there, there], "HTTP 502")):
            with self.assertRaises(subprocess.CalledProcessError):
                self.main(tag, answer, failing)


class TestedCommitTest(unittest.TestCase):
    """main: 1 (older code), 2 (the release), 3 (only docs outside client/), 4 (newer code)."""

    TREES = {"1": "old", "2": "T", "3": "T", "4": "new"}

    def check(self, tag="v8.0.3", rc=False, tree="T", runs=(), tested="", files=()):
        self.asked = []

        def gh(*args):
            path = args[1]
            self.asked.append(path)
            if path == "graphql":
                values = dict(arg.split("=", 1) for arg in args[3::2])
                if "sha" in values:
                    return json.dumps(dict(data=dict(repository=dict(object=dict(file=dict(oid=self.TREES[values["sha"]]))))))
                nodes = [dict(oid=sha, file=dict(oid=self.TREES[sha])) for sha in ("42" if "after" not in values else "1")]
                history = dict(nodes=nodes, pageInfo=dict(hasNextPage="after" not in values, endCursor="next"))
                return json.dumps(dict(data=dict(repository=dict(ref=dict(target=dict(history=history))))))
            if "/compare/" in path:
                base, _, head = path.rsplit("/", 1)[1].partition("...")
                return json.dumps(dict(status="identical" if base == head else "ahead" if base < head else "behind",
                                       files=[dict(filename=name) for name in files]))
            if "/runs?" in path:
                page = int(path.rsplit("=", 1)[1])
                return json.dumps(dict(workflow_runs=list(runs)[(page - 1) * 100:page * 100]))
            commit = "RC" if rc and "commits/v" in path else tree
            return json.dumps(dict(commit=dict(tree=dict(sha=commit)), parents=[dict(sha="parent")]))

        with mock.patch.object(apple, "gh", side_effect=gh), contextlib.redirect_stdout(io.StringIO()), \
             mock.patch.dict(os.environ, GITHUB_REPOSITORY="RamazanKara/nightjar"):
            results = set(apple.tests(tag, rc, tested).values())
        self.assertEqual(len(results), 1)
        return results.pop()

    def test_the_run_on_the_released_code_decides(self):
        self.assertEqual(self.check(runs=[run("4", "failure"), run("2"), run("1", "failure")]), "passed")
        self.assertEqual(self.check(runs=[run("4"), run("2", "cancelled"), run("1")]), "failed")
        # No run of its own: right only when the push had no Mac files.
        self.assertEqual(self.check(runs=[run("4"), run("1")], files=["client/app/src/main/java/App.java", "rust/host/src/cli.rs"]), "passed")
        self.assertEqual(self.check(runs=[run("4"), run("1")], files=["client/app/build.gradle"]), "failed")

    def test_only_a_run_of_the_released_code_starts_something(self):
        for tested in "123":
            self.assertEqual(self.check(runs=[run("2")], tested=tested), "passed")
        with self.assertRaises(apple.Untested):
            self.check(runs=[run("2")], tested="4")
        with self.assertRaises(apple.Untested):
            self.check(tree="other", tested="4")

    def test_a_push_that_ends_with_a_commit_outside_the_client_counts(self):
        self.assertEqual(self.check(runs=[run("3", "failure"), run("1")]), "failed")
        self.assertEqual(self.check(runs=[run("3", None, "in_progress"), run("1")]), "waiting")

    def test_a_release_that_waited_behind_many_commits_and_runs_is_found(self):
        self.assertEqual(self.check(tree="old", runs=[run("4", "failure")] * 230 + [run("1")]), "passed")

    def test_a_candidate_is_judged_by_the_commit_below_its_own(self):
        self.assertEqual(self.check("v8.0.3-rc.4", True, runs=[run("2")]), "passed")
        self.assertIn("repos/RamazanKara/nightjar/commits/parent", self.asked)
        with self.assertRaisesRegex(SystemExit, "no commit on"):
            self.check(tree="other")


if __name__ == "__main__":
    unittest.main()
