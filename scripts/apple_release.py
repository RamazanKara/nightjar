#!/usr/bin/env python3
"""The Mac, iPhone and Apple TV packages follow a release: what release-apple.yml decides and writes.

    plan --tag vX.Y.Z [--wait-for-tests] [--tested SHA]
                                           what the release still lacks, and whether its Mac tests passed
    publish --tag vX.Y.Z --dir <folder>    uploads the built packages, their checksums and the release text
    body --version X.Y.Z --body <file>     adds "they follow" to a new release's text (release.yml)
    replace --tag vX.Y.Z [--builds true]   cancels the builds of candidates that this release or candidate replaces
    candidate                              starts release-apple.yml for the newest candidate if it lacks something

`plan` without a tag takes the latest release. A release candidate gives way to a full release that is still at work
on the Macs; that release's run ends with `candidate`, which starts it again. The tests ran in the Rubylight repository, where Nightjar is
developed: a tag's commit has the same files there as the commit it was mirrored from. A package that a
published release already has is never replaced.
"""
import argparse
import functools
import hashlib
import json
import math
import os
import re
import subprocess
import sys
from pathlib import Path

SOURCE = "RamazanKara/Rubylight"
WORKFLOWS = {"nightjar-macos.yml": "Mac", "nightjar-ios.yml": "iPhone, iPad and Apple TV"}
# The code of the Apple apps and their version. nightjar-macos.yml and nightjar-ios.yml run for a few shared
# Android files as well, but a release that changes only its Android app gets no Mac run.
MAC_FILES = ("client/protocol/", "client/scripts/", "client/app/build.gradle")
TAG = re.compile(r"v([0-9]+\.[0-9]+\.[0-9]+)(-rc\.[0-9]+)?")
# The run names of release-apple.yml and retry-apple-runner.yml begin like this and end with the tag they were given.
# A candidate's run always has one.
RUNS = {"release-apple.yml": "Apple packages", "retry-apple-runner.yml": "Retry"}
BEGIN, END = "<!-- apple -->", "<!-- /apple -->"
# Published with every stable release, so that AltStore's address keeps answering; only this one is replaced.
IOS_SOURCE = "nightjar-source.json"


def packages(version):
    """File name and what the release text calls it, by the job that builds it."""
    return {
        "mac": (f"nightjar-desktop-{version}-macos-universal.dmg", "macOS universal .dmg"),
        "ios": (f"nightjar-ios-{version}-arm64.ipa", "iOS/iPadOS .ipa"),
        "tvos": (f"nightjar-tvos-{version}-arm64.ipa", "Apple TV .ipa"),
    }


def sums_name(version):
    return f"SHA256SUMS-{version}-apple.txt"


def key(tag):
    """A tag's version for comparing: a candidate comes before its release."""
    match = TAG.fullmatch(tag)
    return (*map(int, match[1].split(".")), int(match[2].rpartition(".")[2]) if match[2] else math.inf)


def gh(*args):
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def api(path):
    return json.loads(gh("api", path))


def own(path):
    return api(f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}")


def text(version, present):
    """The release text's paragraph about the Apple packages, given the jobs whose package is there."""
    names = [label for job, (_, label) in packages(version).items() if job in present]
    parts = []
    if names:
        parts.append(f"{', '.join(names)}: ad-hoc signature, not notarized. "
                     f"SHA-256 hashes are in {sums_name(version)}.")
    waiting = [label for job, label in (("mac", "Mac"), ("ios", "iPhone/iPad"), ("tvos", "Apple TV"))
               if job not in present]
    if waiting:
        listed = waiting[0] if len(waiting) == 1 else f"{', '.join(waiting[:-1])} and {waiting[-1]}"
        when = "once its tests have passed, unless a newer beta comes first" if "-" in version else "as soon as it is built and tested"
        parts.append(f"**{listed}:** the {version} download follows here {when}.")
    return f"{BEGIN}\n" + "\n\n".join(parts) + f"\n{END}"


def with_text(body, version, present):
    """`body` with its Apple paragraph replaced, or added at the end when it has none."""
    block = text(version, present)
    start, end = body.find(BEGIN), body.find(END)
    if 0 <= start < end:
        return body[:start] + block + body[end + len(END):]
    return f"{body.rstrip()}\n\n{block}\n"


def verdict(runs, relation):
    """passed, waiting or failed, from a workflow's push runs on main, newest first.

    `relation` names what a run tested. Any run of the released code that passed is enough. Without one, the
    newest run of older code counts, if no Mac file changed since: GitHub starts none for such a push. A
    cancelled run tested nothing, and newer code never answers for it.
    """
    same = []
    for run in runs:
        found = relation(run["head_sha"])
        if found == "same":
            same.append(run)
        elif found:
            if not same and found == "older":
                same = [run]
            break
    for run in same:
        print(f"{run['html_url']}: {run['conclusion'] or run['status']}")
    if any(run["conclusion"] == "success" for run in same):
        return "passed"
    return "waiting" if any(run["status"] != "completed" for run in same) else "failed"


def query(fields, parameters="", **values):
    """A GraphQL question about the Rubylight repository."""
    owner, name = SOURCE.split("/")
    text = f"query{f'({parameters})' if parameters else ''} {{ repository(owner: \"{owner}\", name: \"{name}\") {{ {fields} }} }}"
    values = [arg for key, value in values.items() for arg in ("-f", f"{key}={value}")]
    return json.loads(gh("api", "graphql", "-f", f"query={text}", *values))["data"]["repository"]


def client_commits(pages=20):
    """main's commits that touched client/, newest first, each with the folder's tree."""
    after = {}
    for _ in range(pages):
        history = query('ref(qualifiedName: "refs/heads/main") { target { ... on Commit { '
                        'history(first: 100, path: "client", after: $after) { pageInfo { hasNextPage endCursor } '
                        'nodes { oid file(path: "client") { oid } } } } } }', "$after: String", **after)["ref"]["target"]["history"]
        yield from history["nodes"]
        if not history["pageInfo"]["hasNextPage"]:
            return
        after = dict(after=history["pageInfo"]["endCursor"])


def push_runs(workflow, pages=10):
    for page in range(1, pages + 1):
        runs = api(f"repos/{SOURCE}/actions/workflows/{workflow}/runs?branch=main&event=push&per_page=100&page={page}")["workflow_runs"]
        yield from runs
        if len(runs) < 100:
            return


class Untested(Exception):
    """The Mac run that started this did not test the release."""


def tests(tag, rc, tested=""):
    commit = own(f"commits/{tag}")
    if rc:  # Its tag is one commit on top of main that only sets the version.
        commit = own(f"commits/{commit['parents'][0]['sha']}")
    tree = commit["commit"]["tree"]["sha"]
    origin = next((c["oid"] for c in client_commits() if c["file"] and c["file"]["oid"] == tree), None)
    if not origin:
        raise Untested if tested else SystemExit(f"::error::no commit on {SOURCE}'s main has the files of {tag}")

    @functools.cache
    def relation(sha):
        """What a run on `sha` says about the release: it tested the same code, `older` code with the same Mac files,
        code that is too old (`outdated`), or newer code (None)."""
        found = query("object(oid: $sha) { ... on Commit { file(path: \"client\") { oid } } }", "$sha: GitObjectID!", sha=sha)
        if found["object"]["file"]["oid"] == tree:
            return "same"
        difference = api(f"repos/{SOURCE}/compare/{sha}...{origin}")
        if difference["status"] not in ("ahead", "identical"):
            return None
        files = [file["filename"] for file in difference["files"]]
        return "outdated" if len(files) >= 300 or any(name.startswith(MAC_FILES) for name in files) else "older"

    if tested and relation(tested) is None:
        raise Untested
    results = {}
    for workflow in WORKFLOWS:
        results[workflow] = verdict(push_runs(workflow), relation)
        print(f"{workflow} on {origin[:10]}: {results[workflow]}")
    return results


def release(tag):
    """The release, by default the latest one. None for a candidate that a full release has deleted."""
    fields = "tagName,isDraft,isPrerelease,body,assets"
    try:
        return json.loads(gh("release", "view", *([tag] if tag else []), "--json", fields))
    except subprocess.CalledProcessError as error:
        if "-rc." in tag and "release not found" in error.stderr:
            print(f"::notice::{tag} is gone: a full release replaced it")
            return None
        raise


def uploaded(found):
    """The release's packages by name, with their SHA-256. An upload that broke off leaves a file in another state."""
    return {asset["name"]: (asset.get("digest") or "").removeprefix("sha256:").lower() for asset in found["assets"]
            if asset.get("state", "uploaded") == "uploaded"}


def state(version, found):
    """Which packages the release lacks, by job, and whether an earlier run left its text or checksums behind."""
    have = uploaded(found)
    missing = {job: name not in have for job, (name, _) in packages(version).items()}
    present = [job for job in missing if not missing[job]]
    # publish writes the text last: when it names every package that is there, the rest was done as well.
    # A release from before this workflow has no such text and is left alone.
    body = (found["body"] or "").replace("\r\n", "\n")
    return missing, bool(present) and BEGIN in body and text(version, present) not in body


def active(workflow):
    """The runs of `workflow` that have not ended, each with the candidate's tag its name ends with, or None."""
    for run in own(f"actions/workflows/{workflow}/runs?per_page=100")["workflow_runs"]:
        if run["status"] != "completed" and run["display_title"].startswith(RUNS[workflow]):
            match = TAG.fullmatch(run["display_title"].rpartition(" ")[2])
            yield run, match[0] if match and match[2] else None


def mac_jobs(run):
    """The states of a run's Mac jobs. GitHub lists a job once those it needs are done."""
    jobs = own(f"actions/runs/{run['id']}/jobs?per_page=100")["jobs"]
    return [job["status"] for job in jobs if job["name"] in packages("")]


def release_at_work():
    """The page of a run that builds a full release's packages, or is about to try again to get a Mac for them."""
    for workflow in RUNS:
        for run, candidate in active(workflow):
            if not candidate and (workflow != "release-apple.yml" or any(status != "completed" for status in mac_jobs(run))):
                return run["html_url"]
    return None


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as file:
        for name, value in values.items():
            file.write(f"{name}={str(value).lower() if isinstance(value, bool) else value}\n")


def plan(args):
    found = release(args.tag)
    if not found:
        return output(tag="", version="", **dict.fromkeys(packages(""), False), repair=False, replace=False, cask=False)
    tag = found["tagName"]
    match = TAG.fullmatch(tag)
    if not match:
        raise SystemExit(f"::error::{tag} is no release tag")
    version = tag[1:]
    missing, repair = state(version, found)
    nothing = dict.fromkeys(missing, False)
    # A full release takes the place of its candidates even while its own tests run: they are deleted already.
    takes_over = not match[2] and any(missing.values())
    if any(missing.values()):
        try:
            results = tests(tag, bool(match[2]), args.tested)
        except Untested:
            print(f"::notice::the Mac run on {args.tested} tested other code than {tag}'s; nothing to do")
            results, missing = {}, nothing
        failed = [WORKFLOWS[name] for name, result in results.items() if result == "failed"]
        if failed and match[2] and args.wait_for_tests:
            # Nobody has to act: Rubylight shows the failed run, and the next candidate has the fix.
            print(f"::warning::{tag} gets no Apple packages: the tests for {' and '.join(failed)} failed on its code, or a newer push cancelled them")
            missing = nothing
        elif failed:
            raise SystemExit(f"::error::the tests for {' and '.join(failed)} did not pass on {tag}'s code. Nothing was "
                             "built. Run them again if they were cancelled or got no Mac; otherwise fix the cause on main and "
                             "release the fix.")
        elif "waiting" in results.values():
            if not args.wait_for_tests:
                raise SystemExit(f"::error::the Mac tests of {tag}'s code have not finished in {SOURCE}")
            # Rubylight's nightjar-apple.yml starts this workflow again.
            print(f"::notice::the Mac tests of {tag}'s code have not finished; this workflow starts again when they end")
            missing = nothing
        elif match[2] and any(missing.values()) and (busy := release_at_work()):
            if not args.wait_for_tests:
                raise SystemExit(f"::error::a full release needs the Macs first: {busy}")
            print(f"::notice::a full release needs the Macs first and starts the newest candidate when it is done: {busy}")
            missing = nothing
    else:
        print(f"::notice::{tag} already has every Apple package")
    output(tag=tag, version=version, **missing, repair=repair, replace=takes_over or any(missing.values()),
           cask=not match[2] and not found["isDraft"])


def replace(args):
    """Cancels the builds of older candidates, and of every candidate when a full release builds, because Macs are
    scarce. A run whose Mac jobs are done is left alone: it is publishing."""
    for run, candidate in active("release-apple.yml"):
        if not candidate or candidate == args.tag:
            continue
        if key(candidate) > key(args.tag) and not (args.builds == "true" and "-" not in args.tag):
            continue
        jobs = mac_jobs(run)
        if jobs and all(status == "completed" for status in jobs):
            print(f"::notice::{candidate} has its packages or is publishing them: {run['html_url']}")
            continue
        try:
            gh("api", "-X", "POST", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{run['id']}/cancel")
            print(f"::notice::{args.tag} replaces {candidate}: cancelled {run['html_url']}")
        except subprocess.CalledProcessError as error:  # It ended meanwhile.
            print(f"::warning::{run['html_url']} was not cancelled: {error.stderr.strip()}")


def candidate(args):
    published = [found for found in own("releases?per_page=100") if not found["draft"] and TAG.fullmatch(found["tag_name"])]
    newest = max(published, key=lambda found: key(found["tag_name"]), default=None)
    if not newest or "-" not in newest["tag_name"]:
        print("::notice::no candidate is newer than the latest release")
        return
    tag = newest["tag_name"]
    missing, repair = state(tag[1:], newest)
    if repair or any(missing.values()):
        gh("workflow", "run", "release-apple.yml", "--ref", "main", "-f", f"tag={tag}", "-f", "wait_for_tests=true")
        print(f"::notice::started this workflow for {tag}")
    else:
        print(f"::notice::{tag} already has every Apple package")


def digest(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def publish(args):
    if not TAG.fullmatch(args.tag):
        raise SystemExit(f"::error::{args.tag} is no release tag")
    version = args.tag[1:]
    found = release(args.tag)
    if not found:
        return
    have = uploaded(found)
    broken = {asset["name"] for asset in found["assets"]} - have.keys()
    upload, sums, present = [], {}, []
    for job, (name, _) in packages(version).items():
        path = args.dir / name
        if name in have:
            # A rerun of a failed job runs this one again with the files the first attempt published.
            if path.is_file() and digest(path) != have[name]:
                print(f"::warning::{args.tag} keeps the {name} it has")
            sums[name] = have[name]
        elif path.is_file():
            upload.append(path)
            sums[name] = digest(path)
        else:
            continue
        present.append(job)
    if not present:
        raise SystemExit("::error::there is no Apple package to publish")
    if any(not re.fullmatch(r"[0-9a-f]{64}", value) for value in sums.values()):
        raise SystemExit("::error::GitHub gave no SHA-256 for a package that is already published")
    listing = args.dir / sums_name(version)
    listing.write_text("".join(f"{value}  {name}\n" for name, value in sums.items()), encoding="utf-8")
    for name in sorted(broken & {path.name for path in upload}):
        gh("release", "delete-asset", args.tag, name, "--yes")
    if upload:
        gh("release", "upload", args.tag, *map(str, upload))
    replaced = [listing]
    source = args.dir / IOS_SOURCE
    if source.is_file() and not found["isPrerelease"]:
        replaced.append(source)
    gh("release", "upload", args.tag, "--clobber", *map(str, replaced))
    # Last, because plan takes it as the sign that everything above is done. Read again: it may have been
    # edited while the packages were built.
    body = args.dir / "body.md"
    body.write_text(with_text(release(args.tag)["body"], version, present), encoding="utf-8")
    gh("release", "edit", args.tag, "--notes-file", str(body))
    print(f"::notice::{args.tag} now has {', '.join(sums)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("plan")
    command.add_argument("--tag", default="")
    command.add_argument("--wait-for-tests", action="store_true")
    command.add_argument("--tested", default="", help="the commit of the Mac run that ended")
    command = commands.add_parser("publish")
    command.add_argument("--tag", required=True)
    command.add_argument("--dir", type=Path, required=True)
    command = commands.add_parser("replace")
    command.add_argument("--tag", required=True)
    command.add_argument("--builds", choices=("true", "false"), default="false")
    commands.add_parser("candidate")
    command = commands.add_parser("body")
    command.add_argument("--version", required=True)
    command.add_argument("--body", type=Path, required=True)
    args = parser.parse_args()
    if args.command != "body":
        dict(plan=plan, publish=publish, replace=replace, candidate=candidate)[args.command](args)
    else:
        args.body.write_text(with_text(args.body.read_text(encoding="utf-8"), args.version, []), encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(f"::error::{' '.join(error.cmd[:4])} failed: {error.stderr.strip()}")
