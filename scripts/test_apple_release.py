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
        self.assertNotIn("follows", apple.with_text(body, "8.3.1-rc.4", ["mac", "ios", "tvos"]))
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
    def plan(self, *assets, tested="", tag="v8.0.3", results=("passed", "passed"), wait=False, draft=False, body="", busy=None):
        found = dict(tagName=tag, isDraft=draft, body=body, assets=[name if isinstance(name, dict) else dict(name=name) for name in assets])
        with tempfile.TemporaryDirectory() as folder, \
             mock.patch.object(apple, "release", return_value=found), \
             mock.patch.object(apple, "tests", **(dict(side_effect=results) if isinstance(results, type) else dict(return_value=dict(zip(apple.WORKFLOWS, results))))) as tests, \
             mock.patch.object(apple, "release_at_work", return_value=busy), \
             mock.patch.dict(os.environ, GITHUB_OUTPUT=f"{folder}/out"), contextlib.redirect_stdout(io.StringIO()):
            apple.plan(types.SimpleNamespace(tag="", wait_for_tests=wait, tested=tested))
            self.tested = tests.call_args
            return dict(line.split("=", 1) for line in Path(folder, "out").read_text().splitlines())

    def test_only_what_the_release_lacks_is_built(self):
        self.assertEqual(self.plan(DMG), dict(tag="v8.0.3", version="8.0.3", mac="false", ios="true", tvos="true",
                                             repair="false", replace="true", cask="true"))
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
            result = self.plan(tag="v8.0.3-rc.4", results=results, wait=True)
            self.assertEqual([result[job] for job in ("mac", "ios", "tvos", "replace")], ["false"] * 4)
        # Whoever starts it by hand is told.
        with self.assertRaisesRegex(SystemExit, "did not pass"):
            self.plan(tag="v8.0.3-rc.4", results=("failed", "passed"))

    def test_a_candidate_waits_for_a_full_release_at_work(self):
        busy = self.plan(tag="v8.0.4-rc.4", wait=True, busy="https://example.org/release")
        self.assertEqual([busy[job] for job in ("mac", "ios", "tvos", "replace")], ["false"] * 4)
        with self.assertRaisesRegex(SystemExit, "needs the Macs first"):
            self.plan(tag="v8.0.4-rc.4", busy="https://example.org/release")
        free = self.plan(tag="v8.0.4-rc.4", wait=True)
        self.assertEqual([free[job] for job in ("mac", "ios", "tvos", "replace")], ["true"] * 4)
        # No other run ever holds up a full release.
        self.assertEqual(self.plan(wait=True, busy="https://example.org/release")["mac"], "true")

    def test_a_run_takes_macs_from_candidates_only_when_it_replaces_them(self):
        self.assertEqual(self.plan(DMG, IPA, TV)["replace"], "false")
        # A release has deleted its candidates, so their builds end while its own tests still run.
        self.assertEqual(self.plan(results=("waiting", "passed"), wait=True)["replace"], "true")
        self.assertEqual(self.plan(tag="v8.0.3-rc.4", results=("waiting", "passed"), wait=True)["replace"], "false")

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
    """The full release 8.3.0 is out; 8.3.1 is the next one."""

    def setUp(self):
        self.calls, self.runs, self.jobs, self.releases = [], {}, {}, []
        patches = (mock.patch.object(apple, "gh", side_effect=self.gh),
                   mock.patch.dict(os.environ, GITHUB_REPOSITORY="RamazanKara/nightjar"),
                   contextlib.redirect_stdout(io.StringIO()))
        for patch in patches:
            patch.__enter__()
            self.addCleanup(patch.__exit__, None, None, None)

    def gh(self, *args):
        path = args[1].removeprefix("repos/RamazanKara/nightjar/")
        if args[0] == "api" and "/runs?" in path:
            return json.dumps(dict(workflow_runs=self.runs.get(path.split("/")[2], [])))
        if args[0] == "api" and "/jobs?" in path:
            return json.dumps(dict(jobs=[dict(name=name, status=status) for name, status in self.jobs[int(path.split("/")[2])].items()]))
        if args[0] == "api" and path.startswith("releases?"):
            return json.dumps(self.releases)
        self.calls.append(args)
        return ""

    def at_work(self, number, title, workflow="release-apple.yml", status="in_progress", **jobs):
        self.runs.setdefault(workflow, []).append(dict(id=number, display_title=title, status=status, html_url=f"run {number}"))
        self.jobs[number] = dict(plan="completed", **jobs)

    def cancelled(self, tag, builds="true"):
        self.calls.clear()
        apple.replace(types.SimpleNamespace(tag=tag, builds=builds))
        self.assertTrue(all(call[:3] == ("api", "-X", "POST") and call[3].endswith("/cancel") for call in self.calls))
        return [int(call[3].split("/")[-2]) for call in self.calls]

    def test_newer_versions_come_later(self):
        tags = ["v8.3.0", "v8.3.1-rc.2", "v8.3.1-rc.10", "v8.3.1", "v8.10.0-rc.1"]
        self.assertEqual(sorted(reversed(tags), key=apple.key), tags)

    def test_a_newer_candidate_replaces_an_older_build(self):
        self.at_work(1, "Apple packages for v8.3.1-rc.9", mac="in_progress", ios="completed", tvos="queued")
        self.at_work(2, "Apple packages for v8.3.1-rc.8", status="pending")
        self.at_work(3, "Apple packages for v8.3.1-rc.10", mac="queued")
        self.at_work(4, "Apple packages for v8.3.1-rc.11", mac="queued")
        self.at_work(5, "Apple packages for v8.3.0", mac="in_progress")
        self.at_work(6, "Apple packages for the latest release", mac="in_progress")
        self.at_work(7, "Apple packages after the Mac tests of 0123456789", mac="in_progress")
        self.at_work(8, "Build the Apple packages of main", mac="in_progress")
        self.at_work(9, "Apple packages for v8.3.1-rc.7", status="completed", mac="completed")
        self.assertEqual(self.cancelled("v8.3.1-rc.10"), [1, 2])

    def test_a_run_that_publishes_ends_in_order(self):
        self.at_work(1, "Apple packages for v8.3.1-rc.9", mac="completed", ios="completed", tvos="completed", publish="in_progress")
        self.at_work(2, "Apple packages for v8.3.1-rc.8", mac="completed", ios="completed", tvos="completed", publish="queued")
        self.assertEqual(self.cancelled("v8.3.1-rc.10"), [])
        self.assertEqual(self.cancelled("v8.3.1"), [])

    def test_a_full_release_takes_the_macs_from_every_candidate_once_it_builds(self):
        self.at_work(1, "Apple packages for v8.3.1-rc.9", mac="in_progress")
        self.at_work(2, "Apple packages for v8.3.2-rc.1", mac="in_progress")
        self.assertEqual(self.cancelled("v8.3.1"), [1, 2])
        self.assertEqual(self.cancelled("v8.3.1", builds="false"), [1])

    def test_a_run_that_ended_meanwhile_does_not_stop_the_others(self):
        self.at_work(1, "Apple packages for v8.3.1-rc.8", mac="queued")
        self.at_work(2, "Apple packages for v8.3.1-rc.9", mac="queued")
        ended, answer = [], self.gh

        def gh(*args):
            if args[1] == "-X" and not ended:
                ended.append(args)
                raise subprocess.CalledProcessError(1, args, stderr="Cannot cancel a workflow run that is completed")
            return answer(*args)

        with mock.patch.object(apple, "gh", side_effect=gh):
            self.assertEqual(self.cancelled("v8.3.1-rc.10"), [2])

    def test_a_full_release_is_at_work_while_it_needs_a_mac(self):
        self.at_work(1, "Apple packages for v8.3.1-rc.9", mac="in_progress")
        self.at_work(2, "Build the Apple packages of main", mac="in_progress")
        self.at_work(3, "Retry v8.3.1-rc.9", "retry-apple-runner.yml")
        # The run that starts a candidate is still going by then, and the one of a Mac test needs no Mac itself.
        self.at_work(4, "Apple packages after the Mac tests of 0123456789", mac="completed", ios="completed", candidate="in_progress")
        self.assertIsNone(apple.release_at_work())
        self.at_work(5, "Apple packages for v8.3.0", mac="completed", ios="queued")
        self.assertEqual(apple.release_at_work(), "run 5")

    def test_a_full_release_that_gets_another_try_is_at_work(self):
        for title in ("Retry v8.3.0", "Retry the latest release"):
            self.runs.clear()
            self.at_work(1, title, "retry-apple-runner.yml")
            self.assertEqual(apple.release_at_work(), "run 1", title)

    def started(self, *releases):
        self.calls.clear()
        self.releases = [dict(tag_name=tag, draft=tag.startswith("draft"), body=body, assets=[
            dict(name=name, state="uploaded") for name in assets]) for tag, assets, body in releases]
        apple.candidate(None)
        return [call for call in self.calls]

    def test_the_newest_candidate_gets_a_run_while_it_lacks_a_package(self):
        version = "8.3.1-rc.10"
        names = [name for name, _ in apple.packages(version).values()]
        full, older = ("v8.3.0", [], None), ("v8.3.1-rc.9", [], None)
        start = [("workflow", "run", "release-apple.yml", "--ref", "main", "-f", "tag=v8.3.1-rc.10", "-f", "wait_for_tests=true")]
        self.assertEqual(self.started(older, ("v8.3.1-rc.10", [], None), full), start)
        self.assertEqual(self.started(older, ("v8.3.1-rc.10", names[:2], None), full), start)
        done = apple.with_text("Notes", version, ["mac", "ios", "tvos"])
        self.assertEqual(self.started(older, ("v8.3.1-rc.10", names, done), full), [])
        # Its packages are there, but not the text that names them.
        self.assertEqual(self.started(("v8.3.1-rc.10", names, apple.with_text("Notes", version, [])), full), start)

    def test_a_candidate_that_a_full_release_replaced_gets_none(self):
        self.assertEqual(self.started(("v8.3.0-rc.7", [], None), ("v8.3.0", [], None)), [])
        self.assertEqual(self.started(), [])

    def test_a_candidate_that_is_gone_ends_quietly(self):
        gone = subprocess.CalledProcessError(1, ["gh"], stderr="release not found")
        with mock.patch.object(apple, "gh", side_effect=gone), tempfile.TemporaryDirectory() as folder, \
             mock.patch.dict(os.environ, GITHUB_OUTPUT=f"{folder}/out"):
            apple.publish(types.SimpleNamespace(tag="v8.3.0-rc.7", dir=Path(folder)))
            apple.plan(types.SimpleNamespace(tag="v8.3.0-rc.7", wait_for_tests=True, tested=""))
            self.assertIn("tag=\nversion=\nmac=false\nios=false\ntvos=false\n", Path(folder, "out").read_text())
            with self.assertRaises(subprocess.CalledProcessError):
                apple.publish(types.SimpleNamespace(tag="v8.3.0", dir=Path(folder)))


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
