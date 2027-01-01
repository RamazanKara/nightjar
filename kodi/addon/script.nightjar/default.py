"""Hands the display from Kodi to nightjar-kodi and restarts Kodi on exit.

Schedules a transient systemd unit that outlives Kodi, runs ``session.sh begin/end``
around ``nightjar-kodi`` so display/video sysfs values are always restored, and uses
Kodi's ``RestartApp`` built-in so HDMI-CEC does not send the TV to standby.
"""

import json
import os
import subprocess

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


def build_command(root, data_dir, audio, language, backend, exists=os.path.exists):
    """Construct the ``systemd-run`` argv used to launch ``nightjar-kodi``."""
    session = f"/bin/sh {root}/session.sh"
    loader = f"{root}/bin/ld-linux-aarch64.so.1"
    binary = f"{root}/bin/nightjar-kodi"
    if exists(loader):
        exec_argv = [loader, "--library-path", f"{root}/lib", binary]
    else:
        exec_argv = [binary]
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
    ]


def main():
    addon = xbmcaddon.Addon()
    backend = detect_backend()
    if backend is None:
        # Kodi built-in string 24152: "The add-on is not compatible with this version of Kodi."
        xbmcgui.Dialog().ok(addon.getAddonInfo("name"), xbmc.getLocalizedString(24152))
        return
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = xbmcvfs.translatePath(addon.getAddonInfo("profile"))
    command = build_command(
        root=root,
        data_dir=data_dir,
        audio=audio_device(),
        language=xbmc.getLanguage(xbmc.ISO_639_1, region=True),
        backend=backend,
    )
    subprocess.run(command, check=True)
    # Any exit method other than RestartApp can trigger HDMI-CEC standby on the TV.
    xbmc.executebuiltin("RestartApp")


if __name__ == "__main__":
    main()
