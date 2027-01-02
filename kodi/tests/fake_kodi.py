#!/usr/bin/env python3
"""End-to-end x86_64 test for the packaged script.nightjar Kodi add-on zip.

Validates:
1. Zip structure, addon.xml (pluginsource, EN/DE metadata), companion libs, licenses, SHA-256.
2. EN & DE strings.po completeness and zero technical jargon in player-facing texts.
3. mDNS _nvstream._tcp.local. response parsing in discovery.py.
4. Full fake-Kodi player flow: discover -> PIN dialog + pair -> games with covers ->
   launch (--kms --host --app --quit-on-exit --extra-lib-dir) -> crash (SIGKILL) ->
   reopen Kodi right back on the same PC's game list.
5. Headless nightjar-kodi --no-display --kodi-mock handshake + read-only probe privacy.
6. fetch_desktop.py checksum pinning, mismatch rejection, and path-traversal guard.
7. session.sh begin/end restoring sysfs and restarting Kodi/eventlircd on every exit path.
"""

import hashlib
import importlib.util
import io
import json
import os
import re
import socket
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import types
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


def parse_po(path):
    entries = {}
    cur_id = None
    cur_msgid = None
    cur_msgstr = None
    with open(path, "r", encoding="utf-8") as fh:
        for raw in fh:
            line = raw.strip()
            m_id = re.match(r'msgctxt "#(\d+)"', line)
            if m_id:
                cur_id = int(m_id.group(1))
                cur_msgid = None
                cur_msgstr = None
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
    expected = set(range(30001, 30029))
    assert set(en.keys()) == expected, f"EN IDs mismatch: {set(en.keys()) ^ expected}"
    assert set(de.keys()) == expected, f"DE IDs mismatch: {set(de.keys()) ^ expected}"
    for sid in expected:
        assert en[sid], f"empty EN string #{sid}"
        assert de[sid], f"empty DE string #{sid}"
        for lang, text in (("EN", en[sid]), ("DE", de[sid])):
            low = text.lower()
            for term in FORBIDDEN_TERMS:
                assert term not in low, f"forbidden technical term '{term}' in {lang} #{sid}: {text}"
    # PC app is Rubylight; never tell users to open Nightjar on the PC.
    for sid in (30007, 30012, 30025):
        assert "Rubylight" in en[sid] or sid == 30007, f"EN #{sid} should name Rubylight: {en[sid]}"
        assert "Nightjar" not in en[sid], f"EN #{sid} must not call PC app Nightjar: {en[sid]}"
        assert "Nightjar" not in de[sid], f"DE #{sid} must not call PC app Nightjar: {de[sid]}"
    return en


def load_default_py(addon_dir, audio_reply, language="en-GB", strings=None, skin="skin.estuary"):
    calls = {"dialogs": [], "builtins": [], "items": [], "end_dir": [], "content": [], "sort": [], "cat": []}
    strings = strings or {}

    xbmc = types.ModuleType("xbmc")
    xbmc.ISO_639_1 = 0
    xbmc.executeJSONRPC = lambda _req: json.dumps(audio_reply)
    xbmc.getLanguage = lambda *_a, **_kw: language
    xbmc.getSkinDir = lambda: skin
    xbmc.getLocalizedString = lambda sid: strings.get(sid, f"localized:{sid}")
    xbmc.executebuiltin = lambda cmd: calls["builtins"].append(cmd)

    xbmcaddon = types.ModuleType("xbmcaddon")

    class FakeAddon:
        def __init__(self, root, profile):
            self._root = root
            self._profile = profile

        def getAddonInfo(self, key):
            return {"name": "Nightjar", "path": self._root, "profile": self._profile}[key]

        def getLocalizedString(self, sid):
            return strings.get(sid, f"localized:{sid}")

    xbmcaddon.Addon = lambda: FakeAddon(addon_dir, os.path.join(addon_dir, "profile"))

    xbmcgui = types.ModuleType("xbmcgui")

    class FakeDialog:
        def ok(self, heading, message):
            calls["dialogs"].append(("ok", heading, message))

        def textviewer(self, heading, text):
            calls["dialogs"].append(("textviewer", heading, text))

    class FakeListItem:
        def __init__(self, label=""):
            self.label = label
            self.art = {}

        def setArt(self, art):
            self.art.update(art)

    xbmcgui.Dialog = FakeDialog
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
        for req in [
            "script.nightjar/addon.xml",
            "script.nightjar/default.py",
            "script.nightjar/probe.py",
            "script.nightjar/discovery.py",
            "script.nightjar/fetch_desktop.py",
            "script.nightjar/desktop_release.json",
            "script.nightjar/session.sh",
            "script.nightjar/TESTER.txt",
            "script.nightjar/bin/nightjar-kodi",
            "script.nightjar/icon.png",
            "script.nightjar/fanart.png",
            "script.nightjar/LICENSE",
            "script.nightjar/resources/media/pc.png",
            "script.nightjar/resources/media/pc-asleep.png",
            "script.nightjar/resources/media/search.png",
            "script.nightjar/resources/media/check.png",
            "script.nightjar/resources/media/other-pcs.png",
            "script.nightjar/resources/media/other-pcs-poster.png",
            "script.nightjar/resources/language/resource.language.en_gb/strings.po",
            "script.nightjar/resources/language/resource.language.de_de/strings.po",
            "script.nightjar/licenses/libopus0-copyright.txt",
            "script.nightjar/licenses/libva2-copyright.txt",
            "script.nightjar/licenses/libva-drm2-copyright.txt",
        ]:
            assert req in names, f"missing {req} in zip"

        # Companion libs bundled strictly under lib/<arch>/ if fetched into cache.
        if "script.nightjar/lib/aarch64/libopus.so.0" in names:
            assert "script.nightjar/lib/aarch64/libva.so.2" in names
            assert "script.nightjar/lib/aarch64/libva-drm.so.2" in names
            assert "script.nightjar/lib/x86_64/libopus.so.0" in names
            assert "script.nightjar/lib/x86_64/libva.so.2" not in names, (
                "x86_64 must keep LibreELEC's own libva"
            )

        xml_bytes = zf.read("script.nightjar/addon.xml")
        xml_text = xml_bytes.decode("utf-8")
        for term in FORBIDDEN_TERMS:
            assert term not in xml_text.lower(), f"forbidden term '{term}' in addon.xml"
        root = ET.fromstring(xml_bytes)
        assert root.attrib["id"] == "script.nightjar"
        py_req = root.find("./requires/import[@addon='xbmc.python']")
        assert py_req is not None and py_req.attrib["version"] == "3.0.0"
        ext = root.find("./extension[@point='xbmc.python.pluginsource']")
        assert ext is not None and ext.attrib["library"] == "default.py"


def build_synthetic_mdns_response(instance, hostname, ip):
    def enc(name):
        return b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\x00"

    service = "_nvstream._tcp.local"
    full = f"{instance}.{service}"
    ptr_rdata = enc(full)
    srv_rdata = struct.pack("!HHH", 0, 0, 47989) + enc(hostname)
    a_rdata = socket.inet_aton(ip)
    packet = struct.pack("!HHHHHH", 0, 0x8400, 0, 3, 0, 0)
    packet += enc(service) + struct.pack("!HHIH", 12, 1, 120, len(ptr_rdata)) + ptr_rdata
    packet += enc(full) + struct.pack("!HHIH", 33, 1, 120, len(srv_rdata)) + srv_rdata
    packet += enc(hostname) + struct.pack("!HHIH", 1, 1, 120, 4) + a_rdata
    return packet


def test_full_player_flow(unpack_dir):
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

    # Verify synthetic mDNS discovery parsing.
    import discovery

    pkt = build_synthetic_mdns_response("LivingRoomPC", "livingroom.local", "127.0.0.1")
    parsed_hosts = discovery.parse_mdns_response(pkt)
    assert len(parsed_hosts) == 1
    assert parsed_hosts[0]["name"] == "LivingRoomPC"
    assert parsed_hosts[0]["address"] == "127.0.0.1"

    # Step 1: Open root plugin -> discovers unpaired PC.
    paired = {"done": False}
    fake_cover = os.path.join(addon_dir, "icon.png")

    def fake_desktop_json(_root, _bin, args):
        if args == ["hosts"]:
            if not paired["done"]:
                return {"ok": True, "hosts": []}
            return {
                "ok": True,
                "hosts": [
                    {
                        "id": "HOST-1",
                        "name": "LivingRoomPC",
                        "state": "on",
                        "can_wake": True,
                    }
                ],
            }
        if args == ["games", "HOST-1", "--covers"]:
            return {
                "ok": True,
                "host": "HOST-1",
                "live": True,
                "games": [
                    {"id": 7, "uuid": "GAME-7", "name": "Amber Harbor", "cover": fake_cover},
                ],
            }
        return {"ok": False}

    mod.run_desktop_json = fake_desktop_json
    mod._cached_desktop_binary = lambda _r, _d: "/fake/desktop/nightjar"
    mod._resolve_libreelec_desktop = lambda _r, _d: "/fake/desktop/nightjar"
    mod.detect_backend = lambda **_kw: "libreelec"

    mod.route(
        "plugin://script.nightjar/",
        1,
        "",
        discover_fn=lambda: parsed_hosts,
    )
    assert any("LivingRoomPC" in it["label"] and "Ready to connect" in it["label"] for it in calls["items"])
    pair_url = next(it["url"] for it in calls["items"] if "action=pair" in it["url"])

    # Step 2: Select unpaired PC -> pairs and jumps straight into its games (no OK press).
    calls["items"].clear()
    calls["dialogs"].clear()
    seen_pin = {}

    def fake_pair(_addr, _port, pin):
        seen_pin["pin"] = pin
        paired["done"] = True
        return True, None

    mod.route(
        "plugin://script.nightjar/",
        2,
        pair_url.split("?", 1)[1],
        discover_fn=lambda: parsed_hosts,
        pair_fn=fake_pair,
    )
    assert len(seen_pin["pin"]) == 4 and seen_pin["pin"].isdigit()
    assert calls["dialogs"] == [], f"expected no OK dialog after pairing accepted, got {calls['dialogs']}"
    game_item = next(it for it in calls["items"] if it["label"] == "Amber Harbor")
    assert game_item["art"]["thumb"] == fake_cover
    assert game_item["art"]["poster"] == fake_cover
    assert game_item["art"]["fanart"].endswith("fanart.png")
    assert calls["items"][-1]["label"] == "Other PCs"
    assert (2, "movies") in calls["content"]
    assert (2, 40) in calls["sort"]
    assert calls["builtins"] == ["Container.SetViewMode(500)"]
    play_url = game_item["url"]

    # Step 3: Re-opening root with exactly one paired online PC opens its games directly,
    # sets cover wall once for the root URL slot, and never overrides on a later visit.
    calls["items"].clear()
    calls["builtins"].clear()
    mod.route("plugin://script.nightjar/", 3, "", discover_fn=lambda: parsed_hosts)
    assert any(it["label"] == "Amber Harbor" for it in calls["items"])
    assert calls["items"][-1]["label"] == "Other PCs"
    assert calls["builtins"] == ["Container.SetViewMode(500)"]

    calls["items"].clear()
    calls["builtins"].clear()
    mod.route("plugin://script.nightjar/", 31, "", discover_fn=lambda: parsed_hosts)
    assert calls["builtins"] == [], "view mode should only be set once per skin and URL slot"

    # Step 4: Press game -> saves resume state, launches systemd-run --kms --host --app --quit-on-exit.
    captured = {}
    real_run = subprocess.run
    mod.subprocess.run = lambda cmd, check=False: captured.update({"cmd": cmd, "check": check})
    try:
        mod.route("plugin://script.nightjar/", 4, play_url.split("?", 1)[1])
    finally:
        subprocess.run = real_run
    assert captured["check"] is True
    assert calls["builtins"] == ["RestartApp"]
    cmd = captured["cmd"]
    assert "--host" in cmd and "HOST-1" in cmd
    assert "--app" in cmd and "GAME-7" in cmd
    assert "--quit-on-exit" in cmd

    # Step 5: Execute the unpacked nightjar-kodi binary headless with --no-display --kodi-mock.
    bin_idx = cmd.index(bin_path)
    proc = subprocess.run(
        cmd[bin_idx:] + ["--no-display", "--kodi-mock"],
        input="ping\nquit\n",
        text=True,
        capture_output=True,
        check=True,
    )
    events = [json.loads(line) for line in proc.stdout.strip().splitlines()]
    assert events[0]["event"] == "ready"
    assert events[0]["audio_device"] == "surround71:CARD=HDMI,DEV=0"
    assert events[1] == {"event": "pong"}
    assert events[2] == {"event": "shutdown", "ok": True}

    # Step 6: Simulate Kodi returning after a crash/SIGKILL via real pluginsource sys.argv!
    calls["items"].clear()
    old_argv = sys.argv
    sys.argv = ["plugin://script.nightjar/", "5", "", "resume:false"]
    try:
        mod.main()
    finally:
        sys.argv = old_argv
    assert any(it["label"] == "Amber Harbor" for it in calls["items"]), (
        "expected Kodi to resume straight into HOST-1's game list after restart"
    )

    # Step 7: Read-only probe entry (never restarts Kodi, no personal data).
    mod2, calls2 = load_default_py(
        addon_dir,
        audio_reply={"result": {"value": "PIPEWIRE:default"}},
        strings=en_strings,
    )
    old_argv = sys.argv
    sys.argv = ["default.py", "probe"]
    try:
        mod2.main()
    finally:
        sys.argv = old_argv
    assert calls2["builtins"] == []
    assert calls2["dialogs"][0][0] == "textviewer"
    report_path = os.path.join(addon_dir, "profile", "nightjar-kodi-probe.json")
    report_raw = open(report_path, "r", encoding="utf-8").read()
    assert os.path.expanduser("~") not in report_raw
    assert addon_dir not in report_raw

    # Step 8: fetch_desktop.py manifest + checksum + traversal guard.
    import fetch_desktop

    manifest = fetch_desktop.load_manifest(os.path.join(addon_dir, "desktop_release.json"))
    assert manifest["version"] == "8.3.1"
    with tempfile.TemporaryDirectory() as tmp:
        good_tar = os.path.join(tmp, "good.tar.gz")
        with tarfile.open(good_tar, "w:gz") as tf:
            payload = b"#!/bin/sh\necho ok\n"
            info = tarfile.TarInfo("pkg/nightjar")
            info.size = len(payload)
            info.mode = 0o755
            tf.addfile(info, io.BytesIO(payload))
        good_asset = {"sha256": fetch_desktop.sha256_file(good_tar), "top_dir": "pkg"}
        assert os.path.isfile(fetch_desktop.verify_and_extract(good_tar, good_asset, os.path.join(tmp, "out")))
        try:
            fetch_desktop.verify_and_extract(good_tar, {"sha256": "0" * 64, "top_dir": "pkg"}, os.path.join(tmp, "bad"))
            raise AssertionError("checksum mismatch should have raised")
        except ValueError:
            pass
        evil_tar = os.path.join(tmp, "evil.tar.gz")
        with tarfile.open(evil_tar, "w:gz") as tf:
            info = tarfile.TarInfo("../escape")
            info.size = 1
            tf.addfile(info, io.BytesIO(b"x"))
        evil_asset = {"sha256": fetch_desktop.sha256_file(evil_tar), "top_dir": "pkg"}
        try:
            fetch_desktop.verify_and_extract(evil_tar, evil_asset, os.path.join(tmp, "evil"))
            raise AssertionError("path traversal should have raised")
        except ValueError:
            pass


def _run_fake_systemd_lifecycle(session_sh, tmp, start_cmd):
    saved = os.path.join(tmp, "saved")
    sys_log = os.path.join(tmp, "systemctl.log")
    fake_bin = os.path.join(tmp, "fake-bin")
    os.makedirs(fake_bin, exist_ok=True)
    systemctl = os.path.join(fake_bin, "systemctl")
    with open(systemctl, "w", encoding="utf-8") as f:
        f.write(f"#!/bin/sh\necho \"$@\" >> '{sys_log}'\nexit 0\n")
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
        axis = os.path.join(tmp, "sys/class/video/axis")
        screen_mode = os.path.join(tmp, "sys/class/video/screen_mode")
        os.makedirs(os.path.dirname(axis), exist_ok=True)
        with open(axis, "w", encoding="utf-8") as f:
            f.write("0 0 1919 1079")
        with open(screen_mode, "w", encoding="utf-8") as f:
            f.write("1:full stretch\n")
        subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "begin"], check=True)
        with open(axis, "w", encoding="utf-8") as f:
            f.write("10 10 100 100")
        with open(screen_mode, "w", encoding="utf-8") as f:
            f.write("0:normal\n")
        subprocess.run(["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "end"], check=True)
        assert open(axis, "r", encoding="utf-8").read() == "0 0 1919 1079"
        assert open(screen_mode, "r", encoding="utf-8").read() == "1"
        assert not os.path.exists(saved)

    for label, cmd in (("missing", ["/nonexistent/nightjar-kodi"]), ("sigkill", ["sh", "-c", "kill -9 $$"])):
        with tempfile.TemporaryDirectory() as tmp:
            _rc, calls = _run_fake_systemd_lifecycle(session_sh, tmp, cmd)
            assert "stop kodi.service" in calls, label
            assert "start --no-block eventlircd.service kodi.service" in calls, label


def main():
    if len(sys.argv) != 2:
        print("usage: fake_kodi.py <script.nightjar-VERSION.zip>", file=sys.stderr)
        return 2
    zip_path = os.path.abspath(sys.argv[1])
    verify_zip(zip_path)
    with tempfile.TemporaryDirectory() as tmp:
        with zipfile.ZipFile(zip_path, "r") as zf:
            zf.extractall(tmp)
        test_full_player_flow(tmp)
        test_session_sh(tmp)
    print("fake_kodi: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
