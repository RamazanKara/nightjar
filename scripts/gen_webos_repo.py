#!/usr/bin/env python3
"""Generates a webOS Homebrew Channel repository (repo.json and each app's manifest) from built .ipks.

Usage: gen_webos_repo.py --ipk <file.ipk> --ipk-url <https://...> --icon-url <https://...>
                         --manifest-url <https://...> --out-dir <dir>
                         [--version <version>] [--source-url <https://...>] [--max-glibc <2.24>]

The first four may be given once more for each further app, in the same order. Each manifest and
icon is written under the name its address ends in.

Reads appinfo.json directly from the .ipk's data.tar.gz so the manifest always matches the
packaged archive, computes ipkHash.sha256 from the .ipk bytes, and writes repo.json (with inline
manifests and their manifestUrl) and the manifests for GitHub Pages hosting.

Homebrew Channel offers a package to every TV, whatever its webOS version. So --max-glibc refuses
one whose programs need a newer glibc than the oldest TV Nightjar runs on has.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import re
import tarfile
from pathlib import Path
from typing import Any, NamedTuple

DEFAULT_SOURCE_URL = "https://github.com/RamazanKara/nightjar"
AR_MAGIC = b"!<arch>\n"
APP = "com.butterpollo.nightjar"
ROOT_APP = "com.butterpollo.nightjar.root"
# Guides tell players to take the file that ends in _arm.ipk. Only the app for every TV may match.
ENDINGS = {APP: "_arm.ipk", ROOT_APP: "_arm-rooted.ipk"}
GLIBC_NEEDED = re.compile(rb"GLIBC_([0-9]+)\.([0-9]+)")


def package_name(app_id: str, version: str) -> str:
    """What the .ipk of this app is called in a release."""
    if app_id not in ENDINGS:
        raise ValueError(f"{app_id!r} is no Nightjar app for LG TVs")
    return f"{app_id}_{version}{ENDINGS[app_id]}"


def _require_https(url: str, label: str) -> str:
    if not url.startswith("https://") or len(url) <= len("https://"):
        raise ValueError(f"{label} must be an https:// URL: {url!r}")
    return url


def extract_ar_member(ipk_bytes: bytes, target: str) -> bytes:
    """Extracts a named member from a standard ar archive (.ipk)."""
    if not ipk_bytes.startswith(AR_MAGIC):
        raise ValueError("not an ar archive (.ipk)")
    offset = len(AR_MAGIC)
    while offset + 60 <= len(ipk_bytes):
        header = ipk_bytes[offset : offset + 60]
        if header[58:60] != b"`\n":
            raise ValueError(f"corrupt ar member header at byte {offset}")
        name = header[0:16].decode("ascii", errors="replace").strip().rstrip("/")
        size = int(header[48:58].decode("ascii").strip())
        data_start = offset + 60
        data_end = data_start + size
        if data_end > len(ipk_bytes):
            raise ValueError(f"truncated ar member {name!r}")
        if name == target:
            return ipk_bytes[data_start:data_end]
        offset = data_end + (size % 2)
    raise ValueError(f".ipk is missing {target}")


def read_ipk_metadata(ipk_path: Path) -> tuple[dict[str, Any], bytes | None]:
    """Reads appinfo.json and the preferred icon bytes (largeIcon, else icon) from an .ipk."""
    ipk_bytes = ipk_path.read_bytes()
    data_tar_gz = extract_ar_member(ipk_bytes, "data.tar.gz")
    appinfo: dict[str, Any] | None = None
    app_dir = ""
    members: dict[str, bytes] = {}
    with tarfile.open(fileobj=io.BytesIO(data_tar_gz), mode="r:gz") as tar:
        for member in tar.getmembers():
            if not member.isfile():
                continue
            normalized = member.name.lstrip("./")
            if normalized.endswith("/appinfo.json") and normalized.startswith("usr/palm/applications/"):
                extracted = tar.extractfile(member)
                if extracted is not None:
                    appinfo = json.loads(extracted.read().decode("utf-8"))
                    app_dir = normalized.rsplit("/", 1)[0]
            elif normalized.startswith("usr/palm/applications/") and normalized.endswith(".png"):
                extracted = tar.extractfile(member)
                if extracted is not None:
                    members[normalized] = extracted.read()
    if appinfo is None:
        raise ValueError(f"{ipk_path} has no usr/palm/applications/*/appinfo.json")
    icon_bytes = None
    for key in ("largeIcon", "icon"):
        icon_name = appinfo.get(key)
        if isinstance(icon_name, str):
            candidate = f"{app_dir}/{icon_name}"
            if candidate in members:
                icon_bytes = members[candidate]
                break
    return appinfo, icon_bytes


def check_glibc(ipk_path: Path, max_glibc: str) -> None:
    """Raises ValueError when a program or library in the .ipk needs a glibc above `max_glibc`:
    the TV's loader would refuse it before it could say anything."""
    match = re.fullmatch(r"([0-9]+)\.([0-9]+)", max_glibc)
    if match is None:
        raise ValueError(f"invalid glibc version {max_glibc!r}")
    ceiling = (int(match[1]), int(match[2]))
    needed: dict[str, tuple[int, int]] = {}
    data_tar_gz = extract_ar_member(ipk_path.read_bytes(), "data.tar.gz")
    with tarfile.open(fileobj=io.BytesIO(data_tar_gz), mode="r:gz") as tar:
        for member in tar.getmembers():
            extracted = tar.extractfile(member) if member.isfile() else None
            data = extracted.read() if extracted is not None else b""
            if data.startswith(b"\x7fELF"):
                versions = [(int(major), int(minor)) for major, minor in GLIBC_NEEDED.findall(data)]
                if versions:
                    needed[member.name] = max(versions)
    if not needed:
        raise ValueError(f"{ipk_path.name} names no glibc version; cannot tell which TVs it runs on")
    for name, (major, minor) in needed.items():
        if (major, minor) > ceiling:
            raise ValueError(f"{ipk_path.name}: {name} needs glibc {major}.{minor}, above {max_glibc}")


class Package(NamedTuple):
    """One app the repository offers and the public addresses of its files."""

    ipk: Path
    ipk_url: str
    icon_url: str
    manifest_url: str


def package_entry(
    package: Package,
    *,
    expected_version: str | None = None,
    source_url: str = DEFAULT_SOURCE_URL,
    max_glibc: str | None = None,
) -> tuple[dict[str, Any], bytes | None]:
    """Builds repo.json's entry for one .ipk, its manifest inside, and returns the icon with it."""
    _require_https(package.ipk_url, "ipk_url")
    _require_https(package.icon_url, "icon_url")
    _require_https(package.manifest_url, "manifest_url")
    _require_https(source_url, "source_url")

    appinfo, icon_bytes = read_ipk_metadata(package.ipk)
    for required in ("id", "version", "type", "title"):
        if not isinstance(appinfo.get(required), str) or not appinfo[required].strip():
            raise ValueError(f"appinfo.json is missing required string field {required!r}")

    version = appinfo["version"].strip()
    if expected_version is not None and version != expected_version:
        raise ValueError(f"appinfo.json version {version!r} does not match --version {expected_version!r}")

    if max_glibc is not None:
        check_glibc(package.ipk, max_glibc)

    description = str(appinfo.get("appDescription") or "").strip()
    manifest: dict[str, Any] = {
        "id": appinfo["id"].strip(),
        "version": version,
        "type": appinfo["type"].strip(),
        "title": appinfo["title"].strip(),
        "appDescription": description,
        "iconUri": package.icon_url,
        "sourceUrl": source_url,
        "rootRequired": appinfo["id"].strip() == ROOT_APP,
        "ipkUrl": package.ipk_url,
        "ipkHash": {
            "sha256": hashlib.sha256(package.ipk.read_bytes()).hexdigest(),
        },
    }
    entry = {
        "id": manifest["id"],
        "title": manifest["title"],
        "iconUri": package.icon_url,
        "manifestUrl": package.manifest_url,
        "shortDescription": description,
        "manifest": manifest,
    }
    return entry, icon_bytes


def write_repo(packages: list[Package], out_dir: Path, **options: Any) -> list[Path]:
    """Writes repo.json with every package, and each one's manifest and icon, into out_dir."""
    files: dict[str, bytes] = {}

    def add(name: str, data: bytes) -> None:
        if not re.fullmatch(r"[\w-][\w.-]*", name) or name in files:
            raise ValueError(f"{name!r} is no name for one file of the repository, or two files have it")
        files[name] = data

    def text(value: dict[str, Any]) -> bytes:
        return (json.dumps(value, indent=2) + "\n").encode("utf-8")

    entries = []
    for package in packages:
        entry, icon = package_entry(package, **options)
        entries.append(entry)
        add(package.manifest_url.rsplit("/", 1)[-1], text(entry["manifest"]))
        if icon is not None:
            add(package.icon_url.rsplit("/", 1)[-1], icon)
    if len({entry["id"] for entry in entries}) != len(entries):
        raise ValueError("two packages are the same app")
    paging = {"page": 1, "count": len(entries), "maxPage": 1, "itemsTotal": len(entries)}
    add("repo.json", text({"paging": paging, "packages": entries}))
    out_dir.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (out_dir / name).write_bytes(data)
    return [out_dir / name for name in files]


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ipk", required=True, action="append", type=Path, help="path to a built .ipk archive")
    parser.add_argument("--ipk-url", required=True, action="append", help="public HTTPS URL where the .ipk is hosted")
    parser.add_argument("--icon-url", required=True, action="append", help="public HTTPS URL for the package icon")
    parser.add_argument("--manifest-url", required=True, action="append", help="public HTTPS URL for the manifest")
    parser.add_argument("--out-dir", required=True, type=Path, help="output directory for repo.json, manifests and icons")
    parser.add_argument("--version", help="expected version (verified against appinfo.json in each .ipk)")
    parser.add_argument("--source-url", default=DEFAULT_SOURCE_URL, help="public source repository URL")
    parser.add_argument("--max-glibc", help="refuse a package that needs a glibc newer than MAJOR.MINOR")
    args = parser.parse_args(argv)

    described = (args.ipk, args.ipk_url, args.icon_url, args.manifest_url)
    if len({len(values) for values in described}) != 1:
        parser.error("--ipk, --ipk-url, --icon-url and --manifest-url belong together: give each once per app")
    written = write_repo(
        [Package(*values) for values in zip(*described, strict=True)],
        args.out_dir,
        expected_version=args.version,
        source_url=args.source_url,
        max_glibc=args.max_glibc,
    )
    print(f"Wrote {', '.join(map(str, written))}")


if __name__ == "__main__":
    main()
