#!/usr/bin/env python3
"""Tests for gen_webos_repo.py (webOS Homebrew Channel repository generator)."""

from __future__ import annotations

import contextlib
import fnmatch
import hashlib
import io
import json
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
CLIENT_DIR = SCRIPTS_DIR.parent
PACKAGE_DIR = CLIENT_DIR / "protocol" / "webos" / "package"
sys.path.insert(0, str(SCRIPTS_DIR))
import gen_webos_repo  # noqa: E402


class GenWebosRepoTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def build_sample_ipk(
        self, version: str = "7.2.0", binary: bytes = b"\x7fELFdummy-webos-binary", app: str = gen_webos_repo.APP
    ) -> Path:
        dummy_bin = self.root / "nightjar"
        dummy_bin.write_bytes(binary)
        out_dir = self.root / "pkg"
        subprocess.run(
            [
                sys.executable,
                str(SCRIPTS_DIR / "package-webos.py"),
                "--binary",
                str(dummy_bin),
                "--package-dir",
                str(PACKAGE_DIR),
                *(["--variant", str(PACKAGE_DIR / "root")] if app == gen_webos_repo.ROOT_APP else []),
                "--version",
                version,
                "--out",
                str(out_dir),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        return out_dir / gen_webos_repo.package_name(app, version)

    def package(self, ipk: Path, ending: str = "", **urls: str) -> gen_webos_repo.Package:
        urls = {
            "ipk_url": f"https://example.com/{ipk.name}",
            "icon_url": f"https://example.com/icon{ending}.png",
            "manifest_url": f"https://example.com/manifest{ending}.json",
        } | urls
        return gen_webos_repo.Package(ipk, **urls)

    def test_package_has_reproducible_catalog_paths(self):
        ipk = self.build_sample_ipk().read_bytes()
        self.assertEqual(self.build_sample_ipk().read_bytes(), ipk)
        # Catalog readers look up these exact names without normalizing "./".
        app = "usr/palm/applications/com.butterpollo.nightjar"
        for member, path in (("control.tar.gz", "control"), ("data.tar.gz", f"{app}/appinfo.json")):
            archive = gen_webos_repo.extract_ar_member(ipk, member)
            with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
                self.assertTrue(tar.getmember(path).isfile())
                self.assertFalse(any(name == "." or name.startswith("./") for name in tar.getnames()))

    def test_generates_repo_manifest_and_icon_from_packaged_ipk(self):
        ipk = self.build_sample_ipk("7.2.0")
        expected_sha = hashlib.sha256(ipk.read_bytes()).hexdigest()
        out_dir = self.root / "pages-webos"
        ipk_url = "https://github.com/RamazanKara/nightjar/releases/download/v7.2.0/com.butterpollo.nightjar_7.2.0_arm.ipk"
        icon_url = "https://ramazankara.github.io/nightjar/webos/icon.png"
        manifest_url = "https://ramazankara.github.io/nightjar/webos/manifest.json"

        package = self.package(ipk, ipk_url=ipk_url, icon_url=icon_url, manifest_url=manifest_url)
        written = gen_webos_repo.write_repo([package], out_dir, expected_version="7.2.0")
        self.assertEqual(sorted(path.name for path in written), ["icon.png", "manifest.json", "repo.json"])

        repo_file = out_dir / "repo.json"
        repo = json.loads(repo_file.read_text(encoding="utf-8"))
        manifest = json.loads((out_dir / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(repo["paging"], {"page": 1, "count": 1, "maxPage": 1, "itemsTotal": 1})
        self.assertEqual(len(repo["packages"]), 1)

        pkg = repo["packages"][0]
        self.assertEqual(pkg["id"], "com.butterpollo.nightjar")
        self.assertEqual(pkg["title"], "Nightjar")
        self.assertEqual(pkg["iconUri"], icon_url)
        self.assertEqual(pkg["manifestUrl"], manifest_url)
        self.assertEqual(pkg["manifest"], manifest)

        self.assertEqual(manifest["id"], "com.butterpollo.nightjar")
        self.assertEqual(manifest["version"], "7.2.0")
        self.assertEqual(manifest["type"], "native")
        self.assertEqual(manifest["title"], "Nightjar")
        self.assertEqual(manifest["iconUri"], icon_url)
        self.assertEqual(manifest["ipkUrl"], ipk_url)
        self.assertEqual(manifest["ipkHash"], {"sha256": expected_sha})
        self.assertFalse(manifest["rootRequired"])
        self.assertEqual((out_dir / "icon.png").read_bytes(), (PACKAGE_DIR / "icon_large.png").read_bytes())
        self.assertNotIn(b"\r", repo_file.read_bytes())

    def test_nightjar_root_is_an_app_of_its_own_beside_the_other(self):
        every, rooted = self.build_sample_ipk(), self.build_sample_ipk(app=gen_webos_repo.ROOT_APP)
        out_dir = self.root / "pages-webos"
        arguments = []
        for ipk, ending in ((every, ""), (rooted, "-root")):
            package = self.package(ipk, ending)
            arguments += ["--ipk", str(package.ipk), "--ipk-url", package.ipk_url, "--icon-url", package.icon_url,
                          "--manifest-url", package.manifest_url]
        with contextlib.redirect_stdout(io.StringIO()):
            gen_webos_repo.main([*arguments, "--out-dir", str(out_dir), "--version", "7.2.0"])

        repo = json.loads((out_dir / "repo.json").read_text(encoding="utf-8"))
        self.assertEqual(repo["paging"], {"page": 1, "count": 2, "maxPage": 1, "itemsTotal": 2})
        self.assertEqual([(entry["id"], entry["title"], entry["manifest"]["rootRequired"]) for entry in repo["packages"]],
                         [("com.butterpollo.nightjar", "Nightjar", False),
                          ("com.butterpollo.nightjar.root", "Nightjar Root", True)])
        for entry, ipk, ending, icons in zip(repo["packages"], (every, rooted), ("", "-root"),
                                             (PACKAGE_DIR, PACKAGE_DIR / "root"), strict=True):
            manifest = json.loads((out_dir / f"manifest{ending}.json").read_text(encoding="utf-8"))
            self.assertEqual((entry["manifest"], entry["manifestUrl"]), (manifest, f"https://example.com/manifest{ending}.json"))
            self.assertEqual(manifest["ipkUrl"], f"https://example.com/{ipk.name}")
            self.assertEqual(manifest["ipkHash"], {"sha256": hashlib.sha256(ipk.read_bytes()).hexdigest()})
            self.assertEqual((out_dir / f"icon{ending}.png").read_bytes(), (icons / "icon_large.png").read_bytes())
        # What the variant does not name is the other app's: the program, the processor, the window.
        ours, theirs = (gen_webos_repo.read_ipk_metadata(ipk)[0] for ipk in (rooted, every))
        self.assertEqual({key for key in theirs if ours[key] != theirs[key]}, {"id", "title", "appDescription"})
        self.assertEqual(ours.keys(), theirs.keys())

    def test_no_guide_or_pattern_for_the_app_for_every_tv_finds_nightjar_root(self):
        """Up to 8.3.0 the guide says to install the file ending in _arm.ipk, and the scripts look for
        com.butterpollo.nightjar_*_arm.ipk."""
        every, rooted = (gen_webos_repo.package_name(app, "8.4.0") for app in (gen_webos_repo.APP, gen_webos_repo.ROOT_APP))
        self.assertEqual(every, "com.butterpollo.nightjar_8.4.0_arm.ipk")
        for pattern in ("*_arm.ipk", "com.butterpollo.nightjar_*_arm.ipk", "com.butterpollo.nightjar_*", "*_arm-webos44.ipk"):
            self.assertFalse(fnmatch.fnmatch(rooted, pattern), pattern)
        with self.assertRaisesRegex(ValueError, "no Nightjar app"):
            gen_webos_repo.package_name("com.example.tv", "8.4.0")

    def test_files_and_apps_never_take_each_others_place(self):
        every, rooted = self.build_sample_ipk(), self.build_sample_ipk(app=gen_webos_repo.ROOT_APP)
        out_dir = self.root / "pages-webos"
        for packages, fault in (
            ([self.package(every), self.package(rooted)], "two files have it"),
            ([self.package(every), self.package(every, "-root")], "same app"),
            ([self.package(every, manifest_url="https://example.com/repo.json")], "two files have it"),
            ([self.package(every, manifest_url="https://example.com/..")], "is no name"),
        ):
            with self.subTest(fault), self.assertRaisesRegex(ValueError, fault):
                gen_webos_repo.write_repo(packages, out_dir)
            self.assertFalse(out_dir.exists())
        one = ["--ipk", str(every), "--ipk-url", "https://example.com/a.ipk", "--icon-url", "https://example.com/i.png",
               "--manifest-url", "https://example.com/m.json", "--out-dir", str(out_dir)]
        with contextlib.redirect_stderr(io.StringIO()) as said, self.assertRaises(SystemExit):
            gen_webos_repo.main([*one, "--ipk", str(rooted)])
        self.assertIn("belong together", said.getvalue())

    def test_a_package_that_does_not_start_on_the_oldest_tvs_is_refused(self):
        def repo(binary: bytes, **options):
            return gen_webos_repo.package_entry(self.package(self.build_sample_ipk(binary=binary)), **options)

        old, new = b"\x7fELF\0GLIBC_2.4\0GLIBC_2.24\0", b"\x7fELF\0GLIBC_2.4\0GLIBC_2.28\0"
        repo(old, max_glibc="2.24")
        with self.assertRaisesRegex(ValueError, "needs glibc 2.28, above 2.24"):
            repo(new, max_glibc="2.24")
        repo(new, max_glibc="2.28")
        # 2.4 is older than 2.24, and a package that names none is not trusted.
        with self.assertRaisesRegex(ValueError, "above 2.4"):
            repo(old, max_glibc="2.4")
        with self.assertRaisesRegex(ValueError, "names no glibc version"):
            repo(b"\x7fELF", max_glibc="2.24")

    def test_rejects_version_mismatch_and_insecure_urls(self):
        ipk = self.build_sample_ipk("7.2.0")
        with self.assertRaisesRegex(ValueError, "does not match --version"):
            gen_webos_repo.package_entry(self.package(ipk), expected_version="7.2.1")
        with self.assertRaisesRegex(ValueError, "https://"):
            gen_webos_repo.package_entry(self.package(ipk, ipk_url="http://example.com/app.ipk"))

    def test_rejects_non_ar_input(self):
        bad = self.root / "bad.ipk"
        bad.write_bytes(b"not-an-ar-archive")
        with self.assertRaisesRegex(ValueError, "not an ar archive"):
            gen_webos_repo.read_ipk_metadata(bad)


if __name__ == "__main__":
    unittest.main()
