#!/usr/bin/env python3
"""Fetches and verifies the pinned Nightjar Linux desktop tarball for LibreELEC.

Python 3.8+ standard library only (compatible with Kodi 21 Omega and Kodi 22 Piers).
Enforces HTTPS-only URLs (including redirects), caps downloaded bytes to the manifest
size while streaming, verifies exact SHA-256 before unpacking, rejects special files,
hardlinks, path traversal, and strips setuid/setgid/sticky bits.
"""

import hashlib
import json
import os
import platform
import shutil
import sys
import tarfile
import urllib.parse
import urllib.request


class _HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Refuse any redirect away from https:// (blocks downgrade to http:// or file://)."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        _require_https(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _require_https(url):
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme.lower() != "https" or not parsed.netloc:
        raise ValueError(f"refusing non-HTTPS URL: {url}")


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
    """Extract tar.gz into dest_dir while rejecting traversal, special files, and setuid bits."""
    dest_real = os.path.realpath(dest_dir)
    os.makedirs(dest_real, exist_ok=True)
    with tarfile.open(archive_path, "r:gz") as tf:
        members = tf.getmembers()
        for member in members:
            name = member.name
            if not name or name.startswith("/") or ".." in name.split("/"):
                raise ValueError(f"unsafe archive path: {name}")
            if not (member.isfile() or member.isdir() or member.issym()):
                raise ValueError(f"unsafe archive entry type: {name}")
            target = os.path.realpath(os.path.join(dest_real, name))
            if not (target == dest_real or target.startswith(dest_real + os.sep)):
                raise ValueError(f"archive member escapes destination: {name}")
            if member.issym():
                link = member.linkname
                if not link or link.startswith("/") or ".." in link.split("/"):
                    raise ValueError(f"unsafe symlink target: {link}")
                link_target = os.path.realpath(os.path.join(os.path.dirname(target), link))
                if not (link_target == dest_real or link_target.startswith(dest_real + os.sep)):
                    raise ValueError(f"symlink escapes destination: {name} -> {link}")
            # Strip setuid, setgid, and sticky bits (Kodi runs as root on LibreELEC).
            member.mode = member.mode & 0o777
            member.uid = 0
            member.gid = 0
            member.uname = ""
            member.gname = ""

        extract_kwargs = {"members": members}
        if hasattr(tarfile, "data_filter"):
            extract_kwargs["filter"] = "data"
        tf.extractall(dest_real, **extract_kwargs)


def verify_and_extract(archive_path, asset, extract_root):
    """Verify size (when pinned) and exact SHA-256 before extracting into extract_root."""
    expected_size = asset.get("size")
    if expected_size is not None:
        actual_size = os.path.getsize(archive_path)
        if actual_size != int(expected_size):
            raise ValueError(f"size mismatch: got {actual_size}, expected {expected_size}")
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


def download_https_capped(url, dest_path, max_bytes, progress_cb=None, timeout=60):
    """Download an HTTPS URL to dest_path, aborting immediately if bytes exceed max_bytes."""
    _require_https(url)
    max_bytes = int(max_bytes)
    if max_bytes <= 0:
        raise ValueError(f"invalid size cap: {max_bytes}")
    opener = urllib.request.build_opener(_HttpsOnlyRedirectHandler)
    req = urllib.request.Request(url, headers={"User-Agent": "script.nightjar/0.1"})
    written = 0
    with opener.open(req, timeout=timeout) as resp:
        final_url = resp.geturl()
        if final_url:
            _require_https(final_url)
        content_length = resp.headers.get("Content-Length")
        if content_length is not None:
            try:
                declared = int(content_length)
            except ValueError:
                declared = -1
            if declared > max_bytes:
                raise ValueError(f"response Content-Length {declared} exceeds cap {max_bytes}")
        with open(dest_path, "wb") as out:
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                written += len(chunk)
                if written > max_bytes:
                    raise ValueError(f"download exceeded size cap of {max_bytes} bytes")
                out.write(chunk)
                if progress_cb is not None:
                    progress_cb(written, max_bytes)
    return written


def ensure_desktop_binary(
    manifest_path,
    data_dir,
    arch=None,
    local_tarball=None,
    progress_cb=None,
):
    """Return path to verified nightjar binary, downloading over HTTPS if absent."""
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

    url = f"{manifest['base_url'].rstrip('/')}/{asset['filename']}"
    max_bytes = asset.get("size")
    if not max_bytes:
        raise ValueError("manifest asset is missing required size cap")
    tmp_archive = os.path.join(os.path.dirname(extract_root), asset["filename"] + ".part")
    try:
        download_https_capped(url, tmp_archive, max_bytes, progress_cb=progress_cb)
        return verify_and_extract(tmp_archive, asset, extract_root)
    finally:
        if os.path.exists(tmp_archive):
            os.remove(tmp_archive)


def main(argv):
    if len(argv) < 3 or len(argv) > 4:
        print(
            "usage: fetch_desktop.py <desktop_release.json> <data-dir> [local-tarball]",
            file=sys.stderr,
        )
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
