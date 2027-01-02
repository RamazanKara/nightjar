#!/usr/bin/env python3
"""Publish the standalone Nightjar Headset alpha pre-release (tag headset-alpha-<version>).

    check-new --beta-tag vX.Y.Z-beta.N
    publish   --beta-tag vX.Y.Z-beta.N --target <sha> --dir <folder>
    cleanup   --beta-tag vX.Y.Z-beta.N

Publishes an own GitHub pre-release (never latest) whose tag prefix `headset-alpha-` is ignored
by every shipped Nightjar / Rubylight / website / store parser. Running twice for the same tag
refuses immediately; any failure after creating the draft deletes both the draft release and its
tag so no half-made release is ever left behind.
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

BETA_TAG = re.compile(r"v([0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+)")
HEADSET_TAG_PREFIX = "headset-alpha-"
REPO_URL = "https://github.com/RamazanKara/nightjar"


def parse_beta_version(beta_tag: str) -> str:
    match = BETA_TAG.fullmatch(beta_tag)
    if not match:
        raise SystemExit(f"::error::{beta_tag} is not a beta tag (expected vX.Y.Z-beta.N)")
    return match.group(1)


def headset_tag(version: str) -> str:
    return f"{HEADSET_TAG_PREFIX}{version}"


def sums_name(version: str) -> str:
    return f"SHA256SUMS-{version}-headset.txt"


def versioned_apk(version: str) -> str:
    return f"nightjar-headset-alpha-{version}.apk"


def fixed_apk() -> str:
    return "nightjar-headset-alpha.apk"


def mapping_name(version: str) -> str:
    return f"nightjar-headset-alpha-{version}-mapping.txt"


def gh(*args: str) -> str:
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def repo_slug() -> str:
    return os.environ.get("GITHUB_REPOSITORY", "RamazanKara/nightjar")


def find_releases_for_tag(tag: str) -> list[dict]:
    raw = gh("api", f"repos/{repo_slug()}/releases?per_page=100", "--paginate")
    items = json.loads(raw)
    return [r for r in items if r.get("tag_name") == tag]


def tag_ref_exists(tag: str) -> bool:
    raw = gh("api", f"repos/{repo_slug()}/git/matching-refs/tags/{tag}")
    refs = json.loads(raw)
    return any(item.get("ref") == f"refs/tags/{tag}" for item in refs)


def digest(path: Path) -> str:
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def ensure_absent(beta_tag: str) -> tuple[str, str]:
    """Refuse immediately if a release or git tag already exists for headset-alpha-<version>."""
    version = parse_beta_version(beta_tag)
    tag = headset_tag(version)
    existing = find_releases_for_tag(tag)
    if existing:
        state = "draft" if existing[0].get("draft") else "published"
        raise SystemExit(f"::error::{tag} already exists ({state} release); refusing to run twice")
    if tag_ref_exists(tag):
        raise SystemExit(f"::error::git tag {tag} already exists; refusing to run twice")
    return version, tag


def release_notes(version: str, beta_tag: str) -> str:
    apk = versioned_apk(version)
    sums = sums_name(version)
    return (
        f"**Nightjar Headset alpha ({version})** — standalone OpenXR arm64 build for Meta Quest 3/3S "
        f"and Valve Steam Frame (package `com.butterpollo.client.headset`, installs alongside ordinary Nightjar).\n\n"
        f"- **Download:** [{apk}]({REPO_URL}/releases/download/{headset_tag(version)}/{apk})\n"
        f"- **Checksums:** `{sums}`\n"
        f"- **Built from beta:** [{beta_tag}]({REPO_URL}/releases/tag/{beta_tag})\n"
        f"- **Guide & problem reports:** [Headset alpha guide]({REPO_URL}/blob/{beta_tag}/docs/headset.md)\n\n"
        "Alpha made with emulators — expect rough edges. Big screen and headset controllers as a gamepad are in; "
        "VR games and hand tracking aren't yet.\n"
    )


def write_headset_checksums(directory: Path, version: str) -> tuple[Path, dict[str, str]]:
    apk_ver = directory / versioned_apk(version)
    apk_fix = directory / fixed_apk()
    if not apk_ver.is_file() or not apk_fix.is_file():
        raise SystemExit(f"::error::missing headset APK files in {directory}")
    d_ver = digest(apk_ver)
    d_fix = digest(apk_fix)
    if d_ver != d_fix:
        raise SystemExit(f"::error::{apk_ver.name} and {apk_fix.name} differ")
    listing = directory / sums_name(version)
    listing.write_text(
        f"{d_ver}  {apk_ver.name}\n{d_fix}  {apk_fix.name}\n",
        encoding="utf-8",
    )
    return listing, {apk_ver.name: d_ver, apk_fix.name: d_fix, listing.name: digest(listing)}


def delete_half_made(tag: str) -> None:
    """Deletes any draft release and tag for `tag`; never deletes an already-published release."""
    slug = repo_slug()
    releases = find_releases_for_tag(tag)
    if any(not r.get("draft", False) for r in releases):
        print(f"::notice::{tag} is already published; leaving it intact")
        return
    for rel in releases:
        rel_id = rel.get("id")
        if rel_id is not None:
            gh("api", "-X", "DELETE", f"repos/{slug}/releases/{rel_id}")
    if tag_ref_exists(tag):
        gh("api", "-X", "DELETE", f"repos/{slug}/git/refs/tags/{tag}")


def verify_uploaded(tag: str, expected_digests: dict[str, str]) -> None:
    releases = find_releases_for_tag(tag)
    if len(releases) != 1:
        raise RuntimeError(f"expected 1 draft release for {tag}, found {len(releases)}")
    assets = {a["name"]: a for a in releases[0].get("assets", [])}
    for name, want_hex in expected_digests.items():
        asset = assets.get(name)
        if not asset or asset.get("state") != "uploaded":
            raise RuntimeError(f"asset {name} missing or incomplete on {tag}")
        got = asset.get("digest") or ""
        if got and got != f"sha256:{want_hex}":
            raise RuntimeError(f"asset {name} digest mismatch: got {got}, want sha256:{want_hex}")


def cmd_check_new(args) -> None:
    _, tag = ensure_absent(args.beta_tag)
    print(f"::notice::{tag} is free to publish")


def cmd_publish(args) -> None:
    version, tag = ensure_absent(args.beta_tag)
    listing, expected_digests = write_headset_checksums(args.dir, version)
    notes_file = args.dir / "headset-release-notes.md"
    notes_file.write_text(release_notes(version, args.beta_tag), encoding="utf-8")

    files = [
        args.dir / versioned_apk(version),
        args.dir / fixed_apk(),
        listing,
    ]
    mapping = args.dir / mapping_name(version)
    if mapping.is_file():
        files.append(mapping)

    created_draft = False
    try:
        gh(
            "release", "create", tag,
            "--target", args.target,
            "--draft",
            "--prerelease",
            "--latest=false",
            "--title", f"Nightjar Headset alpha {version}",
            "--notes-file", str(notes_file),
        )
        created_draft = True
        gh("release", "upload", tag, *map(str, files))
        verify_uploaded(tag, expected_digests)
        gh("release", "edit", tag, "--draft=false", "--prerelease", "--latest=false")
    except Exception:
        if created_draft:
            try:
                delete_half_made(tag)
            except Exception as cleanup_err:
                print(f"::warning::cleanup of half-made {tag} failed: {cleanup_err}", file=sys.stderr)
        raise
    print(f"::notice::published pre-release {tag} with {versioned_apk(version)} and {listing.name}")


def cmd_cleanup(args) -> None:
    version = parse_beta_version(args.beta_tag)
    delete_half_made(headset_tag(version))


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    p_check = sub.add_parser("check-new")
    p_check.add_argument("--beta-tag", required=True)

    p_pub = sub.add_parser("publish")
    p_pub.add_argument("--beta-tag", required=True)
    p_pub.add_argument("--target", required=True)
    p_pub.add_argument("--dir", type=Path, required=True)

    p_clean = sub.add_parser("cleanup")
    p_clean.add_argument("--beta-tag", required=True)

    args = parser.parse_args(argv)
    if args.command == "check-new":
        cmd_check_new(args)
    elif args.command == "publish":
        cmd_publish(args)
    else:
        cmd_cleanup(args)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(f"::error::{' '.join(error.cmd[:4])} failed: {error.stderr.strip()}")
