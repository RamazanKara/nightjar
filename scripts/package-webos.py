#!/usr/bin/env python3
"""Packages Nightjar for LG webOS as an .ipk that webOS Dev Manager or `ares-install` installs.

Usage: package-webos.py --binary <nightjar> --package-dir protocol/webos/package --version 6.5.0
                        --out <dir> [--lib <file>]... [--sdl <libSDL2-2.0.so.0>]

The .ipk is an `ar` archive of `debian-binary`, `control.tar.gz` and `data.tar.gz`, written here
byte by byte: GNU `ar` ends each member name with `/`, which webOS's installer rejects ("Failed to
extract package"). `data.tar.gz` holds the app in `usr/palm/applications/<id>/` and the package
descriptor `usr/palm/packages/<id>/packageinfo.json`, without which an install registers nothing.
Timestamps and owners are fixed, so the same inputs give the same bytes.
"""

import argparse
import gzip
import io
import json
import tarfile
from pathlib import Path

EPOCH = 1262304000  # 2010-01-01, a fixed time old opkg builds accept


def tar_gz(entries):
    """entries: (path, bytes or None for a directory, mode)"""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.GNU_FORMAT) as tar:
        for path, data, mode in entries:
            info = tarfile.TarInfo(path)
            info.mtime = EPOCH
            info.uid = info.gid = 0
            info.uname = info.gname = "root"
            info.mode = mode
            if data is None:
                info.type = tarfile.DIRTYPE
                tar.addfile(info)
            else:
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
    out = io.BytesIO()
    with gzip.GzipFile(fileobj=out, mode="wb", mtime=EPOCH, compresslevel=9) as gz:
        gz.write(raw.getvalue())
    return out.getvalue()


def ar(members):
    out = bytearray(b"!<arch>\n")
    for name, data in members:
        header = (
            name.ljust(16)
            + str(EPOCH).ljust(12)
            + "0".ljust(6)
            + "0".ljust(6)
            + "100644".ljust(8)
            + str(len(data)).ljust(10)
            + "`\n"
        )
        assert len(header) == 60
        out += header.encode("ascii") + data
        if len(data) % 2:
            out += b"\n"
    return bytes(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--package-dir", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--lib", action="append", default=[], type=Path,
                        help="a library to ship in the app's lib/ folder")
    parser.add_argument("--sdl", type=Path,
                        help="an SDL2 build to use instead of the TV's (lib/backports/)")
    parser.add_argument("--notice", action="append", default=[], type=Path,
                        help="a license notice to ship in the app's licenses/ folder")
    args = parser.parse_args()

    appinfo = json.loads((args.package_dir / "appinfo.json").read_text())
    appinfo["version"] = args.version
    app_id = appinfo["id"]
    app_dir = f"usr/palm/applications/{app_id}"
    pkg_dir = f"usr/palm/packages/{app_id}"

    files = [
        (f"{app_dir}/{appinfo['main']}", args.binary.read_bytes(), 0o755),
        (f"{app_dir}/appinfo.json", (json.dumps(appinfo, indent=4) + "\n").encode(), 0o644),
    ]
    # The icons and, where appinfo names one, the splash webOS shows while the app starts.
    images = {appinfo["icon"], appinfo["largeIcon"]} | ({appinfo["splashBackground"]} if "splashBackground" in appinfo else set())
    for icon in sorted(images):
        files.append((f"{app_dir}/{icon}", (args.package_dir / icon).read_bytes(), 0o644))
    for lib in args.lib:
        files.append((f"{app_dir}/lib/{lib.name}", lib.read_bytes(), 0o755))
    if args.sdl:
        files.append((f"{app_dir}/lib/backports/libSDL2-2.0.so.0", args.sdl.read_bytes(), 0o755))
    for notice in args.notice:
        files.append((f"{app_dir}/licenses/{notice.name}", notice.read_bytes(), 0o644))
    packageinfo = {
        "app": app_id,
        "id": app_id,
        "loc_name": appinfo["title"],
        "package_format_version": 2,
        "vendor": appinfo["vendor"],
        "version": args.version,
    }
    files.append((f"{pkg_dir}/packageinfo.json", (json.dumps(packageinfo, indent=4) + "\n").encode(), 0o644))

    dirs = set()
    for path, _, _ in files:
        parts = path.split("/")[:-1]
        for i in range(1, len(parts) + 1):
            dirs.add("/".join(parts[:i]))
    entries = [(f"{d}/", None, 0o755) for d in sorted(dirs)]
    entries += [(p, data, mode) for p, data, mode in sorted(files)]
    data_tar = tar_gz(entries)

    installed_kib = (sum(len(d) for _, d, _ in files) + 1023) // 1024
    control = (
        f"Package: {app_id}\n"
        f"Version: {args.version}\n"
        "Section: misc\n"
        "Priority: optional\n"
        "Architecture: arm\n"
        f"Installed-Size: {installed_kib}\n"
        "Maintainer: Nightjar contributors\n"
        f"Description: {appinfo['appDescription']}\n"
        "webOS-Package-Format-Version: 2\n"
        "webOS-Packager-Version: nightjar-package-webos\n"
    )
    control_tar = tar_gz([("control", control.encode(), 0o644)])

    ipk = ar([
        ("debian-binary", b"2.0\n"),
        ("control.tar.gz", control_tar),
        ("data.tar.gz", data_tar),
    ])
    args.out.mkdir(parents=True, exist_ok=True)
    path = args.out / f"{app_id}_{args.version}_arm.ipk"
    path.write_bytes(ipk)
    print(f"{path} ({len(ipk) // 1024} KiB)")


if __name__ == "__main__":
    main()
