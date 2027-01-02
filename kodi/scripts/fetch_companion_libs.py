#!/usr/bin/env python3
"""Downloads pinned Debian Bookworm .deb packages for LibreELEC companion libraries,
verifies HTTPS-only URLs, exact size cap, and SHA-256, extracts only the shared libraries
and copyright files, and checks ELF GLIBC/GLIBCXX symbol ceilings against LibreELEC 12.2.1.

Requires only Python 3 stdlib, `ar`, and `readelf` (no root, no dpkg-deb, no system installs).
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.parse
import urllib.request


def _require_https(url):
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme.lower() != "https" or not parsed.netloc:
        raise ValueError(f"refusing non-HTTPS URL: {url}")


class _HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        _require_https(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def ver_tuple(text):
    return tuple(int(x) for x in text.split("."))


def check_abi(so_path, max_glibc, max_glibcxx):
    out = subprocess.check_output(["readelf", "--version-info", so_path], text=True)
    glibc = sorted({m.group(1) for m in re.finditer(r"Name:\s*GLIBC_([0-9.]+)", out)}, key=ver_tuple)
    glibcxx = sorted({m.group(1) for m in re.finditer(r"Name:\s*GLIBCXX_([0-9.]+)", out)}, key=ver_tuple)
    needed_out = subprocess.check_output(["readelf", "-d", so_path], text=True)
    needed = re.findall(r"\(NEEDED\).*\[([^\]]+)\]", needed_out)
    top_glibc = glibc[-1] if glibc else None
    top_glibcxx = glibcxx[-1] if glibcxx else None
    if top_glibc and ver_tuple(top_glibc) > ver_tuple(max_glibc):
        raise RuntimeError(f"{so_path}: requires GLIBC_{top_glibc} > {max_glibc}")
    if top_glibcxx and ver_tuple(top_glibcxx) > ver_tuple(max_glibcxx):
        raise RuntimeError(f"{so_path}: requires GLIBCXX_{top_glibcxx} > {max_glibcxx}")
    return top_glibc, top_glibcxx, needed


def download_capped(url, dest_path, max_bytes):
    _require_https(url)
    opener = urllib.request.build_opener(_HttpsOnlyRedirectHandler)
    written = 0
    with opener.open(url, timeout=60) as resp, open(dest_path, "wb") as out:
        _require_https(resp.geturl())
        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            written += len(chunk)
            if written > max_bytes:
                raise RuntimeError(f"{url}: exceeded size cap {max_bytes}")
            out.write(chunk)
    if written != max_bytes:
        raise RuntimeError(f"{url}: size mismatch {written} != {max_bytes}")


def extract_deb(deb_path, out_lib_dir, out_lic_dir, pkg):
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["ar", "x", deb_path], cwd=tmp, check=True)
        data_tar = next(
            (os.path.join(tmp, f) for f in os.listdir(tmp) if f.startswith("data.tar.")),
            None,
        )
        if not data_tar:
            raise RuntimeError(f"no data.tar.* inside {deb_path}")
        os.makedirs(out_lib_dir, exist_ok=True)
        os.makedirs(out_lic_dir, exist_ok=True)
        with tarfile.open(data_tar, "r:*") as tf:
            for member in tf.getmembers():
                name = member.name.lstrip("./")
                base = os.path.basename(name)
                if name.endswith(f"share/doc/{pkg['name']}/copyright") and member.isfile():
                    # libva-drm2 shares the identical libva2 copyright file.
                    lic_name = "libva2-copyright.txt" if pkg["name"] == "libva-drm2" else f"{pkg['name']}-copyright.txt"
                    src = tf.extractfile(member)
                    with open(os.path.join(out_lic_dir, lic_name), "wb") as dst:
                        shutil.copyfileobj(src, dst)
                elif "/lib/" in f"/{name}" and any(base == s or base.startswith(s + ".") for s in pkg["sonames"]):
                    dest = os.path.join(out_lib_dir, base)
                    if member.issym():
                        if os.path.lexists(dest):
                            os.remove(dest)
                        os.symlink(os.path.basename(member.linkname), dest)
                    elif member.isfile():
                        src = tf.extractfile(member)
                        with open(dest, "wb") as dst:
                            shutil.copyfileobj(src, dst)
                        os.chmod(dest, 0o755)


def fetch_all(manifest_path, cache_dir, out_dir, lic_dir):
    with open(manifest_path, "r", encoding="utf-8") as fh:
        manifest = json.load(fh)
    max_glibc = manifest["abi_ceiling"]["glibc"]
    max_glibcxx = manifest["abi_ceiling"]["glibcxx"]
    deb_dir = os.path.join(cache_dir, "debs")
    os.makedirs(deb_dir, exist_ok=True)

    for arch, pkgs in manifest["packages"].items():
        arch_out = os.path.join(out_dir, arch)
        if os.path.exists(arch_out):
            shutil.rmtree(arch_out)
        os.makedirs(arch_out, exist_ok=True)
        print(f"=== {arch} ===")
        for pkg in pkgs:
            filename = os.path.basename(pkg["url"])
            deb_path = os.path.join(deb_dir, filename)
            if not os.path.isfile(deb_path):
                tmp = deb_path + ".part"
                try:
                    download_capped(pkg["url"], tmp, int(pkg["size"]))
                    os.replace(tmp, deb_path)
                finally:
                    if os.path.exists(tmp):
                        os.remove(tmp)
            actual = sha256_file(deb_path)
            if actual != pkg["sha256"]:
                os.remove(deb_path)
                raise RuntimeError(f"{filename}: sha256 mismatch {actual} != {pkg['sha256']}")
            extract_deb(deb_path, arch_out, lic_dir, pkg)
            for soname in pkg["sonames"]:
                so_path = os.path.join(arch_out, soname)
                if not os.path.exists(so_path):
                    raise RuntimeError(f"{filename}: missing expected {soname}")
                real_so = os.path.realpath(so_path)
                top_glibc, top_glibcxx, needed = check_abi(real_so, max_glibc, max_glibcxx)
                print(
                    f"  {soname}: GLIBC<={top_glibc or 'none'} "
                    f"GLIBCXX<={top_glibcxx or 'none'} NEEDED={needed}"
                )


def main():
    if len(sys.argv) != 5:
        print("usage: fetch_companion_libs.py <manifest.json> <cache-dir> <out-lib-dir> <out-lic-dir>", file=sys.stderr)
        return 2
    fetch_all(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
