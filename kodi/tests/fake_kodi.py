#!/usr/bin/env python3
"""End-to-end x86_64 test for the packaged script.nightjar Kodi add-on zip.

Validates:
1. Zip structure, addon.xml metadata, and SHA-256 sidecar.
2. Unpacked default.py invoked with fake Kodi modules (ALSA parsing, CoreELEC/LibreELEC
   detection, incompatible-box dialog, systemd-run argv generation, RestartApp).
3. Launching the unpacked nightjar-kodi binary headless with a fake Kodi stdin/stdout loop.
4. session.sh begin/end saving and restoring sysfs values (including ':legend' lines).
"""

import hashlib
import importlib.util
import json
import os
import stat
import subprocess
import sys
import tempfile
import types
import xml.etree.ElementTree as ET
import zipfile


def load_default_py(path, audio_reply, language="en-GB"):
    calls = {"dialogs": [], "builtins": [], "subprocesses": []}

    xbmc = types.ModuleType("xbmc")
    xbmc.ISO_639_1 = 0
    xbmc.executeJSONRPC = lambda _req: json.dumps(audio_reply)
    xbmc.getLanguage = lambda *_a, **_kw: language
    xbmc.getLocalizedString = lambda sid: f"localized:{sid}"
    xbmc.executebuiltin = lambda cmd: calls["builtins"].append(cmd)

    xbmcaddon = types.ModuleType("xbmcaddon")

    class FakeAddon:
        def __init__(self, root, profile):
            self._root = root
            self._profile = profile

        def getAddonInfo(self, key):
            return {"name": "Nightjar", "path": self._root, "profile": self._profile}[key]

    xbmcaddon.Addon = lambda: FakeAddon(os.path.dirname(path), os.path.join(os.path.dirname(path), "profile"))

    xbmcgui = types.ModuleType("xbmcgui")

    class FakeDialog:
        def ok(self, heading, message):
            calls["dialogs"].append(("ok", heading, message))

        def textviewer(self, heading, text):
            calls["dialogs"].append(("textviewer", heading, text))

    xbmcgui.Dialog = FakeDialog

    xbmcvfs = types.ModuleType("xbmcvfs")
    xbmcvfs.translatePath = lambda p: p

    sys.modules["xbmc"] = xbmc
    sys.modules["xbmcaddon"] = xbmcaddon
    sys.modules["xbmcgui"] = xbmcgui
    sys.modules["xbmcvfs"] = xbmcvfs

    spec = importlib.util.spec_from_file_location("nightjar_kodi_default", path)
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
            "script.nightjar/fetch_desktop.py",
            "script.nightjar/desktop_release.json",
            "script.nightjar/session.sh",
            "script.nightjar/TESTER.txt",
            "script.nightjar/bin/nightjar-kodi",
            "script.nightjar/icon.png",
            "script.nightjar/LICENSE",
        ]:
            assert req in names, f"missing {req} in zip"
        xml_bytes = zf.read("script.nightjar/addon.xml")
        xml_text = xml_bytes.decode("utf-8")
        assert "experimental" not in xml_text.lower()
        assert "punktfunk" not in xml_text.lower()
        root = ET.fromstring(xml_bytes)
        assert root.attrib["id"] == "script.nightjar"
        py_req = root.find("./requires/import[@addon='xbmc.python']")
        assert py_req is not None and py_req.attrib["version"] == "3.0.0"
        lic = root.find("./extension[@point='xbmc.addon.metadata']/license")
        assert lic is not None and lic.text == "GPL-3.0-only"


def test_default_py_and_binary(unpack_dir):
    addon_dir = os.path.join(unpack_dir, "script.nightjar")
    bin_path = os.path.join(addon_dir, "bin", "nightjar-kodi")
    os.chmod(bin_path, os.stat(bin_path).st_mode | stat.S_IXUSR)

    # 1. ALSA sink parsing + backend detection + RestartApp.
    mod, calls = load_default_py(
        os.path.join(addon_dir, "default.py"),
        audio_reply={"result": {"value": "ALSA:surround71:CARD=HDMI,DEV=0|HDMI 7.1"}},
        language="de-DE",
    )
    assert mod.audio_device() == "surround71:CARD=HDMI,DEV=0"
    assert mod.detect_backend(exists=lambda p: p == "/dev/amvideo", listdir=lambda _: []) == "coreelec"
    assert mod.detect_backend(exists=lambda _: False, listdir=lambda _: ["card0", "renderD128"]) == "libreelec"
    assert mod.detect_backend(exists=lambda _: False, listdir=lambda _: []) is None

    # 2. Fake Kodi runs main() with patched detect_backend and subprocess.run.
    captured = {}
    real_run = subprocess.run
    mod.detect_backend = lambda **_kw: "libreelec"
    mod._resolve_libreelec_desktop = lambda _root, _data: "/fake/desktop/nightjar"
    mod.subprocess.run = lambda cmd, check=False: captured.update({"cmd": cmd, "check": check})
    try:
        mod.main()
    finally:
        subprocess.run = real_run
    assert captured["check"] is True
    assert calls["builtins"] == ["RestartApp"]
    cmd = captured["cmd"]
    assert cmd[0] == "systemd-run"
    assert "--unit=nightjar-kodi" in cmd
    assert "--property=Conflicts=eventlircd.service" in cmd
    assert "--desktop-bin" in cmd and "/fake/desktop/nightjar" in cmd

    # 3. Execute the exact unpacked binary referenced in systemd-run argv with --no-display --kodi-mock.
    bin_idx = cmd.index(bin_path)
    binary_argv = cmd[bin_idx:] + ["--no-display", "--kodi-mock"]
    proc = subprocess.run(
        binary_argv,
        input="ping\nquit\n",
        text=True,
        capture_output=True,
        check=True,
    )
    events = [json.loads(line) for line in proc.stdout.strip().splitlines()]
    assert events[0]["event"] == "ready"
    assert events[0]["backend"] == "headless"
    assert events[0]["audio_device"] == "surround71:CARD=HDMI,DEV=0"
    assert events[0]["language"] == "de-DE"
    assert events[0]["kodi_mock"] is True
    assert events[1] == {"event": "pong"}
    assert events[2] == {"event": "shutdown", "ok": True}

    # 4. Incompatible box shows dialog and never restarts Kodi.
    mod2, calls2 = load_default_py(
        os.path.join(addon_dir, "default.py"),
        audio_reply={"result": {"value": "PIPEWIRE:default"}},
    )
    assert mod2.audio_device() == "default"
    mod2.detect_backend = lambda **_kw: None
    mod2.main()
    assert calls2["dialogs"] == [("ok", "Nightjar", "localized:24152")]
    assert calls2["builtins"] == []

    # 5. Probe entry runs read-only, shows textviewer, never restarts Kodi, emits no personal data.
    mod3, calls3 = load_default_py(
        os.path.join(addon_dir, "default.py"),
        audio_reply={"result": {"value": "PIPEWIRE:default"}},
    )
    old_argv = sys.argv
    sys.argv = ["default.py", "probe"]
    try:
        mod3.main()
    finally:
        sys.argv = old_argv
    assert calls3["builtins"] == [], "probe must never restart Kodi"
    assert len(calls3["dialogs"]) == 1
    kind, heading, text = calls3["dialogs"][0]
    assert kind == "textviewer" and heading == "Nightjar Probe"
    assert "no personal data" in text
    report_path = os.path.join(addon_dir, "profile", "nightjar-kodi-probe.json")
    assert os.path.exists(report_path)
    report_raw = open(report_path, "r", encoding="utf-8").read()
    report = json.loads(report_raw)
    assert report["schema"] == 1
    assert report["arch"]
    assert "Nightjar" not in report_raw
    assert os.environ.get("USER", "__never__") not in report_raw or len(os.environ.get("USER", "")) < 2
    assert os.path.expanduser("~") not in report_raw
    assert addon_dir not in report_raw
    assert "missing_libs" in report and "desktop_binary_found" in report

    # 6. Verify fetch_desktop.py checksum pinning, mismatch rejection, and path-traversal guard.
    fetch_path = os.path.join(addon_dir, "fetch_desktop.py")
    spec = importlib.util.spec_from_file_location("nightjar_fetch_desktop", fetch_path)
    fetch_mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fetch_mod)
    manifest = fetch_mod.load_manifest(os.path.join(addon_dir, "desktop_release.json"))
    assert manifest["version"] == "8.3.1"
    assert "libopus.so.0" in manifest["assets"]["aarch64"]["libreelec_12_missing_libs"]
    assert "libva.so.2" in manifest["assets"]["aarch64"]["libreelec_12_missing_libs"]
    assert "libva-drm.so.2" in manifest["assets"]["aarch64"]["libreelec_12_missing_libs"]
    assert manifest["assets"]["x86_64"]["libreelec_12_missing_libs"] == ["libopus.so.0"]

    import tarfile, io
    with tempfile.TemporaryDirectory() as tmp:
        good_tar = os.path.join(tmp, "good.tar.gz")
        with tarfile.open(good_tar, "w:gz") as tf:
            payload = b"#!/bin/sh\necho ok\n"
            info = tarfile.TarInfo("pkg/nightjar")
            info.size = len(payload)
            info.mode = 0o755
            tf.addfile(info, io.BytesIO(payload))
        good_asset = {
            "sha256": fetch_mod.sha256_file(good_tar),
            "top_dir": "pkg",
        }
        out_bin = fetch_mod.verify_and_extract(good_tar, good_asset, os.path.join(tmp, "out"))
        assert os.path.isfile(out_bin)

        bad_asset = {"sha256": "0" * 64, "top_dir": "pkg"}
        try:
            fetch_mod.verify_and_extract(good_tar, bad_asset, os.path.join(tmp, "bad"))
            raise AssertionError("mismatch should have raised")
        except ValueError:
            pass

        evil_tar = os.path.join(tmp, "evil.tar.gz")
        with tarfile.open(evil_tar, "w:gz") as tf:
            info = tarfile.TarInfo("../escape")
            info.size = 1
            tf.addfile(info, io.BytesIO(b"x"))
        evil_asset = {"sha256": fetch_mod.sha256_file(evil_tar), "top_dir": "pkg"}
        try:
            fetch_mod.verify_and_extract(evil_tar, evil_asset, os.path.join(tmp, "evil"))
            raise AssertionError("path traversal should have raised")
        except ValueError:
            pass


def _run_fake_systemd_lifecycle(session_sh, tmp, start_cmd):
    """Simulate systemd ExecStartPre -> ExecStart -> ExecStopPost (always runs)."""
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

    subprocess.run(
        ["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "begin"],
        env=env,
        check=True,
    )
    proc_rc = None
    try:
        proc_rc = subprocess.run(start_cmd, env=env, check=False).returncode
    except FileNotFoundError:
        proc_rc = 127
    finally:
        subprocess.run(
            ["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "end"],
            env=env,
            check=True,
        )
    calls = open(sys_log, "r", encoding="utf-8").read().splitlines()
    return proc_rc, calls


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

        subprocess.run(
            ["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "begin"],
            check=True,
        )
        with open(axis, "w", encoding="utf-8") as f:
            f.write("10 10 100 100")
        with open(screen_mode, "w", encoding="utf-8") as f:
            f.write("0:normal\n")

        subprocess.run(
            ["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "--no-systemctl", "end"],
            check=True,
        )
        assert open(axis, "r", encoding="utf-8").read() == "0 0 1919 1079"
        assert open(screen_mode, "r", encoding="utf-8").read() == "1"
        assert not os.path.exists(saved), "saved snapshot should be removed after end"

    # Case 1: nightjar-kodi never starts (missing executable) -> Kodi & eventlircd restarted.
    with tempfile.TemporaryDirectory() as tmp:
        rc, calls = _run_fake_systemd_lifecycle(session_sh, tmp, [os.path.join(tmp, "does-not-exist")])
        assert rc == 127
        assert "stop kodi.service" in calls
        assert "start --no-block eventlircd.service kodi.service" in calls

    # Case 2: nightjar-kodi is killed (SIGKILL) -> Kodi & eventlircd restarted.
    with tempfile.TemporaryDirectory() as tmp:
        rc, calls = _run_fake_systemd_lifecycle(session_sh, tmp, ["sh", "-c", "kill -9 $$"])
        assert rc == -9 or rc == 137
        assert "stop kodi.service" in calls
        assert "start --no-block eventlircd.service kodi.service" in calls

    # Case 3: read-only saved sysfs node during end -> still restarts Kodi & eventlircd.
    with tempfile.TemporaryDirectory() as tmp:
        ro = os.path.join(tmp, "sys/class/video/axis")
        os.makedirs(os.path.dirname(ro), exist_ok=True)
        with open(ro, "w", encoding="utf-8") as f:
            f.write("0 0 1919 1079")
        saved = os.path.join(tmp, "saved")
        sys_log = os.path.join(tmp, "systemctl.log")
        fake_bin = os.path.join(tmp, "fake-bin")
        os.makedirs(fake_bin, exist_ok=True)
        systemctl = os.path.join(fake_bin, "systemctl")
        with open(systemctl, "w", encoding="utf-8") as f:
            f.write(f"#!/bin/sh\necho \"$@\" >> '{sys_log}'\nexit 0\n")
        os.chmod(systemctl, 0o755)
        env = os.environ.copy()
        env["PATH"] = fake_bin + os.pathsep + env.get("PATH", "")
        with open(saved, "w", encoding="utf-8") as f:
            f.write(f"{ro}\tchanged\n")
        os.chmod(ro, 0o444)
        try:
            subprocess.run(
                ["sh", session_sh, "--saved", saved, "--sysfs-root", tmp, "end"],
                env=env,
                check=True,
            )
        finally:
            os.chmod(ro, 0o644)
        calls = open(sys_log, "r", encoding="utf-8").read().splitlines()
        assert "start --no-block eventlircd.service kodi.service" in calls


def main():
    if len(sys.argv) != 2:
        print("usage: fake_kodi.py <script.nightjar-VERSION.zip>", file=sys.stderr)
        return 2
    zip_path = os.path.abspath(sys.argv[1])
    verify_zip(zip_path)
    with tempfile.TemporaryDirectory() as tmp:
        with zipfile.ZipFile(zip_path, "r") as zf:
            zf.extractall(tmp)
        test_default_py_and_binary(tmp)
        test_session_sh(tmp)
    print("fake_kodi: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
