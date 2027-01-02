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
import textwrap
import time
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


VIEW_PREF_FILE = "games_view_set.json"
SKIN_COVER_WALL_VIEWS = {
    "skin.estuary": 500,     # Wall (poster cover wall)
    "skin.confluence": 500,  # Thumbnail wall
}


def _media_path(root, name):
    path = os.path.join(root, "resources", "media", name)
    return path if os.path.isfile(path) else ""


def _fanart_path(root):
    path = os.path.join(root, "fanart.png")
    return path if os.path.isfile(path) else ""


def _apply_item_art(item, icon="", fanart="", poster=""):
    art = {}
    if icon:
        art["icon"] = icon
        art["thumb"] = icon
    if poster:
        art["poster"] = poster
        art["thumb"] = poster
        art["icon"] = poster
    if fanart:
        art["fanart"] = fanart
    if art:
        item.setArt(art)


def _set_unsorted(handle):
    if hasattr(xbmcplugin, "addSortMethod"):
        if hasattr(xbmcplugin, "SORT_METHOD_UNSORTED"):
            xbmcplugin.addSortMethod(handle, xbmcplugin.SORT_METHOD_UNSORTED)
        elif hasattr(xbmcplugin, "SORT_METHOD_NONE"):
            xbmcplugin.addSortMethod(handle, xbmcplugin.SORT_METHOD_NONE)


def _set_category(handle, label):
    if hasattr(xbmcplugin, "setPluginCategory"):
        xbmcplugin.setPluginCategory(handle, label)


def _set_content(handle, content):
    if hasattr(xbmcplugin, "setContent"):
        xbmcplugin.setContent(handle, content)


def _set_video_title(item, title):
    if hasattr(item, "getVideoInfoTag"):
        try:
            item.getVideoInfoTag().setTitle(title)
        except Exception:
            pass


def _choose_cover_wall_once(data_dir, slot="games"):
    """Switch known skins to a poster/cover wall once per URL slot; never override later choice."""
    if not hasattr(xbmc, "getSkinDir"):
        return
    try:
        skin = xbmc.getSkinDir() or ""
    except Exception:
        return
    view_id = SKIN_COVER_WALL_VIEWS.get(skin)
    if view_id is None:
        return
    key = f"{skin}:{slot}"
    pref_path = os.path.join(data_dir, VIEW_PREF_FILE)
    try:
        seen = json.load(open(pref_path, "r", encoding="utf-8"))
        if not isinstance(seen, dict):
            seen = {}
    except (OSError, ValueError):
        seen = {}
    if seen.get(key):
        return
    seen[key] = view_id
    try:
        with open(pref_path, "w", encoding="utf-8") as fh:
            json.dump(seen, fh)
    except OSError:
        pass
    xbmc.executebuiltin(f"Container.SetViewMode({view_id})")


def _build_pin_dialog(addon, root, pin):
    """Return a skin-safe WindowDialog displaying the PIN huge and alone on its own line."""
    panel_img = _media_path(root, "panel.png")
    scrim_img = _media_path(root, "scrim.png")
    accent_img = _media_path(root, "accent.png")
    heading = _tr(addon, 30006)
    msg1 = _tr(addon, 30007)
    msg2 = _tr(addon, 30025)
    waiting = _tr(addon, 30026)
    cancel_label = _tr(addon, 30027)
    pin_spaced = "   ".join(pin)

    class _PinDialog(xbmcgui.WindowDialog):
        def __init__(self):
            super().__init__()
            self.cancelled = False
            try:
                self.setCoordinateResolution(5)  # 1280x720 logical space
            except Exception:
                pass
            if scrim_img:
                self.addControl(xbmcgui.ControlImage(0, 0, 1280, 720, scrim_img))
            px, py, pw, ph = 220, 110, 840, 500
            if panel_img:
                self.addControl(xbmcgui.ControlImage(px, py, pw, ph, panel_img))
            if accent_img:
                self.addControl(xbmcgui.ControlImage(px, py, pw, 6, accent_img))
            self.addControl(
                xbmcgui.ControlLabel(
                    px + 48, py + 38, pw - 96, 44, heading,
                    font="font30_title", textColor="0xFFFFFFFF", alignment=2,
                )
            )
            self.addControl(
                xbmcgui.ControlLabel(
                    px + 48, py + 114, pw - 96, 92, f"[B]{pin_spaced}[/B]",
                    font="font60", textColor="0xFFFF4064", alignment=2,
                )
            )
            wrapped = textwrap.wrap(msg1, width=54)
            msg1_text = "\n".join(wrapped[:3])
            self.addControl(
                xbmcgui.ControlLabel(
                    px + 48, py + 216, pw - 96, 86, msg1_text,
                    font="font13", textColor="0xFFE6EAF0", alignment=2,
                )
            )
            self.addControl(
                xbmcgui.ControlLabel(
                    px + 48, py + 312, pw - 96, 52, msg2,
                    font="font12", textColor="0xFFA8B2C2", alignment=2,
                )
            )
            self.addControl(
                xbmcgui.ControlLabel(
                    px + 64, py + 368, pw - 128, 36, waiting,
                    font="font12", textColor="0xFF9AA5B8", alignment=2,
                )
            )
            self.cancel_btn = xbmcgui.ControlButton(
                px + (pw - 220) // 2, py + 420, 220, 50, cancel_label,
                focusTexture=accent_img, noFocusTexture=panel_img,
                font="font13", alignment=2, textColor="0xFFFFFFFF", focusedColor="0xFFFFFFFF",
            )
            self.addControl(self.cancel_btn)
            self.setFocus(self.cancel_btn)

        def onControl(self, control):
            if control is self.cancel_btn:
                self.cancelled = True
                self.close()

        def onAction(self, action):
            try:
                aid = action.getId()
            except Exception:
                aid = None
            # Previous menu (10), Back/Nav back (92), Stop (13), Escape (10)
            if aid in (9, 10, 13, 92):
                self.cancelled = True
                self.close()

    return _PinDialog()


def _find_paired_host(root, data_dir, name, address, discover_fn=None):
    for host in list_hosts(root, data_dir, discover_fn=discover_fn):
        if not host.get("paired"):
            continue
        if (address and host.get("address") == address) or (
            name and (host.get("name") or "").lower() == name.lower()
        ):
            return host
    return None


def show_hosts(addon, handle, base_url, root, data_dir, discover_fn=None, hosts=None):
    if hosts is None:
        hosts = list_hosts(root, data_dir, discover_fn=discover_fn)
    fanart = _fanart_path(root)
    pc_icon = _media_path(root, "pc.png")
    pc_asleep_icon = _media_path(root, "pc-asleep.png")
    search_icon = _media_path(root, "search.png")
    check_icon = _media_path(root, "check.png")

    _set_unsorted(handle)

    if not hosts:
        item = xbmcgui.ListItem(label=f"{_tr(addon, 30011)} — {_tr(addon, 30012)}")
        _apply_item_art(item, icon=pc_asleep_icon, fanart=fanart)
        xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), item, isFolder=True)
    for host in hosts:
        name = host.get("name") or host.get("id") or "PC"
        label = f"{name} — {_host_status_label(addon, host)}"
        item = xbmcgui.ListItem(label=label)
        is_asleep = host.get("paired", False) and host.get("state") == "away"
        _apply_item_art(item, icon=pc_asleep_icon if is_asleep else pc_icon, fanart=fanart)
        if not host.get("paired", False):
            url = _plugin_url(
                base_url,
                action="pair",
                name=name,
                address=host.get("address", ""),
                port=str(host.get("http_port", 47989)),
            )
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=True)
        elif is_asleep and host.get("can_wake"):
            url = _plugin_url(base_url, action="wake", host=host["id"], name=name)
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=False)
        else:
            url = _plugin_url(base_url, action="games", host=host["id"], name=name)
            xbmcplugin.addDirectoryItem(handle, url, item, isFolder=True)

    refresh = xbmcgui.ListItem(label=_tr(addon, 30021))
    _apply_item_art(refresh, icon=search_icon, fanart=fanart)
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), refresh, isFolder=True)
    probe = xbmcgui.ListItem(label=_tr(addon, 30017))
    _apply_item_art(probe, icon=check_icon, fanart=fanart)
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="probe"), probe, isFolder=False)
    xbmcplugin.endOfDirectory(handle, succeeded=True)


def show_games(addon, handle, base_url, root, data_dir, host_id, host_name="", view_slot="games"):
    games = list_games(root, data_dir, host_id)
    if games is None:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30022))
        xbmcplugin.endOfDirectory(handle, succeeded=False)
        return
    fanart = _fanart_path(root)
    other_icon = _media_path(root, "other-pcs.png")
    other_poster = _media_path(root, "other-pcs-poster.png") or other_icon

    _set_category(handle, host_name or _tr(addon, 30001))
    _set_content(handle, "movies")
    _set_unsorted(handle)

    if not games:
        item = xbmcgui.ListItem(label=_tr(addon, 30020))
        _apply_item_art(item, icon=other_icon, fanart=fanart, poster=other_poster)
        xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), item, isFolder=True)
    for game in games:
        if game.get("hidden"):
            continue
        title = game.get("name") or str(game.get("id", ""))
        game_ref = game.get("uuid") or str(game.get("id", ""))
        item = xbmcgui.ListItem(label=title)
        _set_video_title(item, title)
        cover = game.get("cover") or ""
        _apply_item_art(item, icon=cover, fanart=fanart, poster=cover)
        url = _plugin_url(base_url, action="play", host=host_id, host_name=host_name, game=game_ref)
        xbmcplugin.addDirectoryItem(handle, url, item, isFolder=False)

    other_pcs = xbmcgui.ListItem(label=_tr(addon, 30023))
    _apply_item_art(other_pcs, icon=other_icon, fanart=fanart, poster=other_poster)
    xbmcplugin.addDirectoryItem(handle, _plugin_url(base_url, action="hosts"), other_pcs, isFolder=True)
    xbmcplugin.endOfDirectory(handle, succeeded=True)
    _choose_cover_wall_once(data_dir, slot=view_slot)


def pair_host(addon, root, data_dir, name, address, port, pair_fn=None):
    pin = generate_pin()
    if pair_fn is not None:
        ok, err_kind = pair_fn(address, int(port), pin)
        if not ok:
            if err_kind == "pin_wrong":
                xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30010))
            elif err_kind == "cancelled":
                return False
            else:
                xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30009, name))
        return ok

    desktop_bin = _cached_desktop_binary(root, data_dir)
    if not desktop_bin:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30016))
        return False
    env = _desktop_env(root, desktop_bin)
    try:
        proc = subprocess.Popen(
            [desktop_bin, "pair", f"{address}:{port}", pin],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError:
        xbmcgui.Dialog().ok(_tr(addon, 30001), _tr(addon, 30009, name))
        return False

    dlg = None
    cancelled = False
    use_window_dialog = hasattr(xbmcgui, "WindowDialog") and hasattr(xbmcgui, "ControlLabel")
    if use_window_dialog:
        dlg = _build_pin_dialog(addon, root, pin)
        dlg.show()
    else:
        dlg = xbmcgui.DialogProgress()
        body = f"[B]{'   '.join(pin)}[/B]\n\n{_tr(addon, 30007)}\n{_tr(addon, 30025)}"
        dlg.create(_tr(addon, 30006), body)

    deadline = time.monotonic() + 120.0
    try:
        while proc.poll() is None:
            if time.monotonic() >= deadline:
                proc.terminate()
                break
            if use_window_dialog:
                if dlg.cancelled:
                    cancelled = True
                    proc.terminate()
                    break
            else:
                if dlg.iscanceled():
                    cancelled = True
                    proc.terminate()
                    break
            time.sleep(0.2)
    finally:
        try:
            dlg.close()
        except Exception:
            pass

    if cancelled:
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
        return False

    try:
        _out, stderr_text = proc.communicate(timeout=3)
    except subprocess.TimeoutExpired:
        proc.kill()
        _out, stderr_text = proc.communicate(timeout=2)

    if proc.returncode == 0:
        # Auto-closes with no OK press; caller goes straight into the paired PC's games.
        return True
    err_kind = "pin_wrong" if "pin" in (stderr_text or "").lower() else "failed"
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
                view_slot="root",
            )
            return
        hosts = list_hosts(root, data_dir, discover_fn=discover_fn)
        if (
            len(hosts) == 1
            and hosts[0].get("paired")
            and hosts[0].get("state") in ("on", "playing")
        ):
            show_games(
                addon,
                handle,
                base_url,
                root,
                data_dir,
                hosts[0]["id"],
                host_name=hosts[0].get("name", ""),
                view_slot="root",
            )
            return
        show_hosts(addon, handle, base_url, root, data_dir, discover_fn=discover_fn, hosts=hosts)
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
        name = params.get("name", "PC")
        address = params.get("address", "")
        ok = pair_host(
            addon,
            root,
            data_dir,
            name,
            address,
            params.get("port", "47989"),
            pair_fn=pair_fn,
        )
        if ok:
            paired = _find_paired_host(root, data_dir, name, address, discover_fn=discover_fn)
            if paired and paired.get("id"):
                show_games(
                    addon,
                    handle,
                    base_url,
                    root,
                    data_dir,
                    paired["id"],
                    host_name=paired.get("name") or name,
                    view_slot="pair",
                )
                return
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
    if len(sys.argv) >= 2 and sys.argv[0].startswith("plugin://"):
        base_url = sys.argv[0]
        handle = int(sys.argv[1])
        query = sys.argv[2] if len(sys.argv) >= 3 else ""
        route(base_url, handle, query)
        return
    addon = xbmcaddon.Addon()
    root = addon.getAddonInfo("path").rstrip("/")
    data_dir = _profile_dir(addon)
    launch_stream(addon, root, data_dir)


if __name__ == "__main__":
    main()
