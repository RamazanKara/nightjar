#!/usr/bin/env python3
"""Build a relocatable, ad-hoc-signed Nightjar.app for Intel or Apple Silicon."""
import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

from macos_dmg import create_dmg

DESKTOP = Path(__file__).resolve().parent
WORKSPACE = DESKTOP.parent
DESKTOP_MEDIA = WORKSPACE / "desktop-media"
ROOT = WORKSPACE.parent
RUST_TARGETS = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}
# Bundle identifier kept stable across upgrades so macOS TCC grants (Local Network,
# Microphone, Bluetooth, Input Monitoring) survive updates.
BUNDLE_ID = "io.github.ramazankara.nightjar.macos"
DEFAULT_ENTITLEMENTS = DESKTOP / "packaging/macos/entitlements.plist"
# The USB helper beside Nightjar (nightjar-desktop-usb's NAME and LABEL), which an
# administrator installs to run as root.
USB_HELPER = "nightjar-usb-helper"
USB_HELPER_ID = "io.github.ramazankara.nightjar.usb-helper"


def codesign_command(sign_identity, target, *, identifier=None, entitlements=None):
    """Builds the `codesign` invocation for ad-hoc or notarization-ready Developer ID signing."""
    cmd = ["codesign", "--force", "--sign", sign_identity]
    if sign_identity != "-":
        cmd += ["--options", "runtime", "--timestamp"]
        if entitlements is not None:
            cmd += ["--entitlements", str(entitlements)]
    if identifier is not None:
        cmd += ["--identifier", identifier]
    cmd.append(str(target))
    return cmd


def build_info_plist(version, minimum):
    """Builds Contents/Info.plist for Nightjar.app.

    Nightjar is a remote streaming client, not a local 3D game: declaring
    `public.app-category.games` (or leaving Game Mode enabled) causes macOS
    `gamepolicyd` to activate Game Mode automatically on fullscreen on Apple
    Silicon, starving background apps/audio and disrupting Bluetooth input
    (`nightjar#420`).
    """
    return {
        "CFBundleExecutable": "nightjar",
        "CFBundleName": "Nightjar",
        "CFBundleDisplayName": "Nightjar",
        "CFBundleIdentifier": "io.github.ramazankara.nightjar.macos",
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleIconFile": "Nightjar.icns",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version.split("-")[0],
        "LSApplicationCategoryType": "public.app-category.utilities",
        "LSSupportsGameMode": False,
        "GCSupportsGameMode": False,
        "LSMinimumSystemVersion": ".".join(map(str, minimum)),
        "NSHighResolutionCapable": True,
        "NSLocalNetworkUsageDescription": "Discover and stream from the gaming PCs you pair with Nightjar.",
        "NSBonjourServices": ["_nvstream._tcp"],
        "CFBundleURLTypes": [{"CFBundleURLName": "Rubylight pairing", "CFBundleURLSchemes": ["rubylight"]}],
        "NSMicrophoneUsageDescription": "Send microphone audio to your paired PC when you enable microphone forwarding.",
        "NSBluetoothAlwaysUsageDescription": "Connect to Bluetooth game controllers such as the Steam Controller.",
        "NSInputMonitoringUsageDescription": "Read raw Bluetooth game controller input such as the Steam Controller.",
    }


def output(*args):
    return subprocess.check_output(args, text=True, cwd=WORKSPACE).strip()


def dependencies(binary):
    """otool lists a dylib's own install name as the first load command."""
    lines = output("otool", "-L", binary).splitlines()[1:]
    if binary.suffix == ".dylib":
        lines = lines[1:]
    return [line.strip().rsplit(" (compatibility version ", 1)[0] for line in lines]


def bundle_libraries(binary, frameworks, prefix):
    # Preserve the soname of each referenced
    # file (its resolved filename can have a different, more specific version).
    copied = {}
    pending = [(binary, binary)]
    while pending:
        source, dest = pending.pop()
        changes = []
        for name in dependencies(source):
            if name.startswith(("/usr/lib/", "/System/Library/")):
                continue
            dependency = Path(name)
            if name.startswith("@loader_path/"):
                dependency = source.parent / name.removeprefix("@loader_path/")
            if name.startswith("@rpath/"):
                dependency = prefix / "lib" / name.removeprefix("@rpath/")
            if not dependency.is_absolute() or not dependency.is_file():
                raise RuntimeError(f"Cannot bundle {name} used by {source}")
            actual = dependency.resolve()
            if not actual.is_relative_to(prefix / "lib"):
                raise RuntimeError(f"Unexpected dependency outside the release prefix: {actual}")
            soname = dependency.name
            if soname in copied and copied[soname] != actual:
                raise RuntimeError(f"Two different libraries are named {soname}")
            if soname not in copied:
                copied[soname] = actual
                target = frameworks / soname
                shutil.copy2(actual, target)
                target.chmod(0o755)
                pending.append((actual, target))
            location = "@executable_path/../Frameworks" if dest == binary else "@loader_path"
            changes.extend(["-change", name, f"{location}/{soname}"])
        if dest != binary:
            changes += ["-id", f"@rpath/{dest.name}"]
        if changes:
            subprocess.run(["install_name_tool", *changes, dest], check=True)
    return sorted(frameworks.iterdir())


def add_library(source, frameworks):
    """Copies a library the executable opens at run time into Frameworks, as @rpath/<name>."""
    if not source.is_file():
        raise RuntimeError(f"{source} is missing")
    target = frameworks / source.name
    shutil.copy2(source, target)
    target.chmod(0o755)
    subprocess.run(["install_name_tool", "-id", f"@rpath/{target.name}", target], check=True)
    for name in dependencies(target):
        if not name.startswith(("/usr/lib/", "/System/Library/")):
            raise RuntimeError(f"{target.name} links {name}, outside the system")
    return target


def build_icns(artwork, icns, work):
    """Packs the macOS artwork into `icns` with Apple's iconutil, through an .iconset in `work`.

    Use iconutil's native encoding for the 16 and 32 pixel standard-display icons.
    Hand-packed PNGs there showed as coloured noise in System Settings.
    """
    iconset = work / "Nightjar.iconset"
    iconset.mkdir()
    # The last one, 512pt@2x, is the 1024 pixel picture of the Retina Dock and Finder (nightjar#270).
    for points in (16, 32, 128, 256, 512):
        shutil.copyfile(artwork / f"{points}.png", iconset / f"icon_{points}x{points}.png")
        shutil.copyfile(artwork / f"{points * 2}.png", iconset / f"icon_{points}x{points}@2x.png")
    subprocess.run(["iconutil", "--convert", "icns", "--output", icns, iconset], check=True)


def minimum_version(binary):
    text = output("vtool", "-show-build", binary)
    minimums = re.findall(r"^\s*minos\s+([0-9.]+)", text, re.MULTILINE)
    if not minimums:
        # Older Intel dependencies can use LC_VERSION_MIN_MACOSX.
        minimums = re.findall(r"LC_VERSION_MIN_MACOSX\s+cmdsize \d+\s+version ([0-9.]+)", output("otool", "-l", binary))
    return max(tuple(int(n) for n in version.split(".")) for version in minimums)


def macos_cargo_command(*, debug, triple, target_root):
    """Remap panic paths only for distribution so debug builds can reuse test dependencies."""
    command = ["cargo"]
    if not debug:
        # Cargo's target config keeps the workspace's ARM feature flags active.
        cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
        sysroot = Path(output("rustc", "--print", "sysroot"))
        roots = [(ROOT, "/nightjar"), (cargo_home, "/cargo"), (sysroot, "/rust"), (target_root, "/target")]
        flags = [f"--remap-path-prefix={source}={public}" for source, public in roots]
        config = """target.'cfg(target_os = "macos")'.rustflags = """ + json.dumps(flags)
        command += ["--config", config]
    # nightjar-desktop-usb is the USB helper, which an administrator installs to run as root.
    command += ["build", "--locked", "-p", "nightjar-desktop", "-p", "nightjar-desktop-usb", "-p", "nightjar-assistant",
                "--message-format=json-render-diagnostics"]
    if triple:
        command += ["--target", triple]
    if not debug:
        command.append("--release")
    elif os.environ.get("GITHUB_ACTIONS") == "true":
        # CI's debug bundles are inspected and asked for their version, never drawn.
        command += ["--config", "profile.dev.package.nightjar-desktop-ui.opt-level=0"]
    return command


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="bundle a debug build")
    parser.add_argument("--arch", choices=RUST_TARGETS, help="build for this Mac architecture (default: native)")
    parser.add_argument("--zip", action="store_true", help="also write a ZIP you can copy to another Mac")
    parser.add_argument("--dmg", type=Path, help="also write a macOS disk image to this path")
    parser.add_argument("--pyrowave-metal", action="store_true", help="Apple silicon: build the native Metal PyroWave decoder")
    parser.add_argument("--vulkan", type=Path, metavar="PREFIX",
                        help="Apple silicon: bundle the Vulkan loader and KosmicKrisp from macos-vulkan.sh's prefix")
    parser.add_argument("--pyrowave-sdk", type=Path, metavar="FOLDER",
                        help="bundle libpyrowave-shared.dylib from build-pyrowave-sdk.sh's output folder")
    parser.add_argument("--sign-identity", default="-",
                        help="codesign identity (default: '-' ad-hoc; Developer ID enables Hardened Runtime)")
    parser.add_argument("--entitlements", type=Path,
                        help="Hardened Runtime entitlements plist for Developer ID signing")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("build the app on macOS with the Xcode Command Line Tools")
    if args.dmg is not None and args.dmg.suffix != ".dmg":
        parser.error("--dmg path must end in .dmg")
    if args.vulkan and (args.arch or platform.machine()) != "arm64":
        parser.error("KosmicKrisp runs on Apple silicon only: --vulkan needs an arm64 build")
    profile = "debug" if args.debug else "release"
    host = platform.machine()
    arch = args.arch or host
    if args.pyrowave_metal and (arch != "arm64" or args.vulkan or args.pyrowave_sdk):
        parser.error("--pyrowave-metal needs arm64 and replaces --vulkan and --pyrowave-sdk")
    triple = RUST_TARGETS[arch]
    target_root = Path(json.loads(output("cargo", "metadata", "--no-deps", "--format-version=1"))["target_directory"])
    deploy = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "13.0")
    # Serialize updates to the source/build cache and bundle, including concurrent invocations.
    import fcntl
    target_root.mkdir(parents=True, exist_ok=True)
    lock = (target_root / ".macos-package.lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX)
    env = dict(os.environ, MACOSX_DEPLOYMENT_TARGET=deploy)
    env.pop("NIGHTJAR_PYROWAVE_METAL", None)
    if args.pyrowave_metal:
        env["NIGHTJAR_PYROWAVE_METAL"] = "1"
    # The dependency builder writes detailed compiler progress to stderr. Keep it
    # available on disk and surface the tail if any build step fails.
    log = target_root / "macos-deps.log"
    with log.open("w") as stream:
        result = subprocess.run([DESKTOP_MEDIA / "macos-deps.sh", target_root / "macos-native", arch],
                                env=env, stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode:
        raise SystemExit(f"{log}\n" + "\n".join(log.read_text().splitlines()[-20:]))
    lines = log.read_text().splitlines()
    # The patches applied to the media sources are worth seeing in a build log; the rest stays in the file.
    for line in lines:
        if line.startswith("macos-deps: "):
            print(line)
    prefix = Path(lines[-1])
    pkgconfig = str(prefix / "lib/pkgconfig")
    env.update(NIGHTJAR_FFMPEG_DIR=str(prefix), PKG_CONFIG_PATH=pkgconfig, PKG_CONFIG_LIBDIR=pkgconfig)
    if arch != host:
        env["PKG_CONFIG_ALLOW_CROSS"] = "1"
    command = macos_cargo_command(
        debug=args.debug,
        triple=triple if args.arch else None,
        target_root=target_root,
    )
    target = target_root / triple if args.arch else target_root
    build = subprocess.run(command, env=env, cwd=WORKSPACE, check=True, stdout=subprocess.PIPE, text=True)
    # build.rs emits the same version that it embeds in the executable. Cross builds
    # can read it without running an Intel executable on the build machine.
    messages = (json.loads(line) for line in build.stdout.splitlines())
    version = next(value for message in messages if message["reason"] == "build-script-executed"
                   for name, value in message["env"] if name == "NIGHTJAR_VERSION")
    target = target / profile
    # Stage everything before replacing a previous successful app.
    with tempfile.TemporaryDirectory(dir=target) as work:
        work = Path(work)
        app = work / "Nightjar.app"
        contents = app / "Contents"
        binary = contents / "MacOS" / "nightjar"
        frameworks = contents / "Frameworks"
        resources = contents / "Resources"
        notices = resources / "Licenses"
        for directory in (binary.parent, frameworks, notices):
            directory.mkdir(parents=True)
        shutil.copy2(target / "nightjar", binary)
        assistant = contents / "Helpers" / "rubylight-mcp"
        assistant.parent.mkdir()
        shutil.copy2(target / assistant.name, assistant)
        # Root runs a copy of the helper from outside the bundle, where none of the bundle's
        # libraries are: it may load the system's only.
        helper = binary.with_name(USB_HELPER)
        shutil.copy2(target / USB_HELPER, helper)
        foreign = [name for name in dependencies(helper) if not name.startswith(("/usr/lib/", "/System/Library/"))]
        if foreign:
            raise RuntimeError(f"{USB_HELPER} loads {foreign}, which are not part of macOS")
        shutil.copy2(ROOT / "LICENSE.txt", notices / "Nightjar-GPL-3.0.txt")
        shutil.copy2(ROOT / "CONTRIBUTORS.md", notices)
        shutil.copy2(DESKTOP / "assets/Figtree-OFL.txt", notices)
        shutil.copy2(DESKTOP / "assets/EguiFonts-LICENSES.txt", notices)
        # sonora (BSD-3-Clause): the microphone's noise suppression and automatic gain.
        shutil.copy2(DESKTOP / "assets/NOTICE-SONORA.txt", notices)
        shutil.copy2(DESKTOP / "assets/NOTICE-DECODERS.txt", notices)
        shutil.copy2(ROOT / "app/src/main/assets/pyrowave_notices.txt", notices)
        # The upscaling pass (metal/upscale.metal) carries AMD FSR 1 and Qualcomm SGSR 1 code.
        for notice in ("NOTICE-FSR1.txt", "NOTICE-SGSR1.txt", "NOTICE-SOUNDS.txt", "PluginFonts-OFL.txt"):
            shutil.copy2(ROOT / "app/src/main/assets" / notice, notices)
        build_icns(DESKTOP / "packaging/icons/macos", resources / "Nightjar.icns", work)
        shutil.copytree(prefix / "licenses", notices, dirs_exist_ok=True)
        shutil.copy2(DESKTOP_MEDIA / "macos-deps.sh", notices / "media-sources.sh")
        libs = bundle_libraries(binary, frameworks, prefix)
        if env.get("RUBYLIGHT_NETWORK_SDKS") == "1":
            sdk = work / "networks"
            sdk_env = dict(env, GOARCH="amd64" if arch == "x86_64" else "arm64", CC=f"clang -arch {arch}")
            subprocess.run([sys.executable, WORKSPACE / "traverse/build_networks.py", sdk],
                           env=sdk_env, check=True)
            for name in ("librltsnet.dylib", "libzt.dylib"):
                libs.append(add_library(sdk / name, frameworks))
                shutil.copy2(sdk / f"{name}.notices.txt", notices)
        # Loaded at run time, not linked: the PyroWave SDK, the Vulkan loader (macOS 13, so an older
        # Mac starts and decodes on the processor) and KosmicKrisp (macOS 26, Metal 4), which is the
        # one library allowed a newer minimum than the app's: only the loader opens it, on a Mac
        # that runs it.
        newer_allowed = set()
        if args.pyrowave_sdk:
            libs.append(add_library(args.pyrowave_sdk / "libpyrowave-shared.dylib", frameworks))
            for license_file in (args.pyrowave_sdk / "licenses").iterdir():
                shutil.copy2(license_file, notices / f"PyroWave-SDK-{license_file.name}")
        if args.vulkan:
            libs.append(add_library(args.vulkan / "lib/libvulkan.1.dylib", frameworks))
            driver = add_library(args.vulkan / "lib/libvulkan_kosmickrisp.dylib", frameworks)
            libs.append(driver)
            newer_allowed.add(driver)
            icd = resources / "vulkan/icd.d"
            icd.mkdir(parents=True)
            # The path is relative to the manifest, so the bundle can move (LunarG's layout).
            (icd / "kosmickrisp_icd.json").write_text(json.dumps({"file_format_version": "1.0.1", "ICD": {
                "library_path": "../../../Frameworks/libvulkan_kosmickrisp.dylib", "api_version": "1.4.0",
                "is_portability_driver": False}}, indent=2) + "\n")
            shutil.copytree(args.vulkan / "licenses", notices, dirs_exist_ok=True)
        for item in [binary, helper, *libs]:
            slices = output("lipo", "-archs", item).split()
            if slices != [arch]:
                raise RuntimeError(f"{item.name} has architectures {slices}, expected {arch}")
        minimum = max(minimum_version(item) for item in [binary, helper, *libs] if item not in newer_allowed)
        if minimum > tuple(map(int, deploy.split("."))) + (0,):
            raise RuntimeError(f"A bundled binary requires macOS {minimum}, newer than the requested {deploy}")
        info = build_info_plist(version, minimum)
        with (contents / "Info.plist").open("wb") as plist:
            plistlib.dump(info, plist)
        entitlements = args.entitlements
        if args.sign_identity != "-" and entitlements is None and DEFAULT_ENTITLEMENTS.is_file():
            entitlements = DEFAULT_ENTITLEMENTS
        for lib in libs:
            subprocess.run(codesign_command(args.sign_identity, lib), check=True)
        if env.get("RUBYLIGHT_NETWORK_SDKS") == "1":
            subprocess.run([sys.executable, WORKSPACE / "traverse/macos_networks.py",
                            app, arch, "--refresh"], check=True)
        subprocess.run(codesign_command(args.sign_identity, assistant,
                                        identifier="io.github.ramazankara.nightjar.assistant"), check=True)
        helper_bytes = assistant.stat().st_size
        print(f"Assistant helper ({arch}): {helper_bytes} bytes")
        if not args.debug and helper_bytes > 15_000_000:
            raise RuntimeError("Assistant helper exceeds 15 MB")
        # Signed before the app that holds it, and under its own name: the installed copy keeps
        # this signature, without which Apple silicon runs nothing.
        subprocess.run(
            codesign_command(args.sign_identity, helper, identifier=USB_HELPER_ID),
            check=True,
        )
        subprocess.run(
            codesign_command(
                args.sign_identity,
                app,
                identifier=BUNDLE_ID,
                entitlements=entitlements,
            ),
            check=True,
        )
        subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
        if arch == host and output(binary, "--version") != f"Nightjar {version}":
            raise RuntimeError("The packaged executable did not report the built version")
        archive = work / f"Nightjar-{version}-macos-{arch}.zip"
        if args.zip:
            subprocess.run(["ditto", "-c", "-k", "--norsrc", "--keepParent", app, archive], check=True)
        final = target / app.name
        previous = work / "previous.app"
        if final.exists():
            final.rename(previous)
        try:
            os.rename(app, final)
        except OSError:
            if previous.exists():
                previous.rename(final)
            raise
        print(final)
        if args.zip:
            archive.replace(target / archive.name)
            print(target / archive.name)
        if args.dmg is not None:
            print(create_dmg(final, args.dmg))


if __name__ == "__main__":
    main()
