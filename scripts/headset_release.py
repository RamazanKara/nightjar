#!/usr/bin/env python3
"""Attach the optional Headset alpha APK to an already-published Nightjar beta release.

    publish --tag vX.Y.Z-beta.N --dir <folder>

Runs strictly AFTER the ordinary beta release is public and confirms that both
`nightjar-<version>.apk` and `SHA256SUMS-<version>.txt` are already uploaded on the release.
Writes headset hashes ONLY to `SHA256SUMS-<version>-headset.txt` (never touching
`SHA256SUMS-<version>.txt` so older Nightjar updaters fail closed if they ever see the headset
APK), uploads the headset files, and appends the download link to the release body only after
every upload succeeds.
"""
import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

TAG = re.compile(r"v([0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+)")
REPO_URL = "https://github.com/RamazanKara/nightjar"


def sums_name(version: str) -> str:
    return f"SHA256SUMS-{version}-headset.txt"


def versioned_apk(version: str) -> str:
    return f"nightjar-headset-alpha-{version}.apk"


def fixed_apk() -> str:
    return "nightjar-headset-alpha.apk"


def mapping_name(version: str) -> str:
    return f"nightjar-headset-alpha-{version}-mapping.txt"


def download_link(tag: str) -> str:
    version = tag[1:]
    url = f"{REPO_URL}/releases/download/{tag}/{versioned_apk(version)}"
    return f"[Quest and Steam Frame (alpha)]({url})"


def gh(*args: str) -> str:
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def release(tag: str) -> dict:
    return json.loads(gh("release", "view", tag, "--json", "tagName,isDraft,isPrerelease,body,assets"))


def uploaded_names(found: dict) -> set[str]:
    return {asset["name"] for asset in found.get("assets", []) if asset.get("state", "uploaded") == "uploaded"}


def digest(path: Path) -> str:
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def verify_ordinary_published(found: dict, tag: str) -> None:
    """Refuse to attach headset assets until the ordinary beta release, APK, and SHA256SUMS exist."""
    if found.get("isDraft"):
        raise SystemExit(f"::error::{tag} is still a draft; refusing to attach headset alpha")
    if not found.get("isPrerelease"):
        raise SystemExit(f"::error::{tag} is not a beta pre-release; headset alpha attaches to betas only")
    version = tag[1:]
    have = uploaded_names(found)
    required = {f"nightjar-{version}.apk", f"SHA256SUMS-{version}.txt"}
    missing = sorted(required - have)
    if missing:
        raise SystemExit(
            f"::error::{tag} is missing ordinary beta asset(s) {', '.join(missing)}; refusing to attach headset alpha"
        )


def with_headset_link(body: str, tag: str) -> str:
    """Appends the headset alpha link to the beta download line (or end of body) idempotently."""
    link = download_link(tag)
    if link in body:
        return body
    lines = body.replace("\r\n", "\n").splitlines()
    for idx, line in enumerate(lines):
        if "**[Download for Android](" in line:
            lines[idx] = f"{line.rstrip()} · {link}"
            return "\n".join(lines) + ("\n" if body.endswith("\n") else "")
    suffix = f"\n\n**Headset alpha:** {link}\n"
    return body.rstrip() + suffix


def write_headset_checksums(directory: Path, version: str) -> Path:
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
    return listing


def publish(args) -> None:
    if not TAG.fullmatch(args.tag):
        raise SystemExit(f"::error::{args.tag} is not a beta tag (vX.Y.Z-beta.N)")
    version = args.tag[1:]
    found = release(args.tag)
    verify_ordinary_published(found, args.tag)
    have = uploaded_names(found)
    listing = write_headset_checksums(args.dir, version)

    candidates = [
        args.dir / versioned_apk(version),
        args.dir / fixed_apk(),
        args.dir / mapping_name(version),
    ]
    upload = [p for p in candidates if p.is_file() and p.name not in have]
    if upload:
        gh("release", "upload", args.tag, *map(str, upload))
    gh("release", "upload", args.tag, "--clobber", str(listing))

    # Append the download link strictly AFTER every upload succeeds (re-read body in case Apple/others edited it).
    fresh_body = release(args.tag)["body"]
    updated_body = with_headset_link(fresh_body, args.tag)
    if updated_body != fresh_body:
        body_file = args.dir / "headset-body.md"
        body_file.write_text(updated_body, encoding="utf-8")
        gh("release", "edit", args.tag, "--notes-file", str(body_file))
    print(f"::notice::{args.tag} now has {versioned_apk(version)} and {listing.name}")


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    cmd = commands.add_parser("publish")
    cmd.add_argument("--tag", required=True)
    cmd.add_argument("--dir", type=Path, required=True)
    args = parser.parse_args(argv)
    publish(args)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(f"::error::{' '.join(error.cmd[:4])} failed: {error.stderr.strip()}")
