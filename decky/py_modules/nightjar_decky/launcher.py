"""Detached Flatpak launcher for starting or resuming Nightjar from SteamOS Quick Access."""

from __future__ import annotations

import os
import subprocess
from typing import Any, Callable, Mapping

from ._compat import shlex_join
from .flatpak import FlatpakInstall, build_launch_argv, clean_subprocess_env

PopenFactory = Callable[..., Any]


def launch_flatpak(
    host_ref: str | None = None,
    app_ref: str | None = None,
    *,
    install: FlatpakInstall | None = None,
    flatpak_bin: str = "flatpak",
    popen: PopenFactory = subprocess.Popen,
    env: Mapping[str, str] | None = None,
) -> dict[str, Any]:
    """Spawn Nightjar Flatpak detached without blocking Decky's event loop."""
    if install is not None and not install.installed:
        return {
            "ok": False,
            "pid": None,
            "argv": [],
            "command": "",
            "error": install.error or "Nightjar Flatpak is not installed",
        }

    branch = install.branch if install is not None else None
    argv = build_launch_argv(
        host_ref=host_ref,
        app_ref=app_ref,
        branch=branch,
        flatpak_bin=flatpak_bin,
    )
    clean_env = clean_subprocess_env(env)
    if clean_env.get("GAMESCOPE_WAYLAND_DISPLAY"):
        # Game Mode: keep Flatpak off every Wayland socket (its wayland-0 autodiscovery
        # would bind gamescope's wlserver or a stale desktop socket and the window would
        # never be shown) and put Nightjar on gamescope's Xwayland like a Steam game
        # (nightjar#340).
        insert_at = argv.index("run") + 1 if "run" in argv else 1
        argv[insert_at:insert_at] = ["--nosocket=wayland", "--socket=x11"]
    kwargs: dict[str, Any] = {
        "env": clean_env,
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
    }
    if os.name == "posix":
        kwargs["start_new_session"] = True

    try:
        proc = popen(argv, **kwargs)
    except FileNotFoundError:
        return {
            "ok": False,
            "pid": None,
            "argv": argv,
            "command": shlex_join(argv),
            "error": "flatpak binary not found",
        }
    except OSError as exc:
        return {
            "ok": False,
            "pid": None,
            "argv": argv,
            "command": shlex_join(argv),
            "error": str(exc),
        }

    return {
        "ok": True,
        "pid": getattr(proc, "pid", None),
        "argv": argv,
        "command": shlex_join(argv),
        "error": None,
    }
