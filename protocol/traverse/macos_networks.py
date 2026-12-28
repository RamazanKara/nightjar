"""Verify each signed macOS provider slice against its own license inventory."""

import argparse
import hashlib
from pathlib import Path
import re
import struct

from verify_networks import check_inventory

CPU = {"arm64": 0x0100000C, "x86_64": 0x01000007}


def slices(binary, arch):
    """Read lipo's big-endian fat headers and check the actual 64-bit dylibs."""
    if arch == "universal":
        entry = {b"\xca\xfe\xba\xbe": ">IIIII", b"\xca\xfe\xba\xbf": ">IIQQII"}.get(binary[:4])
        if not entry or binary[4:8] != struct.pack(">I", 2):
            raise ValueError("Expected a universal Mach-O with two slices")
        table_end = 8 + 2 * struct.calcsize(entry)
        if table_end > len(binary):
            raise ValueError("Truncated Mach-O slice table")
        parts = {}
        end = table_end
        # lipo may put Intel first even though the notices always start with arm64.
        entries = struct.iter_unpack(entry, binary[8:table_end])
        for cpu, _, offset, size, *_ in sorted(entries, key=lambda row: row[2]):
            if offset < end or offset + size > len(binary) or cpu in parts:
                raise ValueError("Invalid Mach-O slice table")
            end = offset + size
            parts[cpu] = binary[offset:end]
        want = CPU
    else:
        parts = {CPU[arch]: binary}
        want = {arch: CPU[arch]}
    for name, cpu in want.items():
        part = parts.get(cpu, b"")
        # mach_header_64 begins with magic, cputype, cpusubtype, filetype (MH_DYLIB).
        if len(part) < 32 or struct.unpack_from("<II4xI", part) != (0xFEEDFACF, cpu, 6):
            raise ValueError(f"Expected a {name} Mach-O dylib")
        yield name, part


def notices(library, binary, text, arch, refresh):
    if arch == "universal":
        fields = re.split(r"(?m)^(arm64|x86_64)\n", text)
        if fields[0] or fields[1::2] != ["arm64", "x86_64"]:
            raise ValueError(f"{library}: expected arm64 and x86_64 inventories")
        records = dict(zip(fields[1::2], fields[2::2]))
    else:
        records = {arch: text}

    updated = []
    for name, part in slices(binary, arch):
        record = records[name]
        header, _, body = record.partition("\n")
        if (not re.fullmatch(re.escape(library) + r" SHA256 [a-f0-9]{64}", header)
                or re.search(r"(?m)^\S+ SHA256 ", body) or "\n--- " not in record):
            raise ValueError(f"{library}: invalid {name} notice")
        expected = f"{library} SHA256 {hashlib.sha256(part).hexdigest()}"
        if not refresh and header != expected:
            raise ValueError(f"{library}: {name} digest does not match signed slice")
        go_arch = "amd64" if name == "x86_64" else name
        check_inventory(library, part, record, go_arch, platform="darwin")
        if arch == "universal":
            updated.append(name + "\n")
        updated.append(expected + "\n" + body)
    return "".join(updated)


def verify(app, arch, *, refresh=False):
    """Refresh only between signing the dylibs and sealing the outer app."""
    contents = app / "Contents"
    updates = {}
    for library in ("librltsnet.dylib", "libzt.dylib"):
        path = contents / "Frameworks" / library
        notice = contents / "Resources/Licenses" / (library + ".notices.txt")
        for item in (path, notice):
            if item.is_symlink() or not item.is_file():
                raise ValueError(f"Expected a regular file at {item}")
        updates[notice] = notices(library, path.read_bytes(), notice.read_text(encoding="utf-8"), arch, refresh)
    if refresh:
        for path, text in updates.items():
            path.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("arch", choices=(*CPU, "universal"))
    parser.add_argument("--refresh", action="store_true", help="Update slice digests after signing dylibs")
    args = parser.parse_args()
    verify(args.app, args.arch, refresh=args.refresh)
