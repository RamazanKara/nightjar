#!/usr/bin/env python3
"""Fetches and verifies the pinned Nightjar Linux desktop tarball for LibreELEC.

Python 3.8+ standard library only (compatible with Kodi 21 Omega and Kodi 22 Piers).
Verifies exact SHA-256 and rejects path-traversal tar entries before extracting.
"""

import hashlib
import json
import os
import platform
import shutil
import sys
import tarfile
import urllib.request


def normalize_arch(raw_arch=None):
    """Map platform machine names to release asset keys (aarch64 or x86_64)."""
    arch = (raw_arch or platform.machine()).lower()
    if arch in ("aarch64", "arm64"):
        return "aarch64"
    if arch in ("x86_64", "amd64"):
        return "x86_64"
    return None


def load_manifest(manifest_path):
    with open(manifest_path, "r", encoding="utf-8") as fh:
        return json.load(fh)


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def safe_extract_tar_gz(archive_path, dest_dir):
    """Extract tar.gz into dest_dir while rejecting absolute paths and '..' traversal."""
    dest_real = os.path.realpath(dest_dir)
    os.makedirs(dest_real, exist_ok=True)
    with tarfile.open(archive_path, "r:gz") as tf:
        members = tf.getmembers()
        for member in members:
            name = member.name
            if name.startswith("/") or ".." in name.split("/"):
                raise ValueError(f"unsafe archive path: {name}")
            if member.issym() or member.islnk():
                link = member.linkname
                if link.startswith("/") or ".." in link.split("/"):
                    raise ValueError(f"unsafe link target: {link}")
            target = os.path.realpath(os.path.join(dest_real, name))
            if not (target == dest_real or target.startswith(dest_real + os.sep)):
                raise ValueError(f"archive member escapes destination: {name}")
        tf.extractall(dest_real, members=members)


def verify_and_extract(archive_path, asset, extract_root):
    """Verify SHA-256 against manifest asset and extract into extract_root."""
    actual = sha256_file(archive_path)
    expected = asset["sha256"].lower()
    if actual != expected:
        raise ValueError(f"checksum mismatch: got {actual}, expected {expected}")
    staging = extract_root + ".staging"
    if os.path.exists(staging):
        shutil.rmtree(staging)
    try:
        safe_extract_tar_gz(archive_path, staging)
        if os.path.exists(extract_root):
            shutil.rmtree(extract_root)
        os.replace(staging, extract_root)
    except Exception:
        if os.path.exists(staging):
            shutil.rmtree(staging)
        raise
    return os.path.join(extract_root, asset["top_dir"], "nightjar")


def ensure_desktop_binary(manifest_path, data_dir, arch=None, local_tarball=None):
    """Return path to verified nightjar binary, downloading if absent."""
    manifest = load_manifest(manifest_path)
    key = normalize_arch(arch)
    if key is None or key not in manifest["assets"]:
        raise RuntimeError(f"unsupported architecture: {arch or platform.machine()}")
    asset = manifest["assets"][key]
    version = manifest["version"]
    extract_root = os.path.join(data_dir, "desktop", version)
    binary = os.path.join(extract_root, asset["top_dir"], "nightjar")
    if os.path.isfile(binary) and os.access(binary, os.X_OK):
        return binary

    os.makedirs(os.path.dirname(extract_root), exist_ok=True)
    if local_tarball is not None:
        return verify_and_extract(local_tarball, asset, extract_root)

    url = f"{manifest['base_url']}/{asset['filename']}"
    tmp_archive = os.path.join(os.path.dirname(extract_root), asset["filename"] + ".part")
    try:
        with urllib.request.urlopen(url, timeout=60) as resp, open(tmp_archive, "wb") as out:
            shutil.copyfileobj(resp, out)
        return verify_and_extract(tmp_archive, asset, extract_root)
    finally:
        if os.path.exists(tmp_archive):
            os.remove(tmp_archive)


def main(argv):
    if len(argv) < 3 or len(argv) > 4:
        print("usage: fetch_desktop.py <desktop_release.json> <data-dir> [local-tarball]", file=sys.stderr)
        return 2
    manifest_path, data_dir = argv[1], argv[2]
    local_tarball = argv[3] if len(argv) == 4 else None
    try:
        binary = ensure_desktop_binary(manifest_path, data_dir, local_tarball=local_tarball)
    except Exception as exc:
        print(f"fetch_desktop: {exc}", file=sys.stderr)
        return 1
    print(binary)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
