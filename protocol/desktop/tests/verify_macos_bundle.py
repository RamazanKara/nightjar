"""Smoke-test a built Nightjar.app or Universal .dmg using only system libraries and bundled Frameworks."""
import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import sys
import tempfile

from macos_icns import check_icns

BUNDLE_ID = "io.github.ramazankara.nightjar.macos"
USB_HELPER = "nightjar-usb-helper"
USB_HELPER_ID = "io.github.ramazankara.nightjar.usb-helper"
MIN_MACOS_VERSION = (13, 0)
REQUIRED_BONJOUR_SERVICE = "_nvstream._tcp"
REQUIRED_URL_SCHEME = "rubylight"
ARM64_ONLY_RUNTIME_DYLIBS = frozenset(
    {
        "libvulkan.1.dylib",
        "libvulkan_kosmickrisp.dylib",
        "libpyrowave-shared.dylib",
    }
)

# The TCC usage descriptions package-macos.py writes into Info.plist (its `info` dict):
# without one, macOS silently denies the matching grant (Local Network discovery, the
# microphone, Bluetooth controllers, Input Monitoring HID) instead of prompting.
TCC_USAGE_KEYS = frozenset(
    {
        "NSLocalNetworkUsageDescription",
        "NSMicrophoneUsageDescription",
        "NSBluetoothAlwaysUsageDescription",
        "NSInputMonitoringUsageDescription",
    }
)
# Nightjar on macOS does not access the camera; omit unused privacy keys for TCC/notarization hygiene.
DISALLOWED_TCC_KEYS = frozenset({"NSCameraUsageDescription"})
NUMERIC_VERSION_RE = re.compile(r"^[0-9]+(?:\.[0-9]+){1,3}$")


def _parse_version_tuple(version):
    parts = str(version).split(".")
    if not parts or any(not part.isdigit() for part in parts):
        raise ValueError(f"invalid dotted version in Info.plist: {version!r}")
    return tuple(int(part) for part in parts)


def validate_info_plist(info):
    """Validates bundle identity, metadata, TCC usage descriptions, and disabled Game Mode (`nightjar#420`)."""
    if info.get("CFBundleIdentifier") != BUNDLE_ID:
        raise ValueError(
            f"Info.plist CFBundleIdentifier must be {BUNDLE_ID!r} so TCC grants survive upgrades "
            f"(found {info.get('CFBundleIdentifier')!r})"
        )
    if info.get("CFBundleExecutable") != "nightjar":
        raise ValueError(f"Info.plist CFBundleExecutable must be 'nightjar' (found {info.get('CFBundleExecutable')!r})")
    if info.get("CFBundlePackageType") != "APPL":
        raise ValueError(f"Info.plist CFBundlePackageType must be 'APPL' (found {info.get('CFBundlePackageType')!r})")
    short_version = str(info.get("CFBundleShortVersionString", "")).strip()
    bundle_version = str(info.get("CFBundleVersion", "")).strip()
    if not short_version:
        raise ValueError("Info.plist is missing CFBundleShortVersionString")
    if not NUMERIC_VERSION_RE.match(bundle_version) or bundle_version != short_version.split("-")[0]:
        raise ValueError(
            f"Info.plist CFBundleVersion ({bundle_version!r}) must be the numeric base of "
            f"CFBundleShortVersionString ({short_version!r})"
        )
    min_system = str(info.get("LSMinimumSystemVersion", "")).strip()
    if not min_system or _parse_version_tuple(min_system) < MIN_MACOS_VERSION:
        raise ValueError(
            f"Info.plist LSMinimumSystemVersion ({min_system!r}) must be >= "
            f"{'.'.join(map(str, MIN_MACOS_VERSION))}"
        )
    if info.get("NSHighResolutionCapable") is not True:
        raise ValueError("Info.plist must set NSHighResolutionCapable=True")
    missing_tcc = sorted(key for key in TCC_USAGE_KEYS if not str(info.get(key, "")).strip())
    if missing_tcc:
        raise ValueError(
            f"Info.plist is missing TCC usage descriptions the packager sets: {', '.join(missing_tcc)}"
        )
    unexpected_tcc = sorted(key for key in DISALLOWED_TCC_KEYS if key in info)
    if unexpected_tcc:
        raise ValueError(
            f"Info.plist must not declare unused macOS privacy keys: {', '.join(unexpected_tcc)}"
        )
    bonjour = info.get("NSBonjourServices")
    if not isinstance(bonjour, list) or REQUIRED_BONJOUR_SERVICE not in bonjour:
        raise ValueError(
            f"Info.plist NSBonjourServices must include {REQUIRED_BONJOUR_SERVICE!r} for Local Network discovery"
        )
    url_types = info.get("CFBundleURLTypes")
    schemes = {
        scheme
        for entry in (url_types if isinstance(url_types, list) else [])
        if isinstance(entry, dict)
        for scheme in (entry.get("CFBundleURLSchemes") or [])
    }
    if REQUIRED_URL_SCHEME not in schemes:
        raise ValueError(
            f"Info.plist CFBundleURLTypes must declare the {REQUIRED_URL_SCHEME!r} URL scheme"
        )
    category = info.get("LSApplicationCategoryType")
    if category == "public.app-category.games" or (isinstance(category, str) and category.endswith(".games")):
        raise ValueError(
            f"Info.plist must not declare a games LSApplicationCategoryType ({category!r}); "
            "macOS Game Mode throttles background audio and disrupts Bluetooth input in fullscreen"
        )
    if info.get("LSSupportsGameMode") is not False:
        raise ValueError("Info.plist must set LSSupportsGameMode=False so macOS Game Mode stays off")
    if info.get("GCSupportsGameMode") is not False:
        raise ValueError("Info.plist must set GCSupportsGameMode=False so macOS Game Mode stays off")


def parse_codesign_details(output):
    """Parses `codesign -dvv` stderr output into identifier, flags, signature kind, and timestamp."""
    details = {"identifier": None, "flags": set(), "signature": None, "authorities": [], "timestamp": None}
    for line in output.splitlines():
        stripped = line.strip()
        if stripped.startswith("CodeDirectory "):
            match = re.search(r"flags=0x[0-9a-fA-F]+\(([^)]+)\)", stripped)
            if match:
                details["flags"].update(flag.strip() for flag in match.group(1).split(",") if flag.strip())
            continue
        key, sep, value = stripped.partition("=")
        if not sep:
            continue
        key = key.strip()
        value = value.strip()
        if key == "Identifier":
            details["identifier"] = value
        elif key == "Signature":
            details["signature"] = value
        elif key == "Authority":
            details["authorities"].append(value)
        elif key == "Timestamp":
            details["timestamp"] = value
    return details


def check_codesign_identity(target, expected_identifier, *, require_notarization_ready=False, run_codesign=None):
    """Verifies the signed code's designated identifier (and Hardened Runtime/timestamp when requested)."""
    if run_codesign is None:
        result = subprocess.run(
            ["codesign", "-dvv", str(target)],
            check=True,
            capture_output=True,
            text=True,
        )
        raw = result.stderr or result.stdout
    else:
        raw = run_codesign(target)
    details = parse_codesign_details(raw)
    if details["identifier"] != expected_identifier:
        raise ValueError(
            f"{target.name}: codesign Identifier is {details['identifier']!r}, expected {expected_identifier!r}"
        )
    if require_notarization_ready:
        if "adhoc" in details["flags"] or details["signature"] == "adhoc":
            raise ValueError(f"{target.name}: ad-hoc signature cannot be notarized")
        if "runtime" not in details["flags"]:
            raise ValueError(f"{target.name}: Hardened Runtime flag is missing (sign with --options runtime)")
        if not details["timestamp"]:
            raise ValueError(f"{target.name}: secure timestamp is missing (sign with --timestamp)")
        if not details["authorities"]:
            raise ValueError(f"{target.name}: Developer ID signing authority is missing")
    return details


def expected_slices(item_name, arch, *, executable):
    """Returns the expected Mach-O slice set for `item_name` inside an `arch` bundle."""
    if arch == "universal":
        if not executable and item_name in ARM64_ONLY_RUNTIME_DYLIBS:
            return {"arm64"}
        return {"arm64", "x86_64"}
    return {arch}


def check_links(binary, frameworks, *, executable, arch_slice=None):
    # The first entry for a dylib is its LC_ID_DYLIB, not a dependency.
    cmd = ["otool"]
    if arch_slice is not None:
        cmd += ["-arch", arch_slice]
    cmd += ["-L", str(binary)]
    lines = subprocess.check_output(cmd, text=True).splitlines()
    for line in lines[1 if executable else 2:]:
        name = line.strip().rsplit(" (compatibility version ", 1)[0]
        if name.startswith(("/usr/lib/", "/System/Library/")):
            continue
        base = "@executable_path/../Frameworks/" if executable else "@loader_path/"
        if not name.startswith(base):
            raise ValueError(f"{binary.name} loads a library outside the bundle: {name}")
        relative = name.removeprefix(base)
        if Path(relative).name != relative or not (frameworks / relative).is_file():
            raise ValueError(f"{binary.name} references a missing bundled library: {name}")


def check_usb_helper(helper, *, arch):
    """The USB helper beside Nightjar: root runs a copy of it from outside the bundle, so every
    slice may load the system's libraries only."""
    if not helper.is_file():
        raise ValueError(f"{helper.name} is missing beside Nightjar")
    slices = subprocess.check_output(["lipo", "-archs", str(helper)], text=True).split()
    want = expected_slices(helper.name, arch, executable=True)
    if set(slices) != want or len(slices) != len(want):
        raise ValueError(f"{helper.name}: expected {sorted(want)}, found {slices}")
    for arch_slice in sorted(want):
        lines = subprocess.check_output(["otool", "-arch", arch_slice, "-L", str(helper)], text=True).splitlines()
        for line in lines[1:]:
            name = line.strip().rsplit(" (compatibility version ", 1)[0]
            if not name.startswith(("/usr/lib/", "/System/Library/")):
                raise ValueError(f"{helper.name} ({arch_slice}) loads {name}, which is not part of macOS")


def check_pyrowave_metal(binary, folder):
    report = Path(folder) / "metal.txt"
    result = subprocess.run([str(binary), "--check-pyrowave", str(report)], cwd=folder)
    lines = report.read_text().splitlines()
    # A virtual Mac may return PYROWAVE_ERROR_UNSUPPORTED_DEVICE (-5).
    unsupported = "probe: the processor decodes: the PyroWave Metal decoder did not start (error -5)"
    if result.returncode == 0 and lines == ["load: ok", "probe: ok"]:
        print("PyroWave Metal decoder started")
    elif result.returncode == 2 and lines == ["load: ok", unsupported]:
        print(unsupported)
    else:
        raise ValueError(f"PyroWave Metal check exited {result.returncode}: {lines}")


def verify_app(app_source, *, arch, kosmickrisp, pyrowave_metal, inspect_only, require_notarization_ready=False):
    with tempfile.TemporaryDirectory(prefix="Nightjar relocation ") as folder:
        app = Path(folder) / "Nightjar.app"
        subprocess.run(["ditto", str(app_source), str(app)], check=True)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
        check_codesign_identity(
            app,
            BUNDLE_ID,
            require_notarization_ready=require_notarization_ready,
        )
        contents = app / "Contents"
        info = plistlib.loads((contents / "Info.plist").read_bytes())
        validate_info_plist(info)
        icns_path = contents / "Resources" / info["CFBundleIconFile"]
        check_icns(icns_path, Path(__file__).resolve().parents[1] / "packaging/icons/macos")
        binary = contents / "MacOS" / info["CFBundleExecutable"]
        frameworks = contents / "Frameworks"
        if os.environ.get("RUBYLIGHT_NETWORK_SDKS") == "1":
            verifier = Path(__file__).resolve().parents[2] / "traverse/macos_networks.py"
            subprocess.run([sys.executable, verifier, app, arch], check=True)
        for item in [binary, *sorted(frameworks.glob("*.dylib"))]:
            is_exec = item == binary
            slices = subprocess.check_output(["lipo", "-archs", str(item)], text=True).split()
            want = expected_slices(item.name, arch, executable=is_exec)
            if set(slices) != want or len(slices) != len(want):
                raise ValueError(f"{item.name}: expected {sorted(want)}, found {slices}")
            if len(slices) > 1:
                for arch_slice in sorted(want):
                    check_links(item, frameworks, executable=is_exec, arch_slice=arch_slice)
            else:
                check_links(item, frameworks, executable=is_exec)
        assistant = contents / "Helpers" / "rubylight-mcp"
        check_usb_helper(assistant, arch=arch)
        check_codesign_identity(assistant, "io.github.ramazankara.nightjar.assistant",
                                require_notarization_ready=require_notarization_ready)
        helper = binary.with_name(USB_HELPER)
        check_usb_helper(helper, arch=arch)
        check_codesign_identity(
            helper,
            USB_HELPER_ID,
            require_notarization_ready=require_notarization_ready,
        )
        # Vulkan builds open the loader and SDK at run time so the app starts without them.
        for arch_slice in sorted(expected_slices(binary.name, arch, executable=True)):
            linked = subprocess.check_output(["otool", "-arch", arch_slice, "-L", str(binary)], text=True)
            for name in ("libvulkan", "libpyrowave"):
                if name in linked:
                    raise ValueError(
                        f"{binary.name} ({arch_slice}) links {name}; it must open it at run time"
                    )
        icd = contents / "Resources/vulkan/icd.d/kosmickrisp_icd.json"
        if pyrowave_metal:
            notice = contents / "Resources/Licenses/PyroWave-SDK-MIT"
            if not notice.is_file() or not notice.stat().st_size:
                raise ValueError("PyroWave Metal is missing its SDK license")
            if icd.exists() or any((frameworks / name).exists() for name in ARM64_ONLY_RUNTIME_DYLIBS):
                raise ValueError("PyroWave Metal was packaged with the Vulkan runtime")
        if kosmickrisp and not icd.exists():
            raise ValueError(f"KosmicKrisp was asked for but {icd} is missing")
        # The bundled FFmpeg is patched (ffmpeg-patches/macos); the LGPL wants the changes shipped.
        patches = Path(__file__).resolve().parents[2] / "desktop-media/ffmpeg-patches/macos"
        missing = [change.name for change in sorted(patches.glob("*.patch"))
                   if not (contents / "Resources/Licenses/FFmpeg" / change.name).is_file()]
        if missing:
            raise ValueError(f"FFmpeg is bundled without its patches: {', '.join(missing)}")
        for notice in ("NOTICE-DECODERS.txt", "EguiFonts-LICENSES.txt", "libde265/COPYING"):
            if not (contents / "Resources/Licenses" / notice).is_file():
                raise ValueError(f"{contents} is missing Resources/Licenses/{notice}")
        if kosmickrisp:
            # macos-vulkan.sh copies these from the sources it builds; the app must carry them.
            missing = [name for name in (
                "Mesa/MIT", "Mesa/KosmicKrisp-copyright.txt", "SPIRV-Tools/LICENSE",
                "SPIRV-Headers/LICENSE", "Vulkan-Loader/LICENSE.txt",
            ) if not (contents / "Resources/Licenses" / name).is_file()]
            if missing:
                raise ValueError(f"KosmicKrisp is bundled without license texts: {', '.join(missing)}")
        if icd.exists():
            if arch == "x86_64":
                raise ValueError("KosmicKrisp is bundled in a build for Intel Macs")
            manifest = json.loads(icd.read_text())
            driver = (icd.parent / manifest["ICD"]["library_path"]).resolve()
            if not driver.is_file() or driver.parent != frameworks.resolve():
                raise ValueError(f"the KosmicKrisp manifest points to {driver}, not a bundled library")
            if not (frameworks / "libvulkan.1.dylib").is_file():
                raise ValueError("KosmicKrisp is bundled without the Vulkan loader")
            print(f"KosmicKrisp bundled: {manifest['ICD']['library_path']}")
        if not inspect_only and os.environ.get("RUBYLIGHT_NETWORK_SDKS") == "1":
            probe = [str(binary), "--check-private-networks"]
            subprocess.run(probe, cwd=folder, check=True)
            if arch == "universal" and platform.machine() == "arm64":
                intel = ["/usr/bin/arch", "-x86_64"]
                if subprocess.run([*intel, "/usr/bin/true"], capture_output=True).returncode == 0:
                    subprocess.run([*intel, *probe], cwd=folder, check=True)
                else:
                    print("::warning::Intel SDKs inspected only. Rosetta is unavailable on this runner.")
        if inspect_only:
            print(f"Inspected relocated, signed {arch} app for macOS {info['LSMinimumSystemVersion']} or later")
            return
        version = subprocess.check_output([str(binary), "--version"], cwd=folder, text=True).strip()
        if version != "Nightjar " + info["CFBundleShortVersionString"]:
            raise ValueError(f"Unexpected version from relocated app: {version}")
        # It runs where it is, and says which version of it Nightjar would install.
        if not subprocess.check_output([str(helper), "--version"], cwd=folder, text=True).strip().isdigit():
            raise ValueError(f"{helper.name} did not report its version")
        if pyrowave_metal:
            check_pyrowave_metal(binary, folder)
        print(f"{version} launched from a relocated, signed {arch} bundle")


def verify_dmg(dmg_path, **checks):
    subprocess.run(["hdiutil", "verify", str(dmg_path)], check=True)
    with tempfile.TemporaryDirectory(prefix="Nightjar dmg mount ") as mount_dir:
        mount = Path(mount_dir)
        subprocess.run(
            ["hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", str(mount), str(dmg_path)],
            check=True,
        )
        try:
            apps_link = mount / "Applications"
            if not apps_link.is_symlink() or os.readlink(apps_link) != "/Applications":
                raise ValueError(f"{dmg_path.name} is missing the /Applications Finder symlink")
            app_inside = mount / "Nightjar.app"
            if not app_inside.is_dir():
                raise ValueError(f"{dmg_path.name} does not contain Nightjar.app at the volume root")
            verify_app(app_inside, **checks)
        finally:
            subprocess.run(["hdiutil", "detach", "-force", str(mount)], check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="path to Nightjar.app or a packaged .dmg")
    parser.add_argument("--arch", choices=["arm64", "x86_64", "universal"], default=platform.machine(),
                        help="architecture expected in the executable and bundled dylibs")
    decoder = parser.add_mutually_exclusive_group()
    decoder.add_argument("--pyrowave-metal", action="store_true",
                         help="check the native Metal PyroWave decoder on Apple silicon")
    decoder.add_argument("--kosmickrisp", action="store_true",
                         help="the app was packaged with --vulkan: the driver, its manifest and the loader must be there")
    parser.add_argument("--inspect-only", action="store_true",
                        help="check a cross build on a Mac that cannot execute it")
    parser.add_argument("--require-notarization-ready", action="store_true",
                        help="require Developer ID signature, Hardened Runtime flag, and secure timestamp")
    args = parser.parse_args()
    verify = verify_dmg if args.target.suffix.lower() == ".dmg" else verify_app
    verify(args.target, arch=args.arch, kosmickrisp=args.kosmickrisp,
           pyrowave_metal=args.pyrowave_metal, inspect_only=args.inspect_only,
           require_notarization_ready=args.require_notarization_ready)


if __name__ == "__main__":
    main()
