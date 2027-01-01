#!/usr/bin/env python3
"""Merge arm64 and x86_64 Nightjar.app bundles into a single Universal macOS .dmg.

Combines shared Mach-O binaries (`Nightjar.app/Contents/MacOS/nightjar` and all linked dylibs)
via `lipo -create`, preserves the arm64-only PyroWave license and any optional Vulkan runtime,
re-signs the universal bundle inside out, and wraps `Nightjar.app` plus an
`/Applications` symlink into a compressed Finder `.dmg` using stock macOS `hdiutil`.

The universal Mach-O merge structure and Info.plist provenance handling follow Moonlight V+ PC
(https://github.com/qiin2333/moonlight-qt, GPL-3.0, PR #326: `scripts/macos-universal.py` and
`scripts/package-macos-app.sh`), adapted for Nightjar's runtime-loaded KosmicKrisp Vulkan stack.
"""

from __future__ import annotations

import argparse
import filecmp
import os
from pathlib import Path
import plistlib
import shutil
import stat
import subprocess
import sys
import tempfile

from macos_dmg import create_dmg

REQUIRED_ARCHS = frozenset({"arm64", "x86_64"})
# Canonical macOS bundle identifier kept identical across arm64, x86_64 and upgrades so TCC grants survive.
BUNDLE_ID = "io.github.ramazankara.nightjar.macos"
DEFAULT_ENTITLEMENTS = Path(__file__).resolve().parent / "packaging/macos/entitlements.plist"
# The USB helper beside Nightjar and the name it is signed under (package-macos.py).
USB_HELPER = "nightjar-usb-helper"
USB_HELPER_ID = "io.github.ramazankara.nightjar.usb-helper"


def codesign_command(
    sign_identity: str,
    target: Path,
    *,
    identifier: str | None = None,
    entitlements: Path | None = None,
) -> list[str]:
    """Builds a `codesign` command for ad-hoc (`-`) or notarization-ready Developer ID signing."""
    cmd = ["codesign", "--force", "--sign", sign_identity]
    if sign_identity != "-":
        cmd += ["--options", "runtime", "--timestamp"]
        if entitlements is not None:
            cmd += ["--entitlements", str(entitlements)]
    if identifier is not None:
        cmd += ["--identifier", identifier]
    cmd.append(str(target))
    return cmd
MACH_MAGIC = frozenset(
    bytes.fromhex(magic)
    for magic in (
        "feedface",
        "cefaedfe",
        "feedfacf",
        "cffaedfe",
        "cafebabe",
        "bebafeca",
        "cafebabf",
        "bfbafeca",
    )
)
# Build-host provenance keys that may differ between arm64 and x86_64 runners.
PLIST_BUILD_KEYS = frozenset(
    {
        "BuildMachineOSBuild",
        "DTCompiler",
        "DTPlatformBuild",
        "DTPlatformVersion",
        "DTSDKBuild",
        "DTSDKName",
        "DTXcode",
        "DTXcodeBuild",
    }
)
# Runtime-loaded Apple Silicon libraries (never LC_LOAD_DYLIB-linked by nightjar).
ARM64_ONLY_FRAMEWORKS = frozenset(
    {
        "libvulkan.1.dylib",
        "libvulkan_kosmickrisp.dylib",
        "libpyrowave-shared.dylib",
    }
)
ARM64_ONLY_LICENSE_DIRS = frozenset(
    {
        "Mesa",
        "SPIRV-Tools",
        "SPIRV-Headers",
        "Vulkan-Loader",
    }
)


def is_macho(path: Path) -> bool:
    """Returns True if `path` begins with a 32/64-bit thin or fat Mach-O magic header."""
    with path.open("rb") as src:
        return src.read(4) in MACH_MAGIC


def is_arm64_only_allowed(rel: Path) -> bool:
    """Returns True for Apple Silicon-only runtime PyroWave/KosmicKrisp files inside Nightjar.app."""
    parts = rel.parts
    if parts == ("Contents", "Frameworks") or (
        len(parts) == 3
        and parts[:2] == ("Contents", "Frameworks")
        and parts[2] in ARM64_ONLY_FRAMEWORKS
    ):
        return True
    if parts in (
        ("Contents", "Resources", "vulkan"),
        ("Contents", "Resources", "vulkan", "icd.d"),
        ("Contents", "Resources", "vulkan", "icd.d", "kosmickrisp_icd.json"),
    ):
        return True
    if len(parts) >= 4 and parts[:3] == ("Contents", "Resources", "Licenses"):
        if parts[3] in ARM64_ONLY_LICENSE_DIRS:
            return True
        if len(parts) == 4 and parts[3].startswith("PyroWave-SDK-"):
            return True
    return False


def _parse_version_tuple(version: str) -> tuple[int, ...]:
    return tuple(int(part) for part in version.split("."))


def merge_info_plist(arm_bytes: bytes, intel_bytes: bytes) -> bytes:
    """Validates and merges two Info.plist payloads, taking the stricter LSMinimumSystemVersion."""
    left = plistlib.loads(arm_bytes)
    right = plistlib.loads(intel_bytes)
    differences = {k for k in left.keys() | right.keys() if left.get(k) != right.get(k)}
    disallowed = differences - PLIST_BUILD_KEYS - {"LSMinimumSystemVersion"}
    if disallowed:
        raise ValueError(f"mismatched Info.plist keys: {sorted(disallowed)}")
    if left.get("CFBundleIdentifier") != BUNDLE_ID:
        raise ValueError(
            f"unexpected CFBundleIdentifier {left.get('CFBundleIdentifier')!r}; expected {BUNDLE_ID!r}"
        )
    merged = dict(left)
    if "LSMinimumSystemVersion" in differences:
        left_min = str(left.get("LSMinimumSystemVersion", "13.0"))
        right_min = str(right.get("LSMinimumSystemVersion", "13.0"))
        merged["LSMinimumSystemVersion"] = (
            left_min
            if _parse_version_tuple(left_min) >= _parse_version_tuple(right_min)
            else right_min
        )
    return plistlib.dumps(merged)


def bundle_entries(bundle: Path, *, skip_signatures: bool = False) -> dict[Path, int]:
    """Lists every relative path inside `bundle` and its POSIX file type, rejecting unsafe symlinks."""
    root = bundle.resolve()
    result: dict[Path, int] = {}
    for path in bundle.rglob("*"):
        rel = path.relative_to(bundle)
        if skip_signatures and (
            "_CodeSignature" in rel.parts
            or (
                path.name == "CodeResources"
                and path.is_symlink()
                and "_CodeSignature" in path.readlink().parts
            )
        ):
            continue
        kind = stat.S_IFMT(path.lstat().st_mode)
        if kind == stat.S_IFLNK:
            target = path.readlink()
            if target.is_absolute() or not path.resolve(strict=True).is_relative_to(root):
                raise ValueError(f"{rel}: symlink leaves the bundle")
        elif kind not in (stat.S_IFDIR, stat.S_IFREG):
            raise ValueError(f"{rel}: unsupported file type")
        result[rel] = kind
    return result


def _default_run(cmd: list[str]) -> None:
    subprocess.run(cmd, check=True)


def _default_output(cmd: list[str]) -> str:
    return subprocess.check_output(cmd, text=True).strip()


def merge_binary(
    arm: Path,
    intel: Path,
    dest: Path,
    scratch: Path,
    *,
    run_cmd=_default_run,
    cmd_output=_default_output,
) -> None:
    """Combines arm64 and x86_64 slices of a Mach-O file via `lipo -create` and strips old signatures."""
    arm_archs = cmd_output(["lipo", "-archs", str(arm)]).split()
    intel_archs = cmd_output(["lipo", "-archs", str(intel)]).split()
    if set(arm_archs) == REQUIRED_ARCHS and filecmp.cmp(arm, intel, shallow=False):
        shutil.copyfile(arm, dest)
    else:
        slices: list[Path] = []
        for idx, (path, arch, found) in enumerate(
            ((arm, "arm64", arm_archs), (intel, "x86_64", intel_archs))
        ):
            if arch not in found:
                raise ValueError(f"{path}: missing {arch} slice (found {', '.join(found)})")
            if len(found) > 1:
                thin = scratch / f"thin-{idx}-{arch}-{path.name}"
                run_cmd(["lipo", str(path), "-thin", arch, "-output", str(thin)])
                path = thin
            slices.append(path)
        run_cmd(["lipo", "-create", str(slices[0]), str(slices[1]), "-output", str(dest)])
    run_cmd(["codesign", "--remove-signature", str(dest)])
    shutil.copymode(arm, dest)


def merge_bundles(
    arm: Path,
    intel: Path,
    output_app: Path,
    *,
    sign_identity: str | None = "-",
    entitlements: Path | None = None,
    run_cmd=_default_run,
    cmd_output=_default_output,
) -> dict[str, object]:
    """Merges `arm` (arm64) and `intel` (x86_64) Nightjar.app bundles into `output_app`."""
    if os.path.lexists(output_app) or any(
        output_app.resolve().is_relative_to(p.resolve()) for p in (arm, intel)
    ):
        raise ValueError(f"{output_app}: choose a new output path outside the input bundles")

    left = bundle_entries(arm, skip_signatures=True)
    right = bundle_entries(intel, skip_signatures=True)

    only_intel = sorted(p for p in right.keys() - left.keys())
    if only_intel:
        raise ValueError(
            "Unexpected x86_64-only files: " + ", ".join(p.as_posix() for p in only_intel[:12])
        )

    only_arm = sorted(p for p in left.keys() - right.keys())
    disallowed_arm = [p for p in only_arm if not is_arm64_only_allowed(p)]
    if disallowed_arm:
        raise ValueError(
            "Unexpected arm64-only files: " + ", ".join(p.as_posix() for p in disallowed_arm[:12])
        )

    common = sorted(left.keys() & right.keys())
    type_mismatches = [p for p in common if left[p] != right[p]]
    if type_mismatches:
        raise ValueError(
            "File type mismatches between arm64 and x86_64: "
            + ", ".join(p.as_posix() for p in type_mismatches[:12])
        )

    output_app.parent.mkdir(parents=True, exist_ok=True)
    universal_macho: list[str] = []
    arm64_only_macho: list[str] = []

    with tempfile.TemporaryDirectory(dir=output_app.parent) as temp:
        scratch = Path(temp)
        staged = scratch / output_app.name
        staged.mkdir()

        for rel in sorted(left):
            a = arm / rel
            dest = staged / rel
            kind = left[rel]
            if rel in right:
                b = intel / rel
                if kind == stat.S_IFDIR:
                    dest.mkdir(exist_ok=True)
                elif kind == stat.S_IFLNK:
                    if a.readlink() != b.readlink():
                        raise ValueError(f"{rel.as_posix()}: symlink targets differ")
                    dest.symlink_to(a.readlink())
                else:
                    if (a.stat().st_mode ^ b.stat().st_mode) & 0o111:
                        raise ValueError(f"{rel.as_posix()}: executable permissions differ")
                    macho = is_macho(a)
                    if macho != is_macho(b):
                        raise ValueError(f"{rel.as_posix()}: only one input is a Mach-O file")
                    if macho:
                        merge_binary(a, b, dest, scratch, run_cmd=run_cmd, cmd_output=cmd_output)
                        universal_macho.append(rel.as_posix())
                    elif rel == Path("Contents/Info.plist"):
                        dest.write_bytes(merge_info_plist(a.read_bytes(), b.read_bytes()))
                    elif rel in (
                        Path("Contents/Resources/Licenses/librltsnet.dylib.notices.txt"),
                        Path("Contents/Resources/Licenses/libzt.dylib.notices.txt"),
                    ):
                        # The SDK inventories and checksums describe each thin library.
                        dest.write_bytes(b"arm64\n" + a.read_bytes() + b"\nx86_64\n" + b.read_bytes())
                    else:
                        if not filecmp.cmp(a, b, shallow=False):
                            raise ValueError(
                                f"{rel.as_posix()}: resources differ between architectures"
                            )
                        shutil.copy2(a, dest)
            else:
                # Allowlisted arm64-only runtime file (KosmicKrisp Vulkan / PyroWave SDK).
                if kind == stat.S_IFDIR:
                    dest.mkdir(exist_ok=True)
                elif kind == stat.S_IFLNK:
                    dest.symlink_to(a.readlink())
                else:
                    if is_macho(a):
                        found = cmd_output(["lipo", "-archs", str(a)]).split()
                        if found != ["arm64"]:
                            raise ValueError(
                                f"{rel.as_posix()}: expected arm64-only Mach-O, found {', '.join(found)}"
                            )
                        shutil.copy2(a, dest)
                        run_cmd(["codesign", "--remove-signature", str(dest)])
                        arm64_only_macho.append(rel.as_posix())
                    else:
                        shutil.copy2(a, dest)

        if not universal_macho:
            raise ValueError("merged bundle contains no universal Mach-O binaries")

        for rel in reversed(sorted(p for p, kind in left.items() if kind == stat.S_IFDIR)):
            shutil.copystat(arm / rel, staged / rel)
        shutil.copystat(arm, staged)

        if sign_identity is not None:
            resolved_entitlements = entitlements
            if (
                sign_identity != "-"
                and resolved_entitlements is None
                and DEFAULT_ENTITLEMENTS.is_file()
            ):
                resolved_entitlements = DEFAULT_ENTITLEMENTS
            frameworks = staged / "Contents" / "Frameworks"
            if frameworks.is_dir():
                for dylib in sorted(frameworks.glob("*.dylib")):
                    run_cmd(codesign_command(sign_identity, dylib))
            if (frameworks / "librltsnet.dylib").exists() or (frameworks / "libzt.dylib").exists():
                verifier = Path(__file__).resolve().parents[1] / "traverse/macos_networks.py"
                run_cmd([sys.executable, str(verifier), str(staged), "universal", "--refresh"])
            assistant = staged / "Contents" / "Helpers" / "rubylight-mcp"
            run_cmd(codesign_command(sign_identity, assistant,
                                     identifier="io.github.ramazankara.nightjar.assistant"))
            # The USB helper is code of its own beside Nightjar, signed before the bundle as
            # package-macos.py signs it: its installed copy runs as root on this signature.
            helper = staged / "Contents" / "MacOS" / USB_HELPER
            if helper.is_file():
                run_cmd(codesign_command(sign_identity, helper, identifier=USB_HELPER_ID))
            run_cmd(
                codesign_command(
                    sign_identity,
                    staged,
                    identifier=BUNDLE_ID,
                    entitlements=resolved_entitlements,
                )
            )
            run_cmd(["codesign", "--verify", "--deep", "--strict", str(staged)])

        info = plistlib.loads((staged / "Contents/Info.plist").read_bytes())
        staged.rename(output_app)

    return {
        "version": str(info["CFBundleShortVersionString"]),
        "universal_macho": universal_macho,
        "arm64_only_macho": arm64_only_macho,
    }


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--arm64", type=Path, required=True, help="path to arm64 Nightjar.app")
    parser.add_argument("--x86_64", type=Path, required=True, help="path to x86_64 Nightjar.app")
    parser.add_argument(
        "--out-dir",
        type=Path,
        help="output directory for Nightjar-<version>-macos-universal.dmg (and Nightjar.app if --keep-app)",
    )
    parser.add_argument("--out-app", type=Path, help="explicit output path for Universal Nightjar.app")
    parser.add_argument("--dmg", type=Path, help="explicit output path for Universal .dmg")
    parser.add_argument("--keep-app", action="store_true", help="keep the merged Nightjar.app in --out-dir")
    parser.add_argument("--volume-name", default="Nightjar", help="Finder volume name for the .dmg")
    parser.add_argument(
        "--sign-identity",
        default="-",
        help="codesign identity (default: '-' ad-hoc; Developer ID enables Hardened Runtime)",
    )
    parser.add_argument(
        "--entitlements",
        type=Path,
        help="Hardened Runtime entitlements plist for Developer ID signing",
    )
    args = parser.parse_args(argv)

    if sys.platform != "darwin":
        parser.error("package-macos-universal.py must run on macOS with lipo, codesign and hdiutil")
    if not args.out_dir and not args.out_app and not args.dmg:
        parser.error("provide --out-dir, --out-app, and/or --dmg")

    arm_app = args.arm64.resolve(strict=True)
    intel_app = args.x86_64.resolve(strict=True)
    info = plistlib.loads((arm_app / "Contents/Info.plist").read_bytes())
    version = str(info["CFBundleShortVersionString"])

    dmg_path = args.dmg
    if dmg_path is None and args.out_dir is not None:
        dmg_path = args.out_dir / f"Nightjar-{version}-macos-universal.dmg"

    if args.out_app is not None:
        app_path = args.out_app
        keep_app = True
    elif args.keep_app and args.out_dir is not None:
        app_path = args.out_dir / "Nightjar.app"
        keep_app = True
    else:
        app_path = None
        keep_app = False

    if keep_app and app_path is not None:
        if app_path.exists():
            shutil.rmtree(app_path)
        summary = merge_bundles(
            arm_app,
            intel_app,
            app_path,
            sign_identity=args.sign_identity,
            entitlements=args.entitlements,
        )
        print(
            f"Merged Universal Nightjar {summary['version']}: "
            f"{len(summary['universal_macho'])} universal Mach-O, "
            f"{len(summary['arm64_only_macho'])} arm64-only runtime Mach-O -> {app_path}"
        )
        if dmg_path is not None:
            create_dmg(app_path, dmg_path, volume_name=args.volume_name)
            print(dmg_path)
    else:
        assert dmg_path is not None
        dmg_path.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dmg_path.parent, prefix=".nightjar-univ-") as temp:
            staged_app = Path(temp) / "Nightjar.app"
            summary = merge_bundles(
                arm_app,
                intel_app,
                staged_app,
                sign_identity=args.sign_identity,
                entitlements=args.entitlements,
            )
            print(
                f"Merged Universal Nightjar {summary['version']}: "
                f"{len(summary['universal_macho'])} universal Mach-O, "
                f"{len(summary['arm64_only_macho'])} arm64-only runtime Mach-O"
            )
            create_dmg(staged_app, dmg_path, volume_name=args.volume_name)
            print(dmg_path)


if __name__ == "__main__":
    main()
