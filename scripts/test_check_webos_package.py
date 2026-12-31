"""Unit tests for client/scripts/check_webos_package.py."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import check_webos_package as checker
import gen_webos_repo

SCRIPT = Path(__file__).resolve().parent / "package-webos.py"
SPEC = importlib.util.spec_from_file_location("package_webos", SCRIPT)
package_webos = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(package_webos)

# The lines of readelf -hldW --dyn-syms the check reads, from the 8.0.2-rc.12 packages.
HEADER = """  Class:                             ELF32
  Machine:                           ARM
  Flags:                             0x5000200, Version5 EABI, soft-float ABI
"""
NEEDED = " 0x00000001 (NEEDED)                     Shared library: [{}]\n"
SONAME = " 0x0000000e (SONAME)                     Library soname: [{}]\n"
FUNCTION = "    {}: 0003e8f1   {} FUNC    GLOBAL DEFAULT   {} {}\n"
PROGRAM = (HEADER + "      [Requesting program interpreter: /lib/ld-linux.so.3]\n"
           + "".join(NEEDED.format(name) for name in ("libm.so.6", "libpthread.so.0", "libc.so.6", "libdl.so.2"))
           + FUNCTION.format(1, 0, "UND", "getauxval@GLIBC_2.16 (2)"))
SDL = (HEADER + NEEDED.format("librt.so.1") + NEEDED.format("libc.so.6") + SONAME.format("libSDL2-2.0.so.0")
       + FUNCTION.format(7, 60, 11, "SDL_Init") + FUNCTION.format(8, 60, 11, "SDL_webOSCursorVisibility"))
OPUS = (HEADER + NEEDED.format("libc.so.6") + SONAME.format("libopus.so.0")
        + FUNCTION.format(12, 404, 9, "opus_multistream_decode"))

# Names run together where Rust keeps them without an end; only the ones it looks up end in a zero.
BINARY = (b"\x7fELF GLIBC_2.18\0SDL_VIDEO_ALLOW_SCREENSAVERSDL_Init\0SDL_webOSCursorVisibility\0"
          b"SDL_WEBOS_ACCESS_POLICY_KEYS_META\0opus_multistream_decode\0")
FILES = {
    checker.PROGRAM: BINARY,
    checker.SDL: b"\x7fELF sdl GLIBC_2.9\0",
    checker.OPUS: b"\x7fELF opus GLIBC_2.4\0",
    "appinfo.json": b"{}",
}


def problems(files=None, **reports):
    files = dict(FILES if files is None else files)
    shown = {files.get(checker.PROGRAM): reports.get("program", PROGRAM), files.get(checker.SDL): reports.get("sdl", SDL),
             files.get(checker.OPUS): reports.get("opus", OPUS)}
    return checker.package_problems(files, inspect=lambda data: shown.get(data, SDL))


class PackageProblemsTest(unittest.TestCase):
    def test_network_build_requires_both_libraries_with_their_own_sonames(self):
        files = dict(FILES)
        reports = {BINARY: PROGRAM, FILES[checker.SDL]: SDL, FILES[checker.OPUS]: OPUS}
        for path in checker.NETWORKS:
            files[path] = b"\x7fELF " + path.encode()
            reports[files[path]] = HEADER + SONAME.format(Path(path).name)
        self.assertEqual(checker.package_problems(files, inspect=reports.get, networks=True), [])
        self.assertEqual(len(checker.package_problems(files, inspect=reports.get)), 2)
        files.pop("lib/libzt.so")
        self.assertEqual(checker.package_problems(files, inspect=reports.get, networks=True),
                         ["lib/libzt.so is missing"])

    def test_a_real_package_passes(self):
        self.assertEqual(problems(), [])

    def test_older_tvs_need_the_packaged_opus(self):
        without = {name: data for name, data in FILES.items() if name != checker.OPUS}
        self.assertEqual(problems(without), ["lib/libopus.so.0 is missing"])

    def test_a_program_that_hands_out_its_own_functions_is_refused(self):
        # As the webOS 4 package of 8.1.0 did, linked with Zig 0.14.1.
        handed_out = "".join(FUNCTION.format(number, 60, 12, name).replace("GLOBAL", "WEAK  ")
                             for number, name in enumerate(("memcpy", "sin", "__aeabi_memcpy", "memset"), 2))
        self.assertEqual(problems(program=PROGRAM + handed_out),
                         ["nightjar exports 4 functions that would replace the TV's own, such as "
                          "__aeabi_memcpy, memcpy, memset"])

    def test_a_missing_sdl_and_a_stray_library_are_named(self):
        files = {name: data for name, data in FILES.items() if name != checker.SDL}
        files["lib/libSDL2-2.0.so.0"] = b"\x7fELF stray"
        self.assertEqual(problems(files), ["lib/backports/libSDL2-2.0.so.0 is missing",
                                           "lib/libSDL2-2.0.so.0 does not belong in this package"])

    def test_a_library_for_another_processor_or_calling_convention_is_refused(self):
        desktop = SDL.replace("ELF32", "ELF64").replace("  ARM\n", "  Advanced Micro Devices X86-64\n")
        self.assertEqual(problems(sdl=desktop), [f"{checker.SDL} is not for the TV's 32-bit ARM"])
        self.assertEqual(problems(opus=OPUS.replace("soft-float ABI", "hard-float ABI")),
                         [f"{checker.OPUS} does not use the TV's soft-float calling convention"])

    def test_a_library_the_tv_may_not_have_is_refused(self):
        [problem] = problems(program=PROGRAM + NEEDED.format("libdbus-1.so.3"))
        self.assertIn("nightjar needs libdbus-1.so.3", problem)

    def test_a_wrong_loader_or_library_name_is_refused(self):
        self.assertIn("ld-linux-armhf.so.3", problems(program=PROGRAM.replace("ld-linux.so.3", "ld-linux-armhf.so.3"))[0])
        self.assertEqual(problems(sdl=SDL.replace("[libSDL2-2.0.so.0]", "[libSDL2.so]")),
                         [f"{checker.SDL} calls itself libSDL2.so"])

    def test_a_library_without_a_function_nightjar_looks_up_is_refused(self):
        lacking = SDL.replace(" 11 SDL_webOSCursorVisibility", "UND SDL_webOSCursorVisibility")
        self.assertEqual(problems(sdl=lacking),
                         [f"{checker.SDL} lacks SDL_webOSCursorVisibility, which nightjar looks up"])
        # Names the check can't find would let any library pass.
        files = dict(FILES, **{checker.PROGRAM: b"\x7fELF"})
        self.assertEqual(len([p for p in problems(files=files) if "no longer sees them" in p]), 2)


class CheckTest(unittest.TestCase):
    def package(self, folder, binary, app=gen_webos_repo.APP, name=None, **more):
        home = f"usr/palm/applications/{app}"
        data = package_webos.tar_gz([
            (f"{home}/nightjar", binary, 0o755),
            (f"{home}/appinfo.json", json.dumps({"id": app, "version": "8.0.2"}).encode(), 0o644),
            *((f"{home}/{file}", content, 0o644) for file, content in more.items()),
        ])
        ipk = Path(folder) / (name or gen_webos_repo.package_name(app, "8.0.2"))
        ipk.write_bytes(package_webos.ar([("debian-binary", b"2.0\n"), ("control.tar.gz", b""), ("data.tar.gz", data)]))
        return ipk

    @unittest.skipUnless(sys.platform == "linux", "reads a Linux program with readelf")
    def test_every_fault_of_a_packed_file_is_reported_at_once(self):
        host = Path("/bin/true").read_bytes()
        with tempfile.TemporaryDirectory() as folder:
            with self.assertRaises(ValueError) as raised:
                checker.check(self.package(folder, host + b"GLIBC_2.99\0"), "2.28", "9.9.9")
        for fault in ("libSDL2-2.0.so.0 is missing", "nightjar is not for the TV's 32-bit ARM", "version 8.0.2, not 9.9.9",
                      "needs glibc 2.99, above 2.28"):
            self.assertIn(fault, str(raised.exception))

    def test_only_nightjar_root_may_do_something_as_root_and_it_has_to(self):
        plain, root = b"program", b"program \0" + checker.ROOT_COMMAND + b"\0"
        ask = b"luna://org.webosbrew.hbchannel.service/getConfiguration"
        every, rooted = gen_webos_repo.APP, gen_webos_repo.ROOT_APP
        name = "com.butterpollo.nightjar_8.0.2_arm.ipk"
        for case, fault in (
            (dict(app=every, binary=plain), None),
            (dict(app=rooted, binary=root), None),
            (dict(app=every, binary=root), "nightjar names Homebrew Channel's service, which only Nightjar Root may use"),
            (dict(app=every, binary=ask), "nightjar names Homebrew Channel's service"),
            (dict(app=every, binary=plain, helper=root), "helper names Homebrew Channel's service"),
            (dict(app=rooted, binary=plain), "nightjar has no root command"),
            (dict(app=rooted, binary=ask), "nightjar has no root command"),
            # The address every TV's update comes from must never hold the other app.
            (dict(app=rooted, binary=root, name=name), "whose package is called com.butterpollo.nightjar.root_8.0.2_arm-rooted.ipk"),
            (dict(app="com.example.tv", binary=plain, name=name), "no Nightjar app"),
        ):
            with self.subTest(case), tempfile.TemporaryDirectory() as folder:
                ipk = self.package(folder, **case)
                problems = checker.app_problems(ipk, gen_webos_repo.read_ipk_metadata(ipk)[0], checker.app_files(ipk))
                self.assertEqual(len(problems), 0 if fault is None else 1, problems)
                self.assertIn(fault or "", "".join(problems))

    @unittest.skipUnless(sys.platform == "linux", "reads a Linux program with readelf")
    def test_the_whole_check_looks_at_which_app_it_is(self):
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(ValueError, "nightjar has no root command"):
            checker.check(self.package(folder, Path("/bin/true").read_bytes(), gen_webos_repo.ROOT_APP), "9.9")

    def test_an_unreadable_program_is_an_error(self):
        with self.assertRaises(subprocess.CalledProcessError):
            checker.readelf(b"not a program")


if __name__ == "__main__":
    unittest.main()
