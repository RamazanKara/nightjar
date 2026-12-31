#!/usr/bin/env python3
"""Checks a finished LG webOS .ipk for what a TV would only show as an app that doesn't start.

Usage: check_webos_package.py <file.ipk> --max-glibc <2.24> [--version <version>]

A TV's loader refuses a program or library that was built for another processor or calling
convention, needs a newer glibc, or needs a library the TV doesn't have, and it does so before
Nightjar can say anything. A bundled library that lacks a function Nightjar looks up fails the
same way. A program that exports functions hands them to LG's libraries in place of the TV's own.
This reads the packed files themselves, so it also catches a wrong library or a stale
file that got into the package after the build.

There are two apps for LG TVs, and only Nightjar Root does anything as root, through Homebrew
Channel's service. The app for every TV must not name that service at all, and Nightjar Root must
name its root command: so neither package can hold the other one's program.
"""

from __future__ import annotations

import argparse
import io
import os
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import gen_webos_repo

PROGRAM = "nightjar"
SDL = "lib/backports/libSDL2-2.0.so.0"
OPUS = "lib/libopus.so.0"
NETWORKS = ("lib/librltsnet.so", "lib/libzt.so")
LOADER = "/lib/ld-linux.so.3"
HOMEBREW_SERVICE = b"org.webosbrew."
ROOT_COMMAND = b"luna://org.webosbrew.hbchannel.service/exec"
# The C library's own parts. Everything else Nightjar uses on a TV (SDL, NDL, Opus, OpenGL ES) it
# opens itself when it runs, so another name here means something was linked by accident.
C_LIBRARY = {"libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1", "ld-linux.so.3"}


def app_files(ipk: Path) -> dict[str, bytes]:
    """The packed files of the app's folder, by their path in it."""
    data = ipk.read_bytes()
    if gen_webos_repo.extract_ar_member(data, "debian-binary") != b"2.0\n":
        raise ValueError(f"{ipk.name}: debian-binary is not 2.0")
    gen_webos_repo.extract_ar_member(data, "control.tar.gz")
    files = {}
    with tarfile.open(fileobj=io.BytesIO(gen_webos_repo.extract_ar_member(data, "data.tar.gz")), mode="r:gz") as tar:
        for member in tar.getmembers():
            match = re.fullmatch(r"(?:\./)?usr/palm/applications/[^/]+/(.+)", member.name)
            if match and not member.isdir():
                if not member.isfile() or match[1] in files or ".." in Path(match[1]).parts:
                    raise ValueError(f"{ipk.name}: invalid or duplicate entry {member.name}")
                files[match[1]] = tar.extractfile(member).read()
    return files


def readelf(data: bytes) -> str:
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "elf"
        path.write_bytes(data)
        return subprocess.run(["readelf", "-hldW", "--dyn-syms", str(path)], capture_output=True, text=True,
                              check=True, env={**os.environ, "LC_ALL": "C"}).stdout


def looked_up(program: bytes, prefix: bytes) -> set[str]:
    """The functions with this prefix the program looks up by name. SDL's settings have names in
    capitals only and are no functions."""
    names = re.findall(rb"(" + prefix + rb"(?:(?!" + prefix + rb")\w)+)\0", program)
    return {name.decode() for name in names if name.upper() != name}


def elf_problems(name: str, report: str) -> list[str]:
    """What in readelf's report would keep a TV from loading this file."""
    problems = []
    if not re.search(r"Class:\s+ELF32\b", report) or not re.search(r"Machine:\s+ARM\s", report):
        problems.append("is not for the TV's 32-bit ARM")
    elif "soft-float ABI" not in report:
        problems.append("does not use the TV's soft-float calling convention")
    for library in sorted(set(re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", report)) - C_LIBRARY):
        problems.append(f"needs {library}, which it cannot count on finding on a TV")
    if name == PROGRAM:
        loader = re.search(r"Requesting program interpreter: ([^\]]+)\]", report)
        if loader is None or loader[1] != LOADER:
            problems.append(f"asks for the loader {loader[1] if loader else 'of no system'}, not {LOADER}")
    else:
        soname = re.search(r"\(SONAME\)\s+Library soname: \[([^\]]+)\]", report)
        if soname is None or soname[1] != name.rsplit("/", 1)[-1]:
            problems.append(f"calls itself {soname[1] if soname else 'nothing'}")
    return [f"{name} {problem}" for problem in problems]


def exported(report: str) -> set[str]:
    symbols = re.findall(r"^\s*\d+:\s+[0-9a-f]+\s+\S+\s+FUNC\s+(?:GLOBAL|WEAK)\s+\S+\s+(\S+)\s+([^\s@]+)", report, re.M)
    return {name for section, name in symbols if section != "UND"}


def package_problems(files: dict[str, bytes], *, inspect=readelf, networks=False) -> list[str]:
    programs = {name: data for name, data in files.items() if data.startswith(b"\x7fELF")}
    # TVs before webOS 5 have no Opus of their own.
    expected = {PROGRAM, SDL, OPUS}
    if networks:
        expected.update(NETWORKS)
    problems = [f"{name} is missing" for name in sorted(expected - programs.keys())]
    problems += [f"{name} does not belong in this package" for name in sorted(programs.keys() - expected)]
    reports = {name: inspect(data) for name, data in sorted(programs.items())}
    for name, report in reports.items():
        problems += elf_problems(name, report)
    if handed_out := sorted(exported(reports.get(PROGRAM, ""))):
        problems.append(f"{PROGRAM} exports {len(handed_out)} functions that would replace the TV's own, "
                        f"such as {', '.join(handed_out[:3])}")
    for name, prefix in ((SDL, b"SDL_"), (OPUS, b"opus_")):
        if name not in reports or PROGRAM not in programs:
            continue
        functions = looked_up(programs[PROGRAM], prefix)
        if not functions:
            problems.append(f"{PROGRAM} looks up no function of {name}; this check no longer sees them")
        lacking = sorted(functions - exported(reports[name]))
        if lacking:
            problems.append(f"{name} lacks {', '.join(lacking)}, which {PROGRAM} looks up")
    return problems


def app_problems(ipk: Path, appinfo: dict, files: dict[str, bytes]) -> list[str]:
    """Whether the package is the app its name says, and holds that app's program."""
    app_id, packed = appinfo.get("id"), appinfo.get("version")
    try:
        name = gen_webos_repo.package_name(app_id, packed)
    except ValueError as error:
        return [str(error)]
    problems = [] if ipk.name == name else [f"it holds {app_id} {packed}, whose package is called {name}"]
    if app_id == gen_webos_repo.ROOT_APP:
        if ROOT_COMMAND not in files.get(PROGRAM, b""):
            problems.append(f"{PROGRAM} has no root command, so it is not the program of Nightjar Root")
    else:
        # Every file, not only the program: a script or a page could make the call as well.
        problems += [f"{name} names Homebrew Channel's service, which only Nightjar Root may use"
                     for name, data in sorted(files.items()) if HOMEBREW_SERVICE in data]
    return problems


def check(ipk: Path, max_glibc: str, version: str | None = None, *, networks=False, sysroot=None) -> None:
    """Raises ValueError with everything that is wrong with the package."""
    files = app_files(ipk)
    problems = package_problems(files, networks=networks)
    appinfo = gen_webos_repo.read_ipk_metadata(ipk)[0]
    problems += app_problems(ipk, appinfo, files)
    packed = appinfo.get("version")
    if version is not None and packed != version:
        problems.append(f"it says version {packed}, not {version}")
    try:
        gen_webos_repo.check_glibc(ipk, max_glibc)
    except ValueError as error:
        problems.append(str(error))
    if problems:
        raise ValueError(f"{ipk.name}: " + "; ".join(problems))
    if networks:
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "protocol/traverse"))
        from verify_networks import check_payload
        if b"Project Nayuki" not in files.get("licenses/CONTRIBUTORS.md", b""):
            raise ValueError("Missing TV sign-in QR code license")
        for name in NETWORKS:
            notice = files.get(f"licenses/{Path(name).name}.notices.txt", b"")
            check_payload(name, files[name], notice, "arm", "webos")
        # Only the build job executes its own binaries. Promotion checks bytes only.
        if sysroot:
            from webos_networks import check_load
            with tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                (root / "lib").mkdir()
                for name in (PROGRAM, *NETWORKS):
                    (root / name).write_bytes(files[name])
                (root / PROGRAM).chmod(0o755)
                check_load(root, sysroot)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("ipk", type=Path)
    parser.add_argument("--max-glibc", required=True, help="the glibc of the oldest TV the package is for, such as 2.24")
    parser.add_argument("--version", help="the version the package must have")
    parser.add_argument("--networks", action="store_true", help="require both providers and matching notices")
    parser.add_argument("--sysroot", type=Path, help="run this build's provider load check under QEMU")
    args = parser.parse_args()
    try:
        check(args.ipk, args.max_glibc, args.version, networks=args.networks or bool(args.sysroot),
              sysroot=args.sysroot)
    except ValueError as error:
        raise SystemExit(f"::error::{error}")
    print(f"{args.ipk.name}: programs and libraries fit TVs with glibc {args.max_glibc}")


if __name__ == "__main__":
    main()
