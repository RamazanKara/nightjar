"""Tests for Flatpak installation detection, update checks, and launch argv."""

from __future__ import annotations

import subprocess
import sys
import unittest
from pathlib import Path
from typing import Any, Mapping, Sequence

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "py_modules"))

from nightjar_decky.config import FLATPAK_APP_ID
from nightjar_decky.flatpak import (
    FlatpakInstall,
    apply_update,
    build_launch_argv,
    build_session_env,
    check_update,
    clean_subprocess_env,
    detect_installation,
    flatpak_cli_env,
    parse_flatpak_info,
    parse_remote_updates,
)
from nightjar_decky.launcher import launch_flatpak

SAMPLE_FLATPAK_INFO = """Nightjar - Stream games from your PC

          ID: io.github.ramazankara.nightjar
         Ref: app/io.github.ramazankara.nightjar/x86_64/stable
        Arch: x86_64
      Branch: stable
     Version: 7.4.0
      Origin: flathub
Installation: user
      Commit: deadbeef1111
"""


class FlatpakTests(unittest.TestCase):
    def test_clean_subprocess_env_strips_decky_runtime_vars(self) -> None:
        cleaned = clean_subprocess_env(
            {
                "HOME": "/home/deck",
                "WAYLAND_DISPLAY": "wayland-0",
                "LD_LIBRARY_PATH": "/tmp/_MEI123",
                "LD_PRELOAD": "/tmp/fake.so",
                "PYTHONHOME": "/tmp/_MEI123",
                "PYTHONPATH": "/tmp/_MEI123/lib",
            }
        )
        self.assertEqual(cleaned["HOME"], "/home/deck")
        self.assertEqual(cleaned["WAYLAND_DISPLAY"], "wayland-0")
        self.assertNotIn("LD_LIBRARY_PATH", cleaned)
        self.assertNotIn("LD_PRELOAD", cleaned)
        self.assertNotIn("PYTHONHOME", cleaned)
        self.assertNotIn("PYTHONPATH", cleaned)

    def test_build_session_env_overrides_root_home_and_fills_session_sockets(self) -> None:
        existing_dirs = {"/run/user/1000"}
        existing_paths = {
            "/run/user/1000/bus",
            "/run/user/1000/gamescope-0",
            "/run/user/1000/wayland-0",
            "/tmp/.X11-unix/X0",
        }
        session = build_session_env(
            Path("/home/deck"),
            user_name="deck",
            base_env={"HOME": "/root", "PATH": "/usr/bin", "WAYLAND_DISPLAY": "wayland-0"},
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in existing_paths,
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: p == "/run/user/1000/gamescope-0",
        )
        self.assertEqual(session["HOME"], str(Path("/home/deck")))
        self.assertEqual(session["XDG_RUNTIME_DIR"], "/run/user/1000")
        self.assertEqual(session["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1000/bus")
        # Game Mode: no Wayland display for Flatpak to bind; gamescope's own variables
        # tell Nightjar, and it runs on the games Xwayland (nightjar#340).
        self.assertNotIn("WAYLAND_DISPLAY", session)
        self.assertEqual(session["GAMESCOPE_WAYLAND_DISPLAY"], "gamescope-0")
        self.assertEqual(session["XDG_CURRENT_DESKTOP"], "gamescope")
        self.assertEqual(session["DISPLAY"], ":0")

        # A live gamescope prefers the games display over the Steam UI's :0.
        games = build_session_env(
            Path("/home/deck"),
            base_env={"HOME": "/root", "XDG_RUNTIME_DIR": "/run/user/1000", "DISPLAY": ":0"},
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in {"/run/user/1000/gamescope-0", "/tmp/.X11-unix/X1", "/run/user/1000/bus"},
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: p in {"/run/user/1000/gamescope-0", "/tmp/.X11-unix/X1"},
        )
        self.assertEqual(games["DISPLAY"], ":1")
        steam_display = build_session_env(
            Path("/home/deck"),
            base_env={
                "HOME": "/root",
                "XDG_RUNTIME_DIR": "/run/user/1000",
                "STEAM_GAME_DISPLAY_0": ":2",
            },
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in {"/run/user/1000/gamescope-0"},
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: p in {"/run/user/1000/gamescope-0", "/tmp/.X11-unix/X2"},
        )
        self.assertEqual(steam_display["DISPLAY"], ":2")

        # Desktop Mode with a stale gamescope-0 file but a live wayland-0: the live
        # socket wins (socket files outlive their compositor across mode switches).
        stale = build_session_env(
            Path("/home/deck"),
            base_env={"HOME": "/root", "XDG_RUNTIME_DIR": "/run/user/1000"},
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in {"/run/user/1000/gamescope-0", "/run/user/1000/wayland-0"},
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: p == "/run/user/1000/wayland-0",
        )
        self.assertEqual(stale["WAYLAND_DISPLAY"], "wayland-0")
        self.assertNotIn("GAMESCOPE_WAYLAND_DISPLAY", stale)

        # A root service env's wrong-uid runtime dir is replaced by the Deck user's.
        wrong_uid = build_session_env(
            Path("/home/deck"),
            base_env={
                "HOME": "/root",
                "XDG_RUNTIME_DIR": "/run/user/0",
                "WAYLAND_DISPLAY": "wayland-0",
                "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/0/bus",
            },
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in {"/run/user/1000/wayland-0", "/run/user/1000/bus"},
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: False,
        )
        self.assertEqual(wrong_uid["XDG_RUNTIME_DIR"], "/run/user/1000")
        self.assertEqual(wrong_uid["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1000/bus")
        self.assertEqual(wrong_uid["WAYLAND_DISPLAY"], "wayland-0")

        # Falls back to wayland-0 when no live gamescope socket is there and preserves
        # explicit values (a stale gamescope-0 file alone does not count).
        preserved = build_session_env(
            Path("/home/deck"),
            base_env={
                "HOME": "/root",
                "XDG_RUNTIME_DIR": "/run/user/1000",
                "DISPLAY": ":1",
            },
            uid=1000,
            is_posix=True,
            path_exists=lambda p: p in {"/run/user/1000/wayland-0", "/tmp/.X11-unix/X0"},
            path_is_dir=lambda p: p in existing_dirs,
            socket_connectable=lambda p: False,
        )
        self.assertEqual(preserved["HOME"], str(Path("/home/deck")))
        self.assertEqual(preserved["WAYLAND_DISPLAY"], "wayland-0")
        self.assertEqual(preserved["DISPLAY"], ":1")
        self.assertNotIn("DBUS_SESSION_BUS_ADDRESS", preserved)

    def test_parse_flatpak_info_and_updates(self) -> None:
        info = parse_flatpak_info(SAMPLE_FLATPAK_INFO)
        self.assertTrue(info.installed)
        self.assertEqual(info.version, "7.4.0")
        self.assertEqual(info.branch, "stable")
        self.assertEqual(info.origin, "flathub")
        self.assertEqual(info.installation, "user")
        self.assertEqual(info.commit, "deadbeef1111")

        updates_stdout = (
            "org.other.App\tstable\t1.0\taaaa\n"
            f"{FLATPAK_APP_ID}\tbeta\t7.5.0-beta\tbbbb\n"
            f"{FLATPAK_APP_ID}\tstable\t7.4.1\tcccc\n"
        )
        matched = parse_remote_updates(updates_stdout, branch="stable")
        self.assertIsNotNone(matched)
        assert matched is not None
        self.assertEqual(matched["version"], "7.4.1")
        self.assertEqual(matched["commit"], "cccc")
        self.assertIsNone(parse_remote_updates("org.other.App\tstable\t1.0\taaaa\n", branch="stable"))

    def test_check_and_apply_update_with_fake_runner(self) -> None:
        calls: list[list[str]] = []
        updated_flag = {"done": False}

        def fake_runner(
            argv: Sequence[str],
            env: Mapping[str, str],
            timeout: float,
        ) -> subprocess.CompletedProcess[str]:
            del env, timeout
            cmd = list(argv)
            calls.append(cmd)
            if cmd[1] == "info":
                out = (
                    SAMPLE_FLATPAK_INFO.replace("7.4.0", "7.4.1").replace(
                        "deadbeef1111", "cafebabe2222"
                    )
                    if updated_flag["done"]
                    else SAMPLE_FLATPAK_INFO
                )
                return subprocess.CompletedProcess(cmd, 0, stdout=out, stderr="")
            if cmd[1] == "remote-ls":
                return subprocess.CompletedProcess(
                    cmd,
                    0,
                    stdout=f"{FLATPAK_APP_ID}\tstable\t7.4.1\tcafebabe2222\n",
                    stderr="",
                )
            if cmd[1] == "update":
                updated_flag["done"] = True
                return subprocess.CompletedProcess(cmd, 0, stdout="Updating...\n", stderr="")
            return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="unexpected command")

        install = detect_installation(runner=fake_runner, env={"HOME": "/home/deck"})
        self.assertTrue(install.installed)

        check = check_update(runner=fake_runner, env={"HOME": "/home/deck"})
        self.assertTrue(check["checked"])
        self.assertTrue(check["update_available"])
        self.assertEqual(check["current_version"], "7.4.0")
        self.assertEqual(check["available_version"], "7.4.1")
        self.assertIn("--user", calls[-1])

        applied = apply_update(runner=fake_runner, env={"HOME": "/home/deck"})
        self.assertTrue(applied["ok"])
        self.assertTrue(applied["updated"])
        self.assertEqual(applied["version"], "7.4.1")
        self.assertIn(f"{FLATPAK_APP_ID}//stable", calls[-2])

    def test_flatpak_cli_commands_force_c_locale_for_non_english_steamos(self) -> None:
        seen_envs: list[dict[str, str]] = []

        def fake_runner(
            argv: Sequence[str],
            env: Mapping[str, str],
            timeout: float,
        ) -> subprocess.CompletedProcess[str]:
            del timeout
            seen_envs.append(dict(env))
            cmd = list(argv)
            if cmd[1] == "info":
                return subprocess.CompletedProcess(cmd, 0, stdout=SAMPLE_FLATPAK_INFO, stderr="")
            if cmd[1] == "remote-ls":
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
            if cmd[1] == "update":
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
            return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="unexpected")

        localized_env = {
            "HOME": "/home/deck",
            "LANG": "de_DE.UTF-8",
            "LC_ALL": "ja_JP.UTF-8",
            "LANGUAGE": "tr:de:en",
            "LD_LIBRARY_PATH": "/tmp/_MEI123",
        }
        cli_env = flatpak_cli_env(localized_env)
        self.assertEqual(cli_env["LC_ALL"], "C")
        self.assertEqual(cli_env["LANG"], "C")
        self.assertNotIn("LANGUAGE", cli_env)
        self.assertNotIn("LD_LIBRARY_PATH", cli_env)
        # GUI launch helper keeps the user's locale untouched.
        self.assertEqual(clean_subprocess_env(localized_env)["LANG"], "de_DE.UTF-8")

        detect_installation(runner=fake_runner, env=localized_env)
        check_update(runner=fake_runner, env=localized_env)
        apply_update(runner=fake_runner, env=localized_env)
        self.assertGreaterEqual(len(seen_envs), 5)
        for passed in seen_envs:
            self.assertEqual(passed.get("LC_ALL"), "C")
            self.assertEqual(passed.get("LANG"), "C")
            self.assertNotIn("LANGUAGE", passed)

    def test_build_launch_argv_and_detached_launch(self) -> None:
        self.assertEqual(
            build_launch_argv(),
            ["flatpak", "run", FLATPAK_APP_ID],
        )
        self.assertEqual(
            build_launch_argv("host-uuid-1"),
            ["flatpak", "run", FLATPAK_APP_ID, "--host", "host-uuid-1"],
        )
        self.assertEqual(
            build_launch_argv("host-uuid-1", "Hollow Knight", branch="stable"),
            [
                "flatpak",
                "run",
                "--branch=stable",
                FLATPAK_APP_ID,
                "stream",
                "host-uuid-1",
                "Hollow Knight",
            ],
        )
        # Leading '-' host/app names use inline --host=/--app= so Nightjar's CLI accepts them.
        self.assertEqual(
            build_launch_argv("--my-pc"),
            ["flatpak", "run", FLATPAK_APP_ID, "--host=--my-pc"],
        )
        self.assertEqual(
            build_launch_argv("-pc", "-game", branch="stable"),
            [
                "flatpak",
                "run",
                "--branch=stable",
                FLATPAK_APP_ID,
                "--host=-pc",
                "--app=-game",
                "--quit-on-exit",
            ],
        )
        self.assertEqual(
            build_launch_argv("my-pc", "--dash-game"),
            [
                "flatpak",
                "run",
                FLATPAK_APP_ID,
                "--host=my-pc",
                "--app=--dash-game",
                "--quit-on-exit",
            ],
        )
        # NUL bytes are dropped safely.
        self.assertEqual(
            build_launch_argv("bad\x00host", "bad\x00app"),
            ["flatpak", "run", FLATPAK_APP_ID],
        )

        captured: dict[str, Any] = {}

        class _DummyProc:
            pid = 4321

        def fake_popen(argv: list[str], **kwargs: Any) -> _DummyProc:
            captured["argv"] = argv
            captured["kwargs"] = kwargs
            return _DummyProc()

        res = launch_flatpak(
            host_ref="host-uuid-1",
            app_ref="Hollow Knight",
            install=FlatpakInstall(installed=True, branch="stable"),
            popen=fake_popen,
            env={"HOME": "/home/deck", "LD_PRELOAD": "/bad.so"},
        )
        self.assertTrue(res["ok"])
        self.assertEqual(res["pid"], 4321)
        self.assertEqual(
            captured["argv"],
            [
                "flatpak",
                "run",
                "--branch=stable",
                FLATPAK_APP_ID,
                "stream",
                "host-uuid-1",
                "Hollow Knight",
            ],
        )
        self.assertNotIn("LD_PRELOAD", captured["kwargs"]["env"])


if __name__ == "__main__":
    unittest.main()
