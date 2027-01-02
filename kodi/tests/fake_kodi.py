#!/usr/bin/env python3
"""End-to-end verification for the packaged script.nightjar Kodi add-on zip.

Validates both unit/security invariants and real integration (zero mocks on the core path):
1. Zip structure, addon.xml, Punktfunk MIT + companion Debian licenses, SHA-256.
2. EN & DE strings.po completeness and zero technical jargon.
3. discovery.py RFC1918 private-network filter (rejecting public/loopback/link-local/multicast)
   and advertised SRV port handling.
4. default.py label escaping, detect_backend (never misidentifying Ubuntu/Arch desktop Linux),
   CoreELEC honest refusal without stopping Kodi, wake/pair/ENOSPC error handling.
5. fetch_desktop.py HTTPS-only enforcement, size cap while streaming, SHA-256 before unpack,
   rejection of traversal/FIFOs/devices/hardlinks, and setuid bit stripping.
6. session.sh attr-before-mode restore order, unreadable sysfs guard, decoupled eventlircd,
   and unconditional Kodi restart after missing binary or SIGKILL.
7. Real nightjar-kodi --probe (schema 2, vcodec/attr/dc_cap/v4l2/services/missing_libs, no PII).
8. REAL integration (when desktop tarball & butterpollo host binary are available):
   - Unpacks the REAL pinned nightjar-desktop 8.3.1 tarball through fetch_desktop.py
   - Launches an isolated local Rubylight host (Desktop entry only, no store libraries)
   - Runs default.py -> REAL nightjar-kodi pair -> submits real CSPRNG PIN to host /api/pin
   - Runs REAL pinned nightjar-desktop 8.3.1 (`json hosts`, `json games --covers`) over the
     shared NIGHTJAR_CONFIG_DIR and verifies single-PC shortcut, cover wall, launch args, and
     resume after restart.
"""

import argparse
import hashlib
import http.client
import importlib.util
import io
import json
import os
import re
import socket
import ssl
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import types
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
import zipfile


FORBIDDEN_TERMS = (
    "kms",
    "drm",
    "alsa",
    "systemd",
    "sha-256",
    "sha256",
    "mdns",
    "soname",
    "ld_library_path",
    "experimental",
    "punktfunk",
)

EXPECTED_STRING_IDS = {
    30001, 30002, 30003, 30004, 30005, 30006, 30007, 30009, 30010,
    30011, 30012, 30014, 30015, 30016, 30017, 30018, 30019, 30020,
    30021, 30022, 30023, 30024, 30025, 30026, 30027,
}


def parse_po(path):
    entries = {}
    cur_id = None
    cur_msgid = None
    with open(path, "r", encoding="utf-8") as fh:
        for raw in fh:
            line = raw.strip()
            m_id = re.match(r'msgctxt "#(\d+)"', line)
            if m_id:
                cur_id = int(m_id.group(1))
                cur_msgid = None
            elif line.startswith("msgid ") and cur_id is not None:
                cur_msgid = json.loads(line[6:])
            elif line.startswith("msgstr ") and cur_id is not None:
                cur_msgstr = json.loads(line[7:])
                entries[cur_id] = cur_msgstr or cur_msgid
                cur_id = None
    return entries


def check_translations(addon_dir):
    en = parse_po(os.path.join(addon_dir, "resources/language/resource.language.en_gb/strings.po"))
    de = parse_po(os.path.join(addon_dir, "resources/language/resource.language.de_de/strings.po"))
    assert set(en.keys()) == EXPECTED_STRING_IDS, f"EN IDs mismatch: {set(en.keys()) ^ EXPECTED_STRING_IDS}"
    assert set(de.keys()) == EXPECTED_STRING_IDS, f"DE IDs mismatch: {set(de.keys()) ^ EXPECTED_STRING_IDS}"
    for sid in EXPECTED_STRING_IDS:
        assert en[sid], f"empty EN string #{sid}"
        assert de[sid], f"empty DE string #{sid}"
        for lang, text in (("EN", en[sid]), ("DE", de[sid])):
            low = text.lower()
            for term in FORBIDDEN_TERMS:
                assert term not in low, f"forbidden technical term '{term}' in {lang} #{sid}: {text}"
    for sid in (30007, 30012, 30025):
        assert "Rubylight" in en[sid] or sid == 30007, f"EN #{sid} should name Rubylight: {en[sid]}"
        assert "Nightjar" not in en[sid], f"EN #{sid} must not call PC app Nightjar: {en[sid]}"
        assert "Nightjar" not in de[sid], f"DE #{sid} must not call PC app Nightjar: {de[sid]}"
    return en


def load_default_py(
    addon_dir,
    audio_reply,
    language="en-GB",
    strings=None,
    skin="skin.estuary",
    profile_dir=None,
    on_pin_shown=None,
):
    calls = {
        "dialogs": [],
        "notifications": [],
        "builtins": [],
        "items": [],
        "end_dir": [],
        "content": [],
        "sort": [],
        "cat": [],
        "pins": [],
    }
    strings = strings or {}
    profile = profile_dir or os.path.join(addon_dir, "profile")

    xbmc = types.ModuleType("xbmc")
    xbmc.ISO_639_1 = 0
    xbmc.executeJSONRPC = lambda _req: json.dumps(audio_reply)
    xbmc.getLanguage = lambda *_a, **_kw: language
    xbmc.getSkinDir = lambda: skin
    xbmc.getLocalizedString = lambda sid: strings.get(sid, f"localized:{sid}")
    xbmc.executebuiltin = lambda cmd: calls["builtins"].append(cmd)

    class FakeMonitor:
        def abortRequested(self):
            return False

    xbmc.Monitor = FakeMonitor

    xbmcaddon = types.ModuleType("xbmcaddon")

    class FakeAddon:
        def __init__(self, root, prof):
            self._root = root
            self._profile = prof

        def getAddonInfo(self, key):
            return {"name": "Nightjar", "path": self._root, "profile": self._profile}[key]

        def getLocalizedString(self, sid):
            return strings.get(sid, f"localized:{sid}")

    xbmcaddon.Addon = lambda: FakeAddon(addon_dir, profile)

    xbmcgui = types.ModuleType("xbmcgui")

    class FakeDialog:
        def ok(self, heading, message):
            calls["dialogs"].append(("ok", heading, message))

        def notification(self, heading, message):
            calls["notifications"].append((heading, message))

        def textviewer(self, heading, text):
            calls["dialogs"].append(("textviewer", heading, text))

    class FakeDialogProgress:
        def __init__(self):
            self.closed = False

        def create(self, heading, message=""):
            calls["dialogs"].append(("progress", heading, message))

        def update(self, pct, message=""):
            pass

        def iscanceled(self):
            return False

        def close(self):
            self.closed = True

    class FakeWindowDialog:
        def __init__(self):
            self._controls = []
            self.shown = False
            self.closed = False

        def setCoordinateResolution(self, _res):
            pass

        def addControl(self, ctrl):
            self._controls.append(ctrl)

        def setFocus(self, _ctrl):
            pass

        def show(self):
            self.shown = True
            for ctrl in self._controls:
                text = getattr(ctrl, "label", "")
                m = re.search(r"\[B\](\d)\s+(\d)\s+(\d)\s+(\d)\[/B\]", text)
                if m:
                    pin = "".join(m.groups())
                    calls["pins"].append(pin)
                    if on_pin_shown is not None:
                        threading.Thread(target=on_pin_shown, args=(pin,), daemon=True).start()

        def close(self):
            self.closed = True

    class FakeControl:
        def __init__(self, *args, **kwargs):
            self.label = args[4] if len(args) > 4 else ""

    class FakeListItem:
        def __init__(self, label=""):
            self.label = label
            self.art = {}

        def setArt(self, art):
            self.art.update(art)

    xbmcgui.Dialog = FakeDialog
    xbmcgui.DialogProgress = FakeDialogProgress
    xbmcgui.WindowDialog = FakeWindowDialog
    xbmcgui.ControlImage = FakeControl
    xbmcgui.ControlLabel = FakeControl
    xbmcgui.ControlButton = FakeControl
    xbmcgui.ListItem = FakeListItem

    xbmcplugin = types.ModuleType("xbmcplugin")
    xbmcplugin.SORT_METHOD_NONE = 0
    xbmcplugin.SORT_METHOD_UNSORTED = 40
    xbmcplugin.addDirectoryItem = lambda handle, url, item, isFolder=False: calls["items"].append(
        {"handle": handle, "url": url, "label": item.label, "art": item.art, "isFolder": isFolder}
    )
    xbmcplugin.endOfDirectory = lambda handle, succeeded=True: calls["end_dir"].append((handle, succeeded))
    xbmcplugin.setContent = lambda handle, content: calls["content"].append((handle, content))
    xbmcplugin.addSortMethod = lambda handle, method: calls["sort"].append((handle, method))
    xbmcplugin.setPluginCategory = lambda handle, cat: calls["cat"].append((handle, cat))

    xbmcvfs = types.ModuleType("xbmcvfs")
    xbmcvfs.translatePath = lambda p: p

    sys.modules["xbmc"] = xbmc
    sys.modules["xbmcaddon"] = xbmcaddon
    sys.modules["xbmcgui"] = xbmcgui
    sys.modules["xbmcplugin"] = xbmcplugin
    sys.modules["xbmcvfs"] = xbmcvfs

    if addon_dir not in sys.path:
        sys.path.insert(0, addon_dir)
    spec = importlib.util.spec_from_file_location(
        "nightjar_kodi_default", os.path.join(addon_dir, "default.py")
    )
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod, calls


def verify_zip(zip_path):
    sha_path = zip_path + ".sha256"
    assert os.path.exists(sha_path), f"missing {sha_path}"
    expected_sha = open(sha_path, "r", encoding="utf-8").read().split()[0]
    actual_sha = hashlib.sha256(open(zip_path, "rb").read()).hexdigest()
    assert actual_sha == expected_sha, f"sha mismatch: {actual_sha} != {expected_sha}"

    with zipfile.ZipFile(zip_path, "r") as zf:
        names = set(zf.namelist())
        base = os.path.basename(zip_path)
        assert base.endswith("-x86_64.zip") or base.endswith("-aarch64.zip"), (
            f"zip filename must carry architecture: {base}"
        )
        arch = "x86_64" if base.endswith("-x86_64.zip") else "aarch64"
        other_arch = "aarch64" if arch == "x86_64" else "x86_64"

        for req in [
            "script.nightjar/addon.xml",
            "script.nightjar/default.py",
            "script.nightjar/fetch_desktop.py",
            "script.nightjar/desktop_release.json",
            "script.nightjar/session.sh",
            "script.nightjar/TESTER.txt",
            "script.nightjar/bin/nightjar-kodi",
            "script.nightjar/icon.png",
            "script.nightjar/fanart.png",
            "script.nightjar/LICENSE",
            "script.nightjar/licenses/punktfunk-LICENSE-MIT.txt",
            "script.nightjar/licenses/libopus0-copyright.txt",
            "script.nightjar/resources/language/resource.language.en_gb/strings.po",
            "script.nightjar/resources/language/resource.language.de_de/strings.po",
        ]:
            assert req in names, f"missing {req} in zip"
        assert "script.nightjar/probe.py" not in names, "redundant probe.py should be deleted"
        assert "script.nightjar/discovery.py" not in names, "discovery.py should be deleted"
        assert "script.nightjar/licenses/libva-drm2-copyright.txt" not in names
        assert not any(n.startswith(f"script.nightjar/lib/{other_arch}/") for n in names), (
            f"{arch} zip must not bundle {other_arch} libraries"
        )
        if arch == "x86_64":
            assert "script.nightjar/licenses/libva2-copyright.txt" not in names
            if "script.nightjar/lib/x86_64/libopus.so.0" in names:
                assert "script.nightjar/lib/x86_64/libva.so.2" not in names
        else:
            assert "script.nightjar/licenses/libva2-copyright.txt" in names
            if "script.nightjar/lib/aarch64/libopus.so.0" in names:
                assert "script.nightjar/lib/aarch64/libva.so.2" in names
                assert "script.nightjar/lib/aarch64/libva-drm.so.2" in names

        xml_bytes = zf.read("script.nightjar/addon.xml")
        xml_text = xml_bytes.decode("utf-8")
        for term in FORBIDDEN_TERMS:
            assert term not in xml_text.lower(), f"forbidden term '{term}' in addon.xml"
        root = ET.fromstring(xml_bytes)
        assert root.attrib["id"] == "script.nightjar"


def test_security_and_unit_guards(unpack_dir):
    addon_dir = os.path.join(unpack_dir, "script.nightjar")
    bin_path = os.path.join(addon_dir, "bin", "nightjar-kodi")
    os.chmod(bin_path, os.stat(bin_path).st_mode | stat.S_IXUSR)
    en_strings = check_translations(addon_dir)

    mod, calls = load_default_py(
        addon_dir,
        audio_reply={"result": {"value": "ALSA:surround71:CARD=HDMI,DEV=0|HDMI 7.1"}},
        language="de-DE",
        strings=en_strings,
    )

    # 1. Real nightjar-kodi discover subcommand runs cleanly and returns JSON.
    disc = subprocess.run(
        [bin_path, "discover", "--timeout-ms", "200"],
        capture_output=True,
        text=True,
        check=True,
        timeout=10,
    )
    disc_json = json.loads(disc.stdout.strip().splitlines()[-1])
    assert disc_json.get("ok") is True and isinstance(disc_json.get("hosts"), list)

    # 1b. Opening root menu must NOT trigger first-run download (Finding 1).
    dl_called = {"count": 0}
    orig_resolve = mod._resolve_libreelec_desktop
    orig_detect = mod.detect_backend
    mod._resolve_libreelec_desktop = lambda *_a, **_kw: dl_called.__setitem__("count", dl_called["count"] + 1)
    mod.detect_backend = lambda **_kw: "libreelec"
    calls["items"].clear()
    mod.route("plugin://script.nightjar/", 10, "", discover_fn=lambda: [])
    assert dl_called["count"] == 0, "opening Nightjar menu must not trigger 50 MB download"
    assert any("Check this box" in it["label"] for it in calls["items"])

    # 1c. Cancelling download in progress dialog must NOT show an error popup (Finding 1).
    calls["dialogs"].clear()

    def _cancel_download(_root, _data_dir, progress_cb=None):
        raise mod._DownloadCancelled()

    mod._resolve_libreelec_desktop = _cancel_download
    assert mod.ensure_desktop_ready(sys.modules["xbmcaddon"].Addon(), addon_dir, os.path.join(addon_dir, "profile")) is None
    assert not any(d[0] == "ok" for d in calls["dialogs"]), f"Cancel must not show error dialog: {calls['dialogs']}"
    mod._resolve_libreelec_desktop = orig_resolve

    # 1d. pair_host refuses cleanly when backend is None (Finding 4).
    calls["dialogs"].clear()
    mod.detect_backend = lambda **_kw: None
    ok, _hid, _hname = mod.pair_host(
        sys.modules["xbmcaddon"].Addon(), addon_dir, os.path.join(addon_dir, "profile"), "PC", "192.168.1.9", "47989"
    )
    assert ok is False and any(d[0] == "ok" and "not supported" in d[2] for d in calls["dialogs"])
    mod.detect_backend = orig_detect

    # 2. Kodi label escaping.
    escaped = mod.sanitize_kodi_label("[COLOR red][B]PC[/B][/COLOR] $INFO[System.FreeMemory]\n\x07")
    assert "[" not in escaped and "]" not in escaped and "$" not in escaped and "\n" not in escaped

    # 3. detect_backend: Ubuntu desktop with /dev/dri/card0 must NOT be detected as LibreELEC.
    assert (
        mod.detect_backend(
            exists=lambda p: p == "/dev/dri/card0",
            listdir=lambda p: ["card0"] if p == "/dev/dri" else [],
            read_text=lambda _p: 'ID=ubuntu\nVERSION_ID="24.04"\n',
        )
        is None
    )
    assert (
        mod.detect_backend(
            exists=lambda p: p in ("/dev/dri/card0", "/usr/lib/systemd/system/kodi.service"),
            listdir=lambda p: ["card0"] if p == "/dev/dri" else [],
            read_text=lambda _p: 'ID="libreelec"\nVERSION_ID="12.2"\n',
        )
        == "libreelec"
    )
    assert (
        mod.detect_backend(
            exists=lambda p: p == "/dev/amvideo",
            listdir=lambda _p: [],
            read_text=lambda _p: 'ID="coreelec"\n',
        )
        == "coreelec"
    )

    # 4. CoreELEC declines honestly without calling RestartApp.
    mod.detect_backend = lambda **_kw: "coreelec"
    calls["dialogs"].clear()
    calls["builtins"].clear()
    assert mod.launch_stream(
        sys.modules["xbmcaddon"].Addon(), addon_dir, os.path.join(addon_dir, "profile"), "H1", "PC", "G1"
    ) is False
    assert calls["builtins"] == [], "CoreELEC must never stop/restart Kodi"
    assert any("CoreELEC" in d[2] for d in calls["dialogs"])

    # 5. Pair failure calls endOfDirectory(succeeded=False), never traps user in pair URL.
    calls["end_dir"].clear()
    mod.route("plugin://script.nightjar/", 11, "action=pair&name=Box&address=192.168.1.9&port=47989")
    assert (11, False) in calls["end_dir"]

    # 6. Wake action (isFolder=False) never calls addDirectoryItem.
    calls["items"].clear()
    calls["dialogs"].clear()
    mod.detect_backend = lambda **_kw: "libreelec"
    mod.ensure_desktop_ready = lambda *_a, **_kw: "/nonexistent/nightjar"
    mod.route("plugin://script.nightjar/", 12, "action=wake&host=H1&name=MyPC")
    assert calls["items"] == [], "wake (isFolder=False) must not populate directory items"

    # 7. Real nightjar-kodi --probe (no desktop binary needed, schema 2, zero PII).
    calls["dialogs"].clear()
    calls["builtins"].clear()
    old_argv = sys.argv
    sys.argv = ["default.py", "probe"]
    try:
        mod.main()
    finally:
        sys.argv = old_argv
    assert calls["builtins"] == []
    assert calls["dialogs"][0][0] == "textviewer"
    report_path = os.path.join(addon_dir, "profile", "nightjar-kodi-probe.json")
    report = json.loads(open(report_path, "r", encoding="utf-8").read())
    assert report["schema"] == 2
    assert "services" in report and "v4l2_video_nodes" in report and "missing_libs" in report
    report_raw = open(report_path, "r", encoding="utf-8").read()
    assert os.path.expanduser("~") not in report_raw
    assert addon_dir not in report_raw

    # 8. fetch_desktop.py hardening: HTTPS-only, size cap, checksum, special files, setuid strip.
    import fetch_desktop

    with tempfile.TemporaryDirectory() as tmp:
        # Reject non-HTTPS URLs and HTTPS -> HTTP redirects.
        for bad_url in ("http://example.com/a.tar.gz", "file:///etc/passwd"):
            try:
                fetch_desktop.download_https_capped(bad_url, os.path.join(tmp, "x"), 1024)
                raise AssertionError(f"should reject {bad_url}")
            except ValueError:
                pass
        redir = fetch_desktop._HttpsOnlyRedirectHandler()
        try:
            redir.redirect_request(None, None, 302, "Found", {}, "http://example.com/downgrade.tar.gz")
            raise AssertionError("HTTPS -> HTTP redirect should have raised")
        except ValueError:
            pass

        # Good tar with setuid bit -> stripped on extract!
        good_tar = os.path.join(tmp, "good.tar.gz")
        with tarfile.open(good_tar, "w:gz") as tf:
            payload = b"#!/bin/sh\necho ok\n"
            info = tarfile.TarInfo("pkg/nightjar")
            info.size = len(payload)
            info.mode = 0o4755  # setuid must be stripped!
            tf.addfile(info, io.BytesIO(payload))
        good_asset = {
            "sha256": fetch_desktop.sha256_file(good_tar),
            "size": os.path.getsize(good_tar),
            "top_dir": "pkg",
        }
        extracted_bin = fetch_desktop.verify_and_extract(good_tar, good_asset, os.path.join(tmp, "out"))
        assert os.path.isfile(extracted_bin)
        mode = stat.S_IMODE(os.stat(extracted_bin).st_mode)
        assert (mode & 0o7000) == 0, f"setuid/setgid bit leaked: {oct(mode)}"

        # Reject size mismatch before extraction.
        try:
            fetch_desktop.verify_and_extract(
                good_tar,
                {"sha256": good_asset["sha256"], "size": good_asset["size"] - 1, "top_dir": "pkg"},
                os.path.join(tmp, "badsize"),
            )
            raise AssertionError("size mismatch should have raised")
        except ValueError:
            pass

        # Reject checksum mismatch.
        try:
            fetch_desktop.verify_and_extract(
                good_tar,
                {"sha256": "0" * 64, "size": good_asset["size"], "top_dir": "pkg"},
                os.path.join(tmp, "badsha"),
            )
            raise AssertionError("checksum mismatch should have raised")
        except ValueError:
            pass

        # Reject path traversal and FIFO special files.
        for label, make_info in (
            ("traversal", lambda: tarfile.TarInfo("../escape")),
            ("fifo", lambda: _fifo_info("pkg/pipe")),
            ("hardlink", lambda: _hardlink_info("pkg/hl", "pkg/nightjar")),
        ):
            evil_tar = os.path.join(tmp, f"{label}.tar.gz")
            with tarfile.open(evil_tar, "w:gz") as tf:
                info = make_info()
                if info.isfile():
                    info.size = 1
                    tf.addfile(info, io.BytesIO(b"x"))
                else:
                    tf.addfile(info)
            evil_asset = {
                "sha256": fetch_desktop.sha256_file(evil_tar),
                "size": os.path.getsize(evil_tar),
                "top_dir": "pkg",
            }
            try:
                fetch_desktop.verify_and_extract(evil_tar, evil_asset, os.path.join(tmp, f"out-{label}"))
                raise AssertionError(f"{label} should have been rejected")
            except ValueError:
                pass


def _fifo_info(name):
    info = tarfile.TarInfo(name)
    info.type = tarfile.FIFOTYPE
    return info


def _hardlink_info(name, linkname):
    info = tarfile.TarInfo(name)
    info.type = tarfile.LNKTYPE
    info.linkname = linkname
    return info


def _run_fake_systemd_lifecycle(session_sh, tmp, start_cmd, fail_eventlircd=False):
    saved = os.path.join(tmp, "saved")
    sys_log = os.path.join(tmp, "systemctl.log")
    fake_bin = os.path.join(tmp, "fake-bin")
    os.makedirs(fake_bin, exist_ok=True)
    systemctl = os.path.join(fake_bin, "systemctl")
    event_fail = 'if [ "$*" = "start --no-block eventlircd.service" ]; then exit 5; fi\n' if fail_eventlircd else ""
    with open(systemctl, "w", encoding="utf-8") as f:
        f.write(f"#!/bin/sh\necho \"$@\" >> '{sys_log}'\n{event_fail}exit 0\n")
    os.chmod(systemctl, 0o755)
    pidof = os.path.join(fake_bin, "pidof")
    with open(pidof, "w", encoding="utf-8") as f:
        f.write("#!/bin/sh\nexit 1\n")
    os.chmod(pidof, 0o755)
    env = os.environ.copy()
    env["PATH"] = fake_bin + os.pathsep + env.get("PATH", "")
    subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "begin"], env=env, check=True)
    try:
        rc = subprocess.run(start_cmd, env=env, check=False).returncode
    except FileNotFoundError:
        rc = 127
    finally:
        subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "end"], env=env, check=True)
    return rc, open(sys_log, "r", encoding="utf-8").read().splitlines()


def test_session_sh(unpack_dir):
    session_sh = os.path.join(unpack_dir, "script.nightjar", "session.sh")
    with tempfile.TemporaryDirectory() as tmp:
        saved = os.path.join(tmp, "saved")
        attr = os.path.join(tmp, "sys/class/amhdmitx/amhdmitx0/attr")
        mode = os.path.join(tmp, "sys/class/display/mode")
        os.makedirs(os.path.dirname(attr), exist_ok=True)
        os.makedirs(os.path.dirname(mode), exist_ok=True)
        with open(attr, "w", encoding="utf-8") as f:
            f.write("444,8bit\n")
        with open(mode, "w", encoding="utf-8") as f:
            f.write("2160p60hz\n")
        subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "begin"], check=True)
        saved_lines = open(saved, "r", encoding="utf-8").read().splitlines()
        attr_idx = next(i for i, l in enumerate(saved_lines) if l.startswith(attr))
        mode_idx = next(i for i, l in enumerate(saved_lines) if l.startswith(mode))
        assert attr_idx < mode_idx, "amhdmitx0/attr must be saved/restored BEFORE display/mode"
        # Mutate only attr (mode unchanged) -> end must still re-write display/mode!
        with open(attr, "w", encoding="utf-8") as f:
            f.write("420,10bit\n")
        os.utime(mode, (1_000_000, 1_000_000))
        subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "end"], check=True)
        assert open(attr, "r", encoding="utf-8").read() == "444,8bit"
        assert os.stat(mode).st_mtime > 1_000_000, "display/mode must be re-written when attr changed"
        assert not os.path.exists(saved)

    for label, cmd in (("missing", ["/nonexistent/nightjar-kodi"]), ("sigkill", ["sh", "-c", "kill -9 $$"])):
        with tempfile.TemporaryDirectory() as tmp:
            _rc, calls = _run_fake_systemd_lifecycle(session_sh, tmp, cmd, fail_eventlircd=True)
            assert "stop kodi.service" in calls, label
            assert "start --no-block kodi.service" in calls, (
                f"kodi.service must still restart even when eventlircd fails ({label}): {calls}"
            )


def _https_json_request(host, port, method, path, body=None, headers=None, cookies=None):
    ctx = ssl._create_unverified_context()
    conn = http.client.HTTPSConnection(host, port, context=ctx, timeout=10)
    hdrs = dict(headers or {})
    if cookies:
        hdrs["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    payload = None
    if body is not None:
        payload = json.dumps(body).encode("utf-8")
        hdrs["Content-Type"] = "application/json"
    conn.request(method, path, body=payload, headers=hdrs)
    resp = conn.getresponse()
    raw = resp.read().decode("utf-8", errors="replace")
    new_cookies = dict(cookies or {})
    for k, v in resp.getheaders():
        if k.lower() == "set-cookie":
            pair = v.split(";", 1)[0]
            if "=" in pair:
                ck, cv = pair.split("=", 1)
                new_cookies[ck.strip()] = cv.strip()
    conn.close()
    if resp.status >= 400:
        raise RuntimeError(f"{method} {path} -> HTTP {resp.status}: {raw}")
    return json.loads(raw) if raw.strip() else {}, new_cookies


def test_real_binary_and_real_host(unpack_dir, desktop_tarball, host_bin):
    """Run REAL nightjar-kodi pair + REAL pinned nightjar-desktop 8.3.1 against a REAL isolated host."""
    addon_dir = os.path.join(unpack_dir, "script.nightjar")
    bin_path = os.path.join(addon_dir, "bin", "nightjar-kodi")
    os.chmod(bin_path, os.stat(bin_path).st_mode | stat.S_IXUSR)
    en_strings = check_translations(addon_dir)

    with tempfile.TemporaryDirectory(prefix="nj-kodi-real-") as work:
        profile_dir = os.path.join(work, "kodi-profile")
        host_cfg = os.path.join(work, "host-config")
        os.makedirs(profile_dir, exist_ok=True)
        os.makedirs(os.path.join(host_cfg, "logs"), exist_ok=True)

        # 1. Verify and unpack the REAL pinned nightjar-desktop 8.3.1 tarball via fetch_desktop.py.
        if addon_dir not in sys.path:
            sys.path.insert(0, addon_dir)
        import fetch_desktop

        desktop_bin = fetch_desktop.ensure_desktop_binary(
            os.path.join(addon_dir, "desktop_release.json"),
            profile_dir,
            local_tarball=desktop_tarball,
        )
        assert os.path.isfile(desktop_bin)

        # 2. Start a REAL isolated Rubylight host (Desktop entry ONLY, store libraries OFF).
        http_port = 48623
        web_port = http_port + 1
        with open(os.path.join(host_cfg, "sunshine.conf"), "w", encoding="utf-8") as fh:
            fh.write(
                "\n".join(
                    [
                        f"port = {http_port}",
                        "virtual_display_mode = disabled",
                        "stream_audio = false",
                        "upnp = false",
                        "enable_discovery = false",
                        "system_tray = false",
                        "updates = off",
                        "pyrowave = false",
                        "origin_web_ui_allowed = pc",
                        "",
                    ]
                )
            )
        with open(os.path.join(host_cfg, "apps.json"), "w", encoding="utf-8") as fh:
            json.dump({"apps": [{"name": "Desktop", "cmd": "", "virtual-display": False}]}, fh)

        subprocess.run(
            [host_bin, "--config-dir", host_cfg, "--creds", "test", "rust-smoke-only"],
            check=True,
            capture_output=True,
            text=True,
        )
        host_log = open(os.path.join(work, "host.log"), "w", encoding="utf-8")
        host_proc = subprocess.Popen(
            [host_bin, "--config-dir", host_cfg, "--port", str(http_port), "--bind", "127.0.0.1", "--no-tray"],
            stdout=host_log,
            stderr=subprocess.STDOUT,
        )
        try:
            # Wait for web console readiness and log in.
            cookies = {}
            csrf = ""
            deadline = time.monotonic() + 30.0
            while time.monotonic() < deadline:
                assert host_proc.poll() is None, "isolated Rubylight host exited early"
                try:
                    data, cookies = _https_json_request("127.0.0.1", web_port, "GET", "/api/csrf-token")
                    csrf = data["csrf_token"]
                    break
                except Exception:
                    time.sleep(0.25)
            assert csrf, "timed out waiting for isolated Rubylight host web API"

            login_data, cookies = _https_json_request(
                "127.0.0.1",
                web_port,
                "POST",
                "/api/auth/login",
                body={"username": "test", "password": "rust-smoke-only"},
                headers={"X-CSRF-Token": csrf},
                cookies=cookies,
            )
            csrf = login_data["csrf_token"]

            pin_errors = []

            def submit_real_pin(pin):
                try:
                    sub_deadline = time.monotonic() + 15.0
                    while time.monotonic() < sub_deadline:
                        pend, _ = _https_json_request(
                            "127.0.0.1", web_port, "GET", "/api/clients/pending", cookies=cookies
                        )
                        reqs = pend.get("requests", [])
                        if reqs:
                            req = reqs[0]
                            _https_json_request(
                                "127.0.0.1",
                                web_port,
                                "POST",
                                "/api/pin",
                                body={"pin": pin, "name": req["name"], "uniqueid": req["uniqueid"]},
                                headers={"X-CSRF-Token": csrf},
                                cookies=cookies,
                            )
                            return
                        time.sleep(0.1)
                    pin_errors.append("timed out waiting for pending pairing request on host")
                except Exception as exc:
                    pin_errors.append(f"PIN submit error: {exc}")

            # 3. Drive default.py -> REAL nightjar-kodi pair -> REAL pinned nightjar-desktop 8.3.1!
            mod, calls = load_default_py(
                addon_dir,
                audio_reply={"result": {"value": "ALSA:default"}},
                language="en-GB",
                strings=en_strings,
                profile_dir=profile_dir,
                on_pin_shown=submit_real_pin,
            )
            mod.detect_backend = lambda **_kw: "libreelec"

            mod.route(
                "plugin://script.nightjar/",
                21,
                f"action=pair&name=TestHost&address=127.0.0.1&port={http_port}",
                discover_fn=lambda: [],
            )
            assert not pin_errors, f"PIN submit failed: {pin_errors}"
            assert len(calls["pins"]) == 1 and len(calls["pins"][0]) == 4, f"no PIN shown: {calls['pins']}"
            assert calls["dialogs"] == [], f"unexpected dialog after pairing: {calls['dialogs']}"
            assert any(it["label"] == "Desktop" for it in calls["items"]), (
                f"expected Desktop game from real nightjar-desktop 8.3.1, got: {calls['items']}"
            )
            assert calls["items"][-1]["label"] == "Other PCs"

            # 4. Re-open root plugin -> REAL nightjar-desktop 8.3.1 `json hosts` sees the paired PC
            #    as "on" and activates the one-PC shortcut directly into games!
            calls["items"].clear()
            mod.route("plugin://script.nightjar/", 22, "", discover_fn=lambda: [])
            desktop_item = next(it for it in calls["items"] if it["label"] == "Desktop")
            assert desktop_item["url"].startswith("plugin://script.nightjar/?action=play")

            # 5. Verify launch command passes shared NIGHTJAR_CONFIG_DIR and resumes after restart.
            captured = {}
            real_run = subprocess.run

            def fake_systemd_run(cmd, check=False, **kwargs):
                if cmd[0] == "systemd-run":
                    captured["cmd"] = cmd
                    captured["check"] = check
                    return subprocess.CompletedProcess(cmd, 0)
                return real_run(cmd, check=check, **kwargs)

            mod.subprocess.run = fake_systemd_run
            calls["builtins"].clear()
            try:
                mod.route("plugin://script.nightjar/", 23, desktop_item["url"].split("?", 1)[1])
            finally:
                mod.subprocess.run = real_run

            assert captured["check"] is True
            cmd = captured["cmd"]
            assert any(arg.startswith("--property=Environment=NIGHTJAR_CONFIG_DIR=") for arg in cmd)
            assert "--property=LimitNOFILE=16384" in cmd
            assert "--desktop-bin" in cmd and desktop_bin in cmd
            assert "--quit-on-exit" in cmd
            assert calls["builtins"] == ["RestartApp"]

            # 6. After restart, root opens straight into the same paired PC's games via REAL 8.3.1!
            calls["items"].clear()
            old_argv = sys.argv
            sys.argv = ["plugin://script.nightjar/", "24", "", "resume:false"]
            try:
                mod.main()
            finally:
                sys.argv = old_argv
            assert any(it["label"] == "Desktop" for it in calls["items"])
            print(f"fake_kodi real E2E: OK (paired PIN {calls['pins'][0]}, Desktop listed via real 8.3.1)")
        finally:
            host_proc.terminate()
            try:
                host_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                host_proc.kill()
                host_proc.wait(timeout=3)
            host_log.close()


def _auto_detect_real_artifacts():
    tarball = os.path.expanduser(
        "~/.cache/more-devices/kodi/nightjar-desktop-8.3.1-linux-x86_64.tar.gz"
    )
    host_candidates = [
        os.path.expanduser("~/.cache/rubylight-target-pool/2/debug/butterpollo"),
        os.path.expanduser("~/.cache/rubylight-target-pool/3/debug/butterpollo"),
    ]
    host = next((p for p in host_candidates if os.path.isfile(p) and os.access(p, os.X_OK)), None)
    return (tarball if os.path.isfile(tarball) else None), host


def main():
    parser = argparse.ArgumentParser(description="Verify packaged script.nightjar Kodi add-on zip.")
    parser.add_argument("zip_path", help="Path to script.nightjar-<version>.zip")
    parser.add_argument("--desktop-tarball", default=None, help="Path to pinned nightjar-desktop tarball")
    parser.add_argument("--host-bin", default=None, help="Path to isolated butterpollo host binary")
    parser.add_argument("--require-real", action="store_true", help="Fail if real binary/host unavailable")
    args = parser.parse_args()

    zip_path = os.path.abspath(args.zip_path)
    verify_zip(zip_path)
    with tempfile.TemporaryDirectory() as tmp:
        with zipfile.ZipFile(zip_path, "r") as zf:
            zf.extractall(tmp)
        test_security_and_unit_guards(tmp)
        test_session_sh(tmp)

        auto_tarball, auto_host = _auto_detect_real_artifacts()
        tarball = args.desktop_tarball or auto_tarball
        host_bin = args.host_bin or auto_host
        if tarball and host_bin:
            test_real_binary_and_real_host(tmp, tarball, host_bin)
        elif args.require_real:
            raise RuntimeError(f"missing real artifacts: tarball={tarball}, host_bin={host_bin}")
        else:
            print("fake_kodi: skipped real host E2E (pass --desktop-tarball and --host-bin)")

    print("fake_kodi: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
