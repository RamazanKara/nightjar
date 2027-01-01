"""Hands the display from Kodi to nightjar-kodi and restarts Kodi on exit.

Schedules a transient systemd unit that outlives Kodi, runs ``session.sh begin/end``
around ``nightjar-kodi`` so display/video sysfs values are always restored, and uses
Kodi's ``RestartApp`` built-in so HDMI-CEC does not send the TV to standby.
"""

import json
import os
import subprocess
import sys

import xbmc
import xbmcaddon
import xbmcgui
import xbmcvfs


def audio_device():
    """Return Kodi's active ALSA device name, or ``default`` for non-ALSA sinks."""
    request = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "Settings.GetSettingValue",
        "params": {"setting": "audiooutput.audiodevice"},
    }
    try:
        reply = json.loads(xbmc.executeJSONRPC(json.dumps(request)))
        raw = reply.get("result", {}).get("value", "")
    except (TypeError, ValueError, AttributeError):
        return "default"
    if not isinstance(raw, str):
        return "default"
    sink, sep, name = raw.partition(":")
    if sink == "ALSA" and sep and name:
        return name.split("|", 1)[0] or "default"
    return "default"


def detect_backend(exists=os.path.exists, listdir=os.listdir):
    """Detect ``coreelec`` (/dev/amvideo) or ``libreelec`` (/dev/dri/card*), else None."""
    if exists("/dev/amvideo"):
        return "coreelec"
    try:
        entries = listdir("/dev/dri")
    except OSError:
        entries = []
    if any(name.startswith("card") for name in entries):
        return "libreelec"
    return None


def build_command(root, data_dir, audio, language, backend, desktop_bin=None, exists=os.path.exists):
    """Construct the ``systemd-run`` argv used to launch ``nightjar-kodi``."""
    session = f"/bin/sh {root}/session.sh"
    loader = f"{root}/bin/ld-linux-aarch64.so.1"
    binary = f"{root}/bin/nightjar-kodi"
    if exists(loader):
        exec_argv = [loader, "--library-path", f"{root}/lib", binary]
    else:
        exec_argv = [binary]
    extra = []
    if desktop_bin:
        extra += ["--desktop-bin", desktop_bin]
    addon_lib = f"{root}/lib"
    if exists(addon_lib):
        extra += ["--extra-lib-dir", addon_lib]
    return [
        "systemd-run",
        "--unit=nightjar-kodi",
        "--description=Nightjar",
        "--collect",
        "--no-block",
        "--property=SyslogIdentifier=nightjar-kodi",
        "--property=Conflicts=eventlircd.service",
        f"--property=ExecStartPre={session} begin",
        f"--property=ExecStopPost={session} end",
        *exec_argv,
        "--data-dir",
        data_dir,
        "--audio-device",
        audio,
        "--language",
        language,
        "--backend",
        backend,
        *extra,
    ]


def _resolve_libreelec_desktop(root, data_dir):
    """Locate or fetch the checksum-pinned Nightjar Linux desktop binary for LibreELEC."""
    manifest_path = os.path.join(root, "desktop_release.json")
    if not os.path.exists(manifest_path):
        return None
    import fetch_desktop  # local sibling module inside the add-on directory

    return fetch_desktop.ensure_desktop_binary(manifest_path, data_dir)


def run_probe():
    """Run the read-only hardware probe without stopping Kodi or changing settings."""
    addon = xbmcaddon.Addon()
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = xbmcvfs.translatePath(addon.getAddonInfo("profile"))
    report_path = os.path.join(data_dir, "nightjar-kodi-probe.json")
    loader = f"{root}/bin/ld-linux-aarch64.so.1"
    binary = f"{root}/bin/nightjar-kodi"
    if os.path.exists(loader):
        cmd = [loader, "--library-path", f"{root}/lib", binary]
    else:
        cmd = [binary]
    cmd += ["--probe", "--data-dir", data_dir, "--report", report_path]
    manifest_path = os.path.join(root, "desktop_release.json")
    if os.path.exists(manifest_path):
        try:
            import fetch_desktop

            manifest = fetch_desktop.load_manifest(manifest_path)
            arch_key = fetch_desktop.normalize_arch()
            asset = manifest["assets"].get(arch_key) if arch_key else None
            if asset:
                desktop_bin = os.path.join(
                    data_dir, "desktop", manifest["version"], asset["top_dir"], "nightjar"
                )
                if os.path.exists(desktop_bin):
                    cmd += ["--desktop-bin", desktop_bin]
        except Exception:
            pass
    addon_lib = os.path.join(root, "lib")
    if os.path.exists(addon_lib):
        cmd += ["--extra-lib-dir", addon_lib]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        text = proc.stdout.strip() if proc.returncode == 0 else (proc.stderr.strip() or f"exit {proc.returncode}")
    except OSError as exc:
        text = f"Nightjar probe could not start: {exc}"
    xbmcgui.Dialog().textviewer(f"{addon.getAddonInfo('name')} Probe", text)


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "probe":
        run_probe()
        return
    addon = xbmcaddon.Addon()
    backend = detect_backend()
    if backend is None:
        # Kodi built-in string 24152: "The add-on is not compatible with this version of Kodi."
        xbmcgui.Dialog().ok(addon.getAddonInfo("name"), xbmc.getLocalizedString(24152))
        return
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = xbmcvfs.translatePath(addon.getAddonInfo("profile"))
    desktop_bin = None
    if backend == "libreelec":
        try:
            desktop_bin = _resolve_libreelec_desktop(root, data_dir)
        except Exception as exc:
            # Fail safely back to Kodi without stopping kodi.service or freezing the box.
            xbmcgui.Dialog().ok(
                addon.getAddonInfo("name"),
                f"Could not prepare Nightjar for LibreELEC: {exc}",
            )
            return
    command = build_command(
        root=root,
        data_dir=data_dir,
        audio=audio_device(),
        language=xbmc.getLanguage(xbmc.ISO_639_1, region=True),
        backend=backend,
        desktop_bin=desktop_bin,
    )
    subprocess.run(command, check=True)
    # Any exit method other than RestartApp can trigger HDMI-CEC standby on the TV.
    xbmc.executebuiltin("RestartApp")


if __name__ == "__main__":
    main()
