"""Nightjar Kodi plugin: finds PCs, shows the pairing PIN, lists games with covers,
launches streams through Kodi's systemd handoff, and returns to the same game list afterwards.

Uses only Kodi's own dialogs, directory list, skin and language strings. Companion shared
libraries under ``lib/<arch>/`` are passed exclusively via ``LD_LIBRARY_PATH`` to Nightjar
and are never loaded into Kodi.
"""

import json
import os
import secrets
import subprocess
import sys
import urllib.parse

import xbmc
import xbmcaddon
import xbmcgui
import xbmcplugin
import xbmcvfs


RESUME_FILE = "resume_state.json"


def _tr(addon, sid, *args):
    text = addon.getLocalizedString(sid) or ""
    if args:
        try:
            return text.format(*args)
        except Exception:
            return text
    return text


def _profile_dir(addon):
    path = xbmcvfs.translatePath(addon.getAddonInfo("profile"))
    os.makedirs(path, exist_ok=True)
    return path


def _resume_path(data_dir):
    return os.path.join(data_dir, RESUME_FILE)


def save_resume_state(data_dir, host_id, host_name="", game_id=""):
    """Remember where the player was so Kodi reopens the same PC after exit or crash."""
    payload = {"host": host_id, "host_name": host_name, "game": game_id}
    path = _resume_path(data_dir)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(payload, fh)
    os.replace(tmp, path)


def take_resume_state(data_dir):
    """Return and clear the saved resume state, or None when absent."""
    path = _resume_path(data_dir)
    if not os.path.isfile(path):
        return None
    try:
        with open(path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
    except (OSError, ValueError):
        data = None
    try:
        os.remove(path)
    except OSError:
        pass
    return data if isinstance(data, dict) and data.get("host") else None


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


def _arch_lib_dir(root, arch=None):
    import fetch_desktop

    key = fetch_desktop.normalize_arch(arch)
    if key:
        candidate = os.path.join(root, "lib", key)
        if os.path.isdir(candidate):
            return candidate
    flat = os.path.join(root, "lib")
    return flat if os.path.isdir(flat) else None


def _desktop_env(root, desktop_bin):
    """Environment for calling Nightjar helper commands without touching Kodi's loader."""
    env = os.environ.copy()
    paths = []
    arch_lib = _arch_lib_dir(root)
    if arch_lib:
        paths.append(arch_lib)
    bundled = os.path.join(os.path.dirname(desktop_bin), "lib")
    if os.path.isdir(bundled):
        paths.append(bundled)
    if env.get("LD_LIBRARY_PATH"):
        paths.append(env["LD_LIBRARY_PATH"])
    if paths:
        env["LD_LIBRARY_PATH"] = ":".join(paths)
    return env


def _resolve_libreelec_desktop(root, data_dir):
    manifest_path = os.path.join(root, "desktop_release.json")
    if not os.path.exists(manifest_path):
        return None
    import fetch_desktop

    return fetch_desktop.ensure_desktop_binary(manifest_path, data_dir)


def _cached_desktop_binary(root, data_dir):
    manifest_path = os.path.join(root, "desktop_release.json")
    if not os.path.exists(manifest_path):
        return None
    import fetch_desktop

    manifest = fetch_desktop.load_manifest(manifest_path)
    key = fetch_desktop.normalize_arch()
    asset = manifest["assets"].get(key) if key else None
    if not asset:
        return None
    binary = os.path.join(data_dir, "desktop", manifest["version"], asset["top_dir"], "nightjar")
    return binary if os.path.isfile(binary) else None


def run_desktop_json(root, desktop_bin, args):
    """Invoke ``nightjar json <args...>`` with isolated companion libraries."""
    if not desktop_bin or not os.path.isfile(desktop_bin):
        return None
    env = _desktop_env(root, desktop_bin)
    try:
        proc = subprocess.run(
            [desktop_bin, "json", *args],
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=15,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode != 0 or not proc.stdout.strip():
        return None
    try:
        return json.loads(proc.stdout.strip().splitlines()[-1])
    except ValueError:
        return None


def list_hosts(root, data_dir, discover_fn=None):
    """Return paired PCs (from Nightjar's JSON interface) merged with LAN discoveries."""
    hosts = []
    seen_ids = set()
    seen_names = set()

    desktop_bin = _cached_desktop_binary(root, data_dir)
    reply = run_desktop_json(root, desktop_bin, ["hosts"])
    if isinstance(reply, dict) and reply.get("ok"):
        for item in reply.get("hosts", []):
            hid = item.get("id", "")
            name = item.get("name", hid)
            state = item.get("state", "away")
            hosts.append(
                {
                    "id": hid,
                    "name": name,
                    "state": state,
                    "paired": state != "unpaired",
                    "can_wake": bool(item.get("can_wake", False)),
                    "running": item.get("running"),
                    "address": item.get("address", ""),
                    "http_port": item.get("http_port", 47989),
                }
            )
            if hid:
                seen_ids.add(hid)
            if name:
                seen_names.add(name.lower())

    if discover_fn is None:
        import discovery

        discover_fn = discovery.discover_lan
    for found in discover_fn() or []:
        fname = found.get("name", "")
        if fname.lower() in seen_names:
            continue
        hosts.append(found)
        if fname:
            seen_names.add(fname.lower())
    return hosts


def list_games(root, data_dir, host_id):
    """Return games (including cover paths) for a paired PC."""
    desktop_bin = _cached_desktop_binary(root, data_dir)
    reply = run_desktop_json(root, desktop_bin, ["games", host_id, "--covers"])
    if not isinstance(reply, dict) or not reply.get("ok"):
        return None
    return reply.get("games", [])


def generate_pin():
    """Return a cryptographically random 4-digit pairing PIN."""
    return f"{secrets.randbelow(10000):04d}"


def build_command(
    root,
    data_dir,
    audio,
    language,
    backend,
    desktop_bin=None,
    host_id=None,
    app_id=None,
    exists=os.path.exists,
):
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
    addon_lib = _arch_lib_dir(root)
    if addon_lib and exists(addon_lib):
        extra += ["--extra-lib-dir", addon_lib]
    if host_id:
        extra += ["--host", host_id]
    if app_id:
        extra += ["--app", app_id, "--quit-on-exit"]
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


def _plugin_url(base_url, **params):
    return f"{base_url}?{urllib.parse.urlencode({k: v for k, v in params.items() if v is not None})}"


def _host_status_label(addon, host):
    if not host.get("paired", False):
        return _tr(addon, 30002)
    state = host.get("state", "away")
    if state == "playing":
        return _tr(addon, 30004)
    if state == "on":
        return _tr(addon, 30003)
    return _tr(addon, 30005)


def show_hosts(addon, handle, base_url, root, data_dir, discover_fn=None):
    hosts = list_hosts(root, data_dir, discover_fn=discover_fn)
    if not hosts:
        item = xbmcgui.ListItem(label=f"{_tr(addon, 30011)} — {_tr(addon, 30012)}")
        xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), item, isFolder=True)
    for host in hosts:
        name = host.get("name") or host.get("id") or "PC"
        label = f"{name} — {_host_status_label(addon, host)}"
        item = xbmcgui.ListItem(label=label)
        if not host.get("paired", False):
            url = _plugin_url(
                base_url,
                action="pair",
                name=name,
                address=host.get("address", ""),
                port=str(host.get("http_port", 47989)),
            )
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=False)
        elif host.get("state") == "away" and host.get("can_wake"):
            url = _plugin_url(base_url, action="wake", host=host["id"], name=name)
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=False)
        else:
            url = _plugin_url(base_url, action="games", host=host["id"], name=name)
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=True)

    refresh = xbmcgui.ListItem(label=_tr(addon, 30021))
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), refresh, isFolder=True)
    probe = xbmcgui.ListItem(label=_tr(addon, 30017))
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="probe"), probe, isFolder=False)
    xbmcplugin.endOfDirectory(handle, succeeded=True)


def show_games(addon, handle, base_url, root, data_dir, host_id, host_name=""):
    games = list_games(root, data_dir, host_id)
    if games is None:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30022))
        xbmcplugin.endOfDirectory(handle, succeeded=False)
        return
    if not games:
        item = xbmcgui.ListItem(label=_tr(addon, 30020))
        xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), item, isFolder=True)
    for game in games:
        if game.get("hidden"):
            continue
        title = game.get("name") or str(game.get("id", ""))
        game_ref = game.get("uuid") or str(game.get("id", ""))
        item = xbmcgui.ListItem(label=title)
        cover = game.get("cover")
        if cover:
            item.setArt({"thumb": cover, "poster": cover, "icon": cover})
        url = _plugin_url(base_url, action="play", host=host_id, host_name=host_name, game=game_ref)
        xbmcplugin.addDirectoryItem(handle, url, item, isFolder=False)

    back = xbmcgui.ListItem(label=_tr(addon, 30023))
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), back, isFolder=True)
    xbmcplugin.endOfDirectory(handle, succeeded=True)


def pair_host(addon, root, data_dir, name, address, port, pair_fn=None):
    pin = generate_pin()
    xbmcgui.Dialog().ok(_tr(addon, 30006), _tr(addon, 30007, pin))
    if pair_fn is not None:
        ok, err_kind = pair_fn(address, int(port), pin)
    else:
        desktop_bin = _cached_desktop_binary(root, data_dir)
        if not desktop_bin:
            xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30016))
            return False
        env = _desktop_env(root, desktop_bin)
        try:
            proc = subprocess.run(
                [desktop_bin, "pair", f"{address}:{port}", pin],
                env=env,
                capture_output=True,
                text=True,
                check=False,
                timeout=120,
            )
            ok = proc.returncode == 0
            err_kind = "pin_wrong" if "pin" in (proc.stderr or "").lower() else "failed"
        except (OSError, subprocess.SubprocessError):
            ok, err_kind = False, "failed"
    if ok:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30008, name))
        return True
    if err_kind == "pin_wrong":
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30010))
    else:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30009, name))
    return False


def launch_stream(addon, root, data_dir, host_id=None, host_name="", game_id=None):
    backend = detect_backend()
    if backend is None:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30018))
        return False
    desktop_bin = None
    if backend == "libreelec":
        try:
            desktop_bin = _resolve_libreelec_desktop(root, data_dir)
        except Exception:
            xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30016))
            return False
    if host_id:
        save_resume_state(data_dir, host_id, host_name=host_name, game_id=game_id or "")
    command = build_command(
        root=root,
        data_dir=data_dir,
        audio=audio_device(),
        language=xbmc.getLanguage(xbmc.ISO_639_1, region=True),
        backend=backend,
        desktop_bin=desktop_bin,
        host_id=host_id,
        app_id=game_id,
    )
    subprocess.run(command, check=True)
    # Any exit method other than RestartApp can send the TV to standby.
    xbmc.executebuiltin("RestartApp")
    return True


def run_probe():
    """Run the read-only box check without stopping Kodi or changing settings."""
    addon = xbmcaddon.Addon()
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = _profile_dir(addon)
    report_path = os.path.join(data_dir, "nightjar-kodi-probe.json")
    loader = f"{root}/bin/ld-linux-aarch64.so.1"
    binary = f"{root}/bin/nightjar-kodi"
    if os.path.exists(loader):
        cmd = [loader, "--library-path", f"{root}/lib", binary]
    else:
        cmd = [binary]
    cmd += ["--probe", "--data-dir", data_dir, "--report", report_path]
    desktop_bin = _cached_desktop_binary(root, data_dir)
    if desktop_bin:
        cmd += ["--desktop-bin", desktop_bin]
    addon_lib = _arch_lib_dir(root)
    if addon_lib:
        cmd += ["--extra-lib-dir", addon_lib]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        text = proc.stdout.strip() if proc.returncode == 0 else (proc.stderr.strip() or f"exit {proc.returncode}")
    except OSError as exc:
        text = f"Nightjar check could not start: {exc}"
    xbmcgui.Dialog().textviewer(_tr(addon, 30024), text)


def route(base_url, handle, query_string, discover_fn=None, pair_fn=None):
    addon = xbmcaddon.Addon()
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = _profile_dir(addon)
    params = dict(urllib.parse.parse_qsl(query_string.lstrip("?")))
    action = params.get("action")

    if not action:
        resume = take_resume_state(data_dir)
        if resume:
            show_games(
                addon,
                handle,
                base_url,
                root,
                data_dir,
                resume["host"],
                host_name=resume.get("host_name", ""),
            )
            return
        show_hosts(addon, handle, base_url, root, data_dir, discover_fn=discover_fn)
    elif action == "hosts":
        show_hosts(addon, handle, base_url, root, data_dir, discover_fn=discover_fn)
    elif action == "games":
        show_games(
            addon,
            handle,
            base_url,
            root,
            data_dir,
            params.get("host", ""),
            host_name=params.get("name", ""),
        )
    elif action == "pair":
        pair_host(
            addon,
            root,
            data_dir,
            params.get("name", "PC"),
            params.get("address", ""),
            params.get("port", "47989"),
            pair_fn=pair_fn,
        )
        show_hosts(addon, handle, base_url, root, data_dir, discover_fn=discover_fn)
    elif action == "wake":
        desktop_bin = _cached_desktop_binary(root, data_dir)
        run_desktop_json(root, desktop_bin, ["wake", params.get("host", "")])
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30014, params.get("name", "PC")))
        show_hosts(addon, handle, base_url, root, data_dir, discover_fn=discover_fn)
    elif action == "play":
        launch_stream(
            addon,
            root,
            data_dir,
            host_id=params.get("host"),
            host_name=params.get("host_name", ""),
            game_id=params.get("game"),
        )
    elif action == "probe":
        run_probe()


def main():
    if len(sys.argv) >= 2 and sys.argv[1] == "probe":
        run_probe()
        return
    if len(sys.argv) >= 3 and sys.argv[1].startswith("plugin://"):
        base_url = sys.argv[1]
        handle = int(sys.argv[2])
        query = sys.argv[3] if len(sys.argv) >= 4 else ""
        route(base_url, handle, query)
        return
    addon = xbmcaddon.Addon()
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = _profile_dir(addon)
    launch_stream(addon, root, data_dir)


if __name__ == "__main__":
    main()
