#!/usr/bin/env python3
"""Build a relocatable, ad-hoc-signed Nightjar.app (and optional sideloadable .ipa) for iOS / iPadOS or tvOS."""
import argparse
import json
import math
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import zlib

DESKTOP = Path(__file__).resolve().parent
WORKSPACE = DESKTOP.parent
DESKTOP_MEDIA = WORKSPACE / "desktop-media"
ROOT = WORKSPACE.parent

IOS_PREFIX_TAG = "NIGHTJAR_IOS_PREFIX="

# What differs between the iPhone/iPad and the Apple TV build. tvOS is a tier 3 Rust target: it has no
# prebuilt standard library, so it builds std itself on a nightly toolchain.
PLATFORMS = {
    "ios": {
        "name": "iOS",
        "sdks": ("iphoneos", "iphonesimulator"),
        "deploy_env": "IPHONEOS_DEPLOYMENT_TARGET",
        "default_deploy": "16.0",
        "bundle_id": "io.github.ramazankara.nightjar.ios",
        "plist_platforms": ("iPhoneOS", "iPhoneSimulator"),
        "macho": ("IOS", "IOSSIMULATOR"),
        "cargo_args": [],
    },
    "tvos": {
        "name": "tvOS",
        "sdks": ("appletvos", "appletvsimulator"),
        "deploy_env": "TVOS_DEPLOYMENT_TARGET",
        "default_deploy": "17.0",
        "bundle_id": "io.github.ramazankara.nightjar.tvos",
        "plist_platforms": ("AppleTVOS", "AppleTVSimulator"),
        "macho": ("TVOS", "TVOSSIMULATOR"),
        "cargo_args": ["-Zbuild-std=std,panic_abort"],
    },
}
TVOS_TOOLCHAIN = os.environ.get("NIGHTJAR_TVOS_TOOLCHAIN", "nightly")
# Obsidian Ruby, the launch screen's colour, behind the Apple TV icon and Top Shelf art.
BACKGROUND_RGB = (0x0B, 0x0A, 0x0E)
# Apple TV shortcut cards, square sectioned items at the sizes of Apple's Top Shelf guidelines.
TOP_SHELF_CARDS = ("continue", "games", "pcs")
TOP_SHELF_ART_SIZES = {"1x": 608, "2x": 1216}
TOP_SHELF_NAME = "NightjarTopShelf"
TOP_SHELF_CLASS = "NightjarTopShelfProvider"
# The widget's ruby and backdrop colours, and the launch screen's.
RUBY_RGB = (0xF5, 0x36, 0x57)
RUBY_DARK_RGB = (0x36, 0x0F, 0x1F)
OBSIDIAN_RGB = (0x14, 0x16, 0x1F)


def parse_version_tuple(version):
    """Normalizes a dotted numeric version string into a 3-element `(major, minor, patch)` tuple."""
    raw = str(version).strip()
    if not re.fullmatch(r"\d+(?:\.\d+){0,2}", raw):
        raise ValueError(f"Invalid version string: {version!r}")
    parts = [int(n) for n in raw.split(".")]
    while len(parts) < 3:
        parts.append(0)
    return tuple(parts)


def parse_ios_prefix(log_text):
    """Extracts the native iOS dependency prefix from the tagged `NIGHTJAR_IOS_PREFIX=` line."""
    for line in reversed(log_text.splitlines()):
        stripped = line.strip()
        if stripped.startswith(IOS_PREFIX_TAG):
            value = stripped[len(IOS_PREFIX_TAG):].strip()
            if value:
                return Path(value)
    raise RuntimeError(f"ios-deps.sh output missing {IOS_PREFIX_TAG}<path> line")

RUST_TARGETS = {
    ("iphoneos", "arm64"): "aarch64-apple-ios",
    ("iphonesimulator", "arm64"): "aarch64-apple-ios-sim",
    ("iphonesimulator", "x86_64"): "x86_64-apple-ios",
    ("appletvos", "arm64"): "aarch64-apple-tvos",
    ("appletvsimulator", "arm64"): "aarch64-apple-tvos-sim",
    ("appletvsimulator", "x86_64"): "x86_64-apple-tvos",
}

# Minimal full-screen LaunchScreen storyboard in Obsidian Ruby (#14161F) so iOS launches at native
# display resolution across every iPhone and iPad instead of 3.5" compatibility letterboxing.
LAUNCH_SCREEN_STORYBOARD = """<?xml version="1.0" encoding="UTF-8"?>
<document type="com.apple.InterfaceBuilder3.CocoaTouch.Storyboard.XIB" version="3.0" toolsVersion="22505" targetRuntime="iOS.CocoaTouch" propertyAccessControl="none" useAutolayout="YES" launchScreen="YES" useTraitCollections="YES" useSafeAreas="YES" colorMatched="YES" initialViewController="01J-lp-oVM">
    <device id="retina6_12" orientation="portrait" appearance="dark"/>
    <dependencies>
        <deployment identifier="iOS"/>
        <plugIn identifier="com.apple.InterfaceBuilder.IBCocoaTouchPlugin" version="22504"/>
        <capability name="Safe area layout guides" minToolsVersion="9.0"/>
        <capability name="documents saved in the Xcode 8 format" minToolsVersion="8.0"/>
    </dependencies>
    <scenes>
        <scene sceneID="EHf-IW-A2E">
            <objects>
                <viewController id="01J-lp-oVM" sceneMemberID="viewController">
                    <view key="view" contentMode="scaleToFill" id="Ze5-6b-2t3">
                        <rect key="frame" x="0.0" y="0.0" width="393" height="852"/>
                        <autoresizingMask key="autoresizingMask" widthSizable="YES" heightSizable="YES"/>
                        <viewLayoutGuide key="safeArea" id="6Tk-OE-BBY"/>
                        <color key="backgroundColor" red="0.07843137255" green="0.0862745098" blue="0.1215686275" alpha="1" colorSpace="custom" customColorSpace="sRGB"/>
                    </view>
                </viewController>
                <placeholder placeholderIdentifier="IBFirstResponder" id="iYj-Kq-Ea1" userLabel="First Responder" sceneMemberID="firstResponder"/>
            </objects>
            <point key="canvasLocation" x="53" y="375"/>
        </scene>
    </scenes>
</document>
"""


def output(*args):
    return subprocess.check_output(args, text=True, cwd=WORKSPACE).strip()


def dependencies(binary):
    """Lists dynamic libraries loaded by `binary` via `otool -L`."""
    lines = output("otool", "-L", binary).splitlines()[1:]
    return [line.strip().rsplit(" (compatibility version ", 1)[0] for line in lines]


def build_platform_and_minos(binary):
    """Returns `(platform_name, minos_tuple)` parsed from `vtool -show-build`."""
    text = output("vtool", "-show-build", binary)
    plat_match = re.search(r"^\s*platform\s+(\S+)", text, re.MULTILINE)
    minos_match = re.search(r"^\s*minos\s+([0-9.]+)", text, re.MULTILINE)
    if not plat_match or not minos_match:
        raise RuntimeError(f"Could not parse vtool -show-build output for {binary}:\n{text}")
    plat = plat_match.group(1).upper()
    minos = parse_version_tuple(minos_match.group(1))
    return plat, minos


def app_icon_contents():
    """Single-size iOS 16+ AppIcon asset catalog (actool synthesizes all iPhone/iPad variants)."""
    return {
        "images": [
            {"filename": "1024.png", "idiom": "universal", "platform": "ios", "size": "1024x1024"},
        ],
        "info": {"author": "xcode", "version": 1},
    }


def build_info_plist(
    version,
    deploy,
    *,
    simulator,
    extra_icon_plist=None,
    has_asset_catalog=True,
    platform="ios",
):
    """Constructs the iOS/iPadOS or tvOS Info.plist dictionary."""
    short_version = version
    bundle_version = version.split("-")[0]
    spec = PLATFORMS[platform]
    if platform == "tvos":
        info = {
            "CFBundleExecutable": "nightjar",
            "CFBundleName": "Nightjar",
            "CFBundleDisplayName": "Nightjar",
            "CFBundleIdentifier": spec["bundle_id"],
            "CFBundlePackageType": "APPL",
            "CFBundleInfoDictionaryVersion": "6.0",
            "CFBundleShortVersionString": short_version,
            "CFBundleVersion": bundle_version,
            "CFBundleSupportedPlatforms": [spec["plist_platforms"][1 if simulator else 0]],
            "LSRequiresIPhoneOS": True,
            "MinimumOSVersion": deploy,
            "UIDeviceFamily": [3],
            "UIRequiredDeviceCapabilities": ["arm64"],
            # The Siri Remote is a micro gamepad; DualSense, Xbox and MFi pads are extended ones.
            "GCSupportedGameControllers": [
                {"ProfileName": "ExtendedGamepad"},
                {"ProfileName": "MicroGamepad"},
            ],
            "GCSupportsControllerUserInteraction": True,
            # Keep the physical Siri Remote distinct from the Apple TV Remote app.
            "GCSupportsMultipleMicroGamepads": True,
            "NSLocalNetworkUsageDescription": (
                "Discover and stream from the gaming PCs you pair with Nightjar."
            ),
            "NSBonjourServices": ["_nvstream._tcp"],
            "CFBundleURLTypes": [
                {
                    "CFBundleURLName": "Rubylight pairing",
                    "CFBundleURLSchemes": ["rubylight"],
                }
            ],
        }
        if has_asset_catalog:
            info.update(extra_icon_plist or {})
        return info
    info = {
        "CFBundleExecutable": "nightjar",
        "CFBundleName": "Nightjar",
        "CFBundleDisplayName": "Nightjar",
        "CFBundleIdentifier": spec["bundle_id"],
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": short_version,
        "CFBundleVersion": bundle_version,
        "CFBundleSupportedPlatforms": [spec["plist_platforms"][1 if simulator else 0]],
        "LSRequiresIPhoneOS": True,
        "MinimumOSVersion": deploy,
        "UIDeviceFamily": [1, 2],
        "UILaunchStoryboardName": "LaunchScreen",
        "UIStatusBarHidden": True,
        "UIViewControllerBasedStatusBarAppearance": False,
        "UIRequiresFullScreen": False,
        "UISupportedInterfaceOrientations": [
            "UIInterfaceOrientationPortrait",
            "UIInterfaceOrientationLandscapeLeft",
            "UIInterfaceOrientationLandscapeRight",
        ],
        "UISupportedInterfaceOrientations~ipad": [
            "UIInterfaceOrientationPortrait",
            "UIInterfaceOrientationPortraitUpsideDown",
            "UIInterfaceOrientationLandscapeLeft",
            "UIInterfaceOrientationLandscapeRight",
        ],
        # Unlock 120 Hz ProMotion CADisplayLink refresh rates on iPhone Pro models.
        "CADisableMinimumFrameDurationOnPhone": True,
        # Enable iPadOS trackpad/mouse pointer and indirect touch events.
        "UIApplicationSupportsIndirectInputEvents": True,
        "NSSupportsLiveActivities": True,
        # Advertise MFi / DualSense / Xbox / Switch Pro / Joy-Con controller support.
        "GCSupportedGameControllers": [
            {"ProfileName": "ExtendedGamepad"},
            {"ProfileName": "MicroGamepad"},
        ],
        "GCSupportsControllerUserInteraction": True,
        "NSLocalNetworkUsageDescription": (
            "Discover and stream from the gaming PCs you pair with Nightjar."
        ),
        "NSBonjourServices": ["_nvstream._tcp"],
        "NSMicrophoneUsageDescription": (
            "Send microphone audio to your paired PC when you enable microphone forwarding."
        ),
        "NSCameraUsageDescription": (
            "Scan QR pairing and guest invite codes from your Rubylight host."
        ),
        # The share sheet's Save Video and Save Image end the app without it.
        "NSPhotoLibraryAddUsageDescription": (
            "Save clips you share from Nightjar to your photo library."
        ),
        "UIFileSharingEnabled": True,
        "LSSupportsOpeningDocumentsInPlace": True,
        "CFBundleURLTypes": [
            {
                "CFBundleURLName": "Rubylight pairing",
                "CFBundleURLSchemes": ["rubylight"],
            }
        ],
    }
    if has_asset_catalog:
        info["CFBundleIconName"] = "AppIcon"
    if extra_icon_plist:
        info.update(extra_icon_plist)
    if not has_asset_catalog:
        info.pop("CFBundleIconName", None)
    return info


def compile_assets_and_storyboard(app, work, deploy, sdk):
    """Compiles AppIcon.appiconset into Assets.car and LaunchScreen.storyboard into storyboardc."""
    icons_dir = DESKTOP / "packaging/icons/ios"
    xcassets = work / "Assets.xcassets"
    iconset = xcassets / "AppIcon.appiconset"
    iconset.mkdir(parents=True)
    (xcassets / "Contents.json").write_text(
        json.dumps({"info": {"author": "xcode", "version": 1}}, indent=2) + "\n",
        encoding="utf-8",
    )
    shutil.copy2(icons_dir / "1024.png", iconset / "1024.png")
    (iconset / "Contents.json").write_text(
        json.dumps(app_icon_contents(), indent=2) + "\n",
        encoding="utf-8",
    )

    partial_plist = work / "actool-partial.plist"
    actool_cmd = [
        "xcrun",
        "actool",
        "--compile",
        str(app),
        "--platform",
        sdk,
        "--minimum-deployment-target",
        deploy,
        "--app-icon",
        "AppIcon",
        "--output-partial-info-plist",
        str(partial_plist),
        "--target-device",
        "iphone",
        "--target-device",
        "ipad",
        str(xcassets),
    ]
    res = subprocess.run(actool_cmd, capture_output=True, text=True)
    extra_plist = {}
    has_asset_catalog = False
    if res.returncode == 0 and partial_plist.is_file() and (app / "Assets.car").is_file():
        extra_plist = plistlib.loads(partial_plist.read_bytes())
        has_asset_catalog = True
    else:
        # Fallback if actool is unavailable (e.g. Command Line Tools without full Xcode): copy raw icons.
        sys.stderr.write(f"warning: actool failed ({res.returncode}): {res.stderr.strip()}\n")
        for size in (120, 152, 167, 180, 1024):
            shutil.copy2(icons_dir / f"{size}.png", app / f"AppIcon-{size}.png")
        extra_plist = {
            "CFBundleIcons": {
                "CFBundlePrimaryIcon": {
                    "CFBundleIconFiles": ["AppIcon-120", "AppIcon-180", "AppIcon-1024"],
                }
            },
            "CFBundleIcons~ipad": {
                "CFBundlePrimaryIcon": {
                    "CFBundleIconFiles": ["AppIcon-152", "AppIcon-167", "AppIcon-1024"],
                }
            },
        }

    storyboard = work / "LaunchScreen.storyboard"
    storyboard.write_text(LAUNCH_SCREEN_STORYBOARD, encoding="utf-8")
    storyboardc = app / "LaunchScreen.storyboardc"
    ibtool_cmd = [
        "xcrun",
        "ibtool",
        "--compile",
        str(storyboardc),
        "--minimum-deployment-target",
        deploy,
        "--target-device",
        "iphone",
        "--target-device",
        "ipad",
        str(storyboard),
    ]
    subprocess.run(ibtool_cmd, check=True)
    return extra_plist, has_asset_catalog


def write_png(path, width, height, scanlines):
    """Writes an opaque RGB PNG from `scanlines`, each row led by its filter byte 0."""
    raw = zlib.compress(scanlines, 9)

    def chunk(kind, data):
        body = kind + data
        return len(data).to_bytes(4, "big") + body + zlib.crc32(body).to_bytes(4, "big")

    header = width.to_bytes(4, "big") + height.to_bytes(4, "big") + b"\x08\x02\x00\x00\x00"
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", raw) + chunk(b"IEND", b""))


def solid_png(path, width, height, rgb):
    """Writes an opaque single-colour PNG (the back layer of the parallax icon)."""
    row = b"\x00" + bytes(rgb) * width
    write_png(path, width, height, row * height)


def fill_span(row, start, end, colour):
    """Paints the pixels from `start` to `end` in an RGB row, blending the partly covered edge pixels."""
    first, last = math.ceil(start), math.floor(end)
    if last >= first:
        row[3 * first:3 * last] = bytes(colour) * (last - first)
        edges = ((first - 1, first - start), (last, end - last))
    else:
        edges = ((last, end - start),)
    for pixel, cover in edges:
        if cover > 0:
            for channel, value in enumerate(colour):
                index = 3 * pixel + channel
                row[index] = round(row[index] + (value - row[index]) * cover)


def top_shelf_art(card):
    """`(background, shapes)` of a card: a play mark, a grid of tiles or a monitor. A shape is a colour
    and a function from a height to the `(left, right)` it covers there, all in fractions of the card."""
    def box(left, top, right, bottom):
        return lambda y: (left, right) if top <= y < bottom else None

    def play(y):
        reach = 1 - abs(y - 0.5) / 0.2
        return (0.36, 0.36 + 0.34 * reach) if reach > 0 else None

    if card == "continue":
        return RUBY_DARK_RGB, [(RUBY_RGB, play)]
    if card == "games":
        return OBSIDIAN_RGB, [(RUBY_RGB, box(x, y, x + 0.19, y + 0.19))
                              for x in (0.28, 0.53) for y in (0.28, 0.53)]
    if card == "pcs":
        return BACKGROUND_RGB, [
            (RUBY_RGB, box(0.24, 0.28, 0.76, 0.62)),
            (RUBY_DARK_RGB, box(0.27, 0.31, 0.73, 0.59)),
            (RUBY_RGB, box(0.46, 0.62, 0.54, 0.69)),
            (RUBY_RGB, box(0.36, 0.69, 0.64, 0.73)),
        ]
    raise ValueError(f"Unknown Top Shelf card {card!r}")


def top_shelf_png(path, card, size):
    """Draws one `size` pixel square card. The art is generated, so it is the same in every build."""
    background, shapes = top_shelf_art(card)
    plain = bytes(background) * size
    rows = []
    for line in range(size):
        row = bytearray(plain)
        for colour, span in shapes:
            covered = span((line + 0.5) / size)
            if covered:
                fill_span(row, covered[0] * size, covered[1] * size, colour)
        rows.append(b"\x00" + row)
    write_png(path, size, size, b"".join(rows))


def centered_icon_png(source, path, width, height, icon_height):
    """Scales the square app icon to `icon_height` and centres it on a `width`x`height` background."""
    colour = "".join(f"{c:02X}" for c in BACKGROUND_RGB)
    subprocess.run(["sips", "-z", str(icon_height), str(icon_height), str(source), "--out", str(path)],
                   check=True, capture_output=True)
    subprocess.run(["sips", "--padToHeightWidth", str(height), str(width), "--padColor", colour, str(path)],
                   check=True, capture_output=True)


def write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def imageset(directory, images):
    """An .imageset of `(scale, width, height, make)` entries, `make(path, width, height)` drawing each."""
    entries = []
    for scale, width, height, make in images:
        name = f"{scale}.png"
        directory.mkdir(parents=True, exist_ok=True)
        make(directory / name, width, height)
        entries.append({"filename": name, "idiom": "tv", "scale": scale})
    write_json(directory / "Contents.json", {"images": entries, "info": {"author": "xcode", "version": 1}})


def compile_tv_brand_assets(app, work, deploy, sdk):
    """Compiles the Apple TV icon (a two-layer parallax image stack) and Top Shelf art into Assets.car."""
    source = DESKTOP / "packaging/icons/ios/1024.png"
    xcassets = work / "Assets.xcassets"
    write_json(xcassets / "Contents.json", {"info": {"author": "xcode", "version": 1}})
    brand = xcassets / "App Icon & Top Shelf Image.brandassets"
    info = {"author": "xcode", "version": 1}

    def back(path, width, height):
        solid_png(path, width, height, BACKGROUND_RGB)

    def front(path, width, height):
        centered_icon_png(source, path, width, height, round(height * 0.8))

    def stack(name, sizes):
        directory = brand / f"{name}.imagestack"
        for layer, make in (("Front", front), ("Back", back)):
            imageset(
                directory / f"{layer}.imagestacklayer/Content.imageset",
                [(scale, w, h, make) for scale, w, h in sizes],
            )
            write_json(directory / f"{layer}.imagestacklayer/Contents.json", {"info": info})
        write_json(
            directory / "Contents.json",
            {"layers": [{"filename": "Front.imagestacklayer"}, {"filename": "Back.imagestacklayer"}], "info": info},
        )

    stack("App Icon", [("1x", 400, 240), ("2x", 800, 480)])
    stack("App Icon - App Store", [("1x", 1280, 768)])
    imageset(brand / "Top Shelf Image.imageset", [("1x", 1920, 720, front), ("2x", 3840, 1440, front)])
    imageset(brand / "Top Shelf Image Wide.imageset", [("1x", 2320, 720, front), ("2x", 4640, 1440, front)])
    write_json(
        brand / "Contents.json",
        {
            "assets": [
                {"filename": "App Icon - App Store.imagestack", "idiom": "tv", "role": "primary-app-icon", "size": "1280x768"},
                {"filename": "App Icon.imagestack", "idiom": "tv", "role": "primary-app-icon", "size": "400x240"},
                {"filename": "Top Shelf Image Wide.imageset", "idiom": "tv", "role": "top-shelf-image-wide", "size": "2320x720"},
                {"filename": "Top Shelf Image.imageset", "idiom": "tv", "role": "top-shelf-image", "size": "1920x720"},
            ],
            "info": info,
        },
    )

    partial_plist = work / "actool-partial.plist"
    res = subprocess.run(
        [
            "xcrun", "actool", "--compile", str(app),
            "--platform", sdk,
            "--minimum-deployment-target", deploy,
            "--target-device", "tv",
            "--app-icon", "App Icon & Top Shelf Image",
            "--output-partial-info-plist", str(partial_plist),
            str(xcassets),
        ],
        capture_output=True,
        text=True,
    )
    if res.returncode == 0 and partial_plist.is_file() and (app / "Assets.car").is_file():
        return plistlib.loads(partial_plist.read_bytes()), True
    # Without an icon the app still installs and runs; the Home Screen shows a placeholder.
    sys.stderr.write(f"warning: actool failed ({res.returncode}): {res.stderr.strip()} {res.stdout.strip()}\n")
    return {}, False


def sdk_build_keys(sdk):
    """The DT* keys Xcode writes into every app's Info.plist. Sideloading signers read DTPlatformName
    to pick the provisioning profile's platform: without it an Apple TV app gets an iOS profile."""
    version = output("xcrun", "--sdk", sdk, "--show-sdk-version")
    return {
        "DTPlatformName": sdk,
        "DTPlatformVersion": version,
        "DTSDKName": f"{sdk}{version}",
        "DTSDKBuild": output("xcrun", "--sdk", sdk, "--show-sdk-build-version"),
    }


def check_binary(binary, arch, platform, simulator, deploy):
    spec = PLATFORMS[platform]
    slices = output("lipo", "-archs", binary).split()
    if slices != [arch]:
        raise RuntimeError(f"{binary.name} has architectures {slices}, expected {arch}")
    plat, minos = build_platform_and_minos(binary)
    expected_plat = spec["macho"][1 if simulator else 0]
    if plat != expected_plat:
        raise RuntimeError(f"{binary.name} has Mach-O platform {plat}, expected {expected_plat}")
    requested_minos = parse_version_tuple(deploy)
    if minos > requested_minos:
        raise RuntimeError(f"{binary.name} requires {spec['name']} {minos}, newer than requested {deploy}")
    for dep in dependencies(binary):
        if not dep.startswith(("/usr/lib/", "/System/Library/")):
            raise RuntimeError(f"{binary.name} dynamically links non-system library: {dep}")


def extension_info_plist(info, name, suffix, extension):
    # Sideloaders issue a separate profile for the extension, under the parent identifier.
    keys = ("CFBundleInfoDictionaryVersion", "CFBundleShortVersionString", "CFBundleVersion",
            "CFBundleSupportedPlatforms", "MinimumOSVersion", "UIDeviceFamily")
    return {
        **{k: v for k, v in info.items() if k in keys or k.startswith("DT")},
        "CFBundleName": name,
        "CFBundleDisplayName": "Nightjar",
        "CFBundleExecutable": name,
        "CFBundleIdentifier": f"{info['CFBundleIdentifier']}.{suffix}",
        "CFBundlePackageType": "XPC!",
        "CFBundleDevelopmentRegion": "en",
        "NSExtension": extension,
    }


def widget_info_plist(info):
    return extension_info_plist(
        info, "NightjarWidget", "widget", {"NSExtensionPointIdentifier": "com.apple.widgetkit-extension"})


def top_shelf_info_plist(info):
    return extension_info_plist(info, TOP_SHELF_NAME, "topshelf", {
        "NSExtensionPointIdentifier": "com.apple.tv-top-shelf",
        "NSExtensionPrincipalClass": TOP_SHELF_CLASS,
    })


# What Siri listens for, with the app's name in place of {}; Shortcuts.swift has the same phrases.
SHORTCUT_TITLES = ("Continue my last game", "Show games", "Show PCs", "Continue", "Games", "PCs")
SHORTCUT_PHRASES = ("Continue my last game in {}", "Show games in {}", "Show PCs in {}")


def localized_strings(bundle, keys):
    """Writes `keys` from the desktop string tables into `bundle`, one .lproj per language."""
    localized_tables(bundle, {"Localizable": {key: key for key in keys}})


def localized_tables(bundle, tables):
    """Writes each table of `tables`, from its own key to the desktop string it shows."""
    locales = {"pt_br": "pt-BR", "zh_hans": "zh-Hans", "zh_hant": "zh-Hant"}

    def write(locale, strings):
        folder = bundle / f"{locale}.lproj"
        folder.mkdir()
        for name, keys in tables.items():
            (folder / f"{name}.strings").write_bytes(plistlib.dumps(
                {key: strings[source].replace("{}", "${applicationName}") for key, source in keys.items()},
                fmt=plistlib.FMT_BINARY))

    write("en", {source: source for keys in tables.values() for source in keys.values()})
    for path in (WORKSPACE / "desktop-config/src/strings").glob("*.jsonl"):
        lines = path.read_text(encoding="utf-8").splitlines()
        write(locales.get(path.stem, path.stem), dict(json.loads(line) for line in lines if line.startswith("[")))


def widget_strings(bundle):
    localized_strings(bundle, ("Continue", "Games", "PCs", "Recently played", "Streaming",
                               "Reconnecting…", "Open", "Return to stream", "Leave"))


def extract_app_intents(bundle, sources_list, sdk, arch, deploy, work, *, extra_flags=()):
    """Extract App Intents metadata for `bundle` from `sources_list`, matching Xcode's build."""
    values = work / f"{bundle.stem}.swiftconstvalues"
    protocols = work / f"{bundle.stem}-protocols.json"
    sources = work / f"{bundle.stem}-sources.txt"
    value_list = work / f"{bundle.stem}-values.txt"
    protocols.write_text(
        json.dumps(["AppIntent", "LiveActivityIntent", "AppShortcutsProvider"]),
        encoding="utf-8",
    )
    sources.write_text("".join(f"{src}\n" for src in sources_list), encoding="utf-8")
    value_list.write_text(f"{values}\n", encoding="utf-8")
    target = f"{arch}-apple-ios{deploy}" + ("-simulator" if sdk == "iphonesimulator" else "")
    sysroot = output("xcrun", "--sdk", sdk, "--show-sdk-path")
    subprocess.run([
        "xcrun", "--sdk", sdk, "swiftc", "-sdk", sysroot, "-target", target, "-parse-as-library",
        "-swift-version", "5", "-module-name", "NightjarPlay", "-whole-module-optimization",
        *extra_flags,
        "-emit-const-values-path", str(values),
        "-Xfrontend", "-const-gather-protocols-file", "-Xfrontend", str(protocols),
        "-emit-object", *[str(src) for src in sources_list], "-o", str(work / f"{bundle.stem}.o"),
    ], check=True)
    subprocess.run([
        "xcrun", "appintentsmetadataprocessor", "--output", str(bundle),
        "--toolchain-dir", str(Path(output("xcrun", "--find", "swiftc")).parents[2]),
        "--module-name", "NightjarPlay", "--sdk-root", sysroot,
        "--xcode-version", output("xcodebuild", "-version").split()[-1],
        "--platform-family", "iOS", "--deployment-target", deploy, "--target-triple", target,
        "--source-file-list", str(sources), "--swift-const-vals-list", str(value_list), "--force",
    ], check=True)


def build_shortcuts(app, info, sdk, arch, work):
    """Describe the app's Siri, Shortcuts and Live Activity intents to iOS, as Xcode does when it
    builds an app. The actions themselves are in the binary (desktop-media/build.rs), under the
    same module name."""
    localized_tables(app, {
        "Localizable": {key: key for key in (*SHORTCUT_TITLES, "Leave")},
        "AppShortcuts": {phrase.replace("{}", "${applicationName}"): phrase for phrase in SHORTCUT_PHRASES},
    })
    extract_app_intents(
        app,
        [DESKTOP_MEDIA / "src/ios_bridge/Shortcuts.swift", DESKTOP_MEDIA / "src/ios_bridge/Activity.swift"],
        sdk,
        arch,
        info["MinimumOSVersion"],
        work,
    )
    # What lets Siri understand a phrase that is not said word for word. Apple's tool empties its
    # temporary folder first.
    phrases = work / "phrases"
    phrases.mkdir()
    subprocess.run([
        "xcrun", "appintentsnltrainingprocessor", "--infoplist-path", str(app / "Info.plist"),
        "--temp-dir-path", str(phrases), "--bundle-id", info["CFBundleIdentifier"], "--product-path", str(app),
        "--extracted-metadata-path", str(app / "Metadata.appintents"), "--archive-ssu-assets",
    ], check=True, stdout=subprocess.DEVNULL)


def build_widget(app, info, sdk, arch, work=None):
    """Build and sign the WidgetKit extension before signing its enclosing app."""
    bundle = app / "PlugIns/NightjarWidget.appex"
    bundle.mkdir(parents=True)
    metadata = widget_info_plist(info)
    (bundle / "Info.plist").write_bytes(plistlib.dumps(metadata, fmt=plistlib.FMT_BINARY))
    widget_strings(bundle)
    binary = bundle / metadata["CFBundleExecutable"]
    deploy = info["MinimumOSVersion"]
    simulator = sdk == "iphonesimulator"
    target = f"{arch}-apple-ios{deploy}" + ("-simulator" if simulator else "")
    widget_sources = [
        DESKTOP_MEDIA / "src/ios_bridge/Activity.swift",
        DESKTOP / "packaging/ios/NightjarWidget.swift",
    ]
    subprocess.run([
        "xcrun", "--sdk", sdk, "swiftc", "-sdk", output("xcrun", "--sdk", sdk, "--show-sdk-path"),
        "-target", target, "-application-extension", "-parse-as-library", "-O", "-swift-version", "5",
        "-D", "NIGHTJAR_WIDGET", "-module-name", "NightjarPlay",
        "-Xfrontend", "-disable-autolink-framework", "-Xfrontend", "ActivityKit",
        "-Xfrontend", "-disable-autolink-framework", "-Xfrontend", "AppIntents",
        "-Xfrontend", "-disable-autolink-framework", "-Xfrontend", "_AppIntents_SwiftUI",
        "-Xlinker", "-weak_framework", "-Xlinker", "ActivityKit",
        "-Xlinker", "-weak_framework", "-Xlinker", "AppIntents",
        "-Xlinker", "-weak_framework", "-Xlinker", "_AppIntents_SwiftUI",
        # The system's entry point sets the extension up before @main runs. Without it WidgetKit traps at launch.
        "-Xlinker", "-e", "-Xlinker", "_NSExtensionMain",
        *[str(src) for src in widget_sources], "-o", str(binary),
    ], check=True)
    if work is None:
        with tempfile.TemporaryDirectory() as tmp:
            extract_app_intents(
                bundle, widget_sources, sdk, arch, deploy, Path(tmp),
                extra_flags=("-application-extension", "-D", "NIGHTJAR_WIDGET"),
            )
    else:
        extract_app_intents(
            bundle, widget_sources, sdk, arch, deploy, work,
            extra_flags=("-application-extension", "-D", "NIGHTJAR_WIDGET"),
        )
    check_binary(binary, arch, "ios", simulator, deploy)
    check_extension_entry(binary)
    subprocess.run(["codesign", "--force", "--sign", "-", str(bundle)], check=True)


def check_extension_entry(binary):
    """The verifier's check, for the builds nothing verifies afterwards."""
    sys.path.insert(0, str(Path(__file__).resolve().parent / "tests"))
    import verify_ios_bundle

    verify_ios_bundle.check_extension_entry(binary)


def write_app_group(path, info):
    """The entitlement for the folder the app and its Top Shelf share. A sideloader registers the group
    under its own name only when the binaries ask for one."""
    group = "group." + info["CFBundleIdentifier"]
    path.write_bytes(plistlib.dumps({"com.apple.security.application-groups": [group]}))
    return path


def build_top_shelf(app, info, sdk, arch, entitlements):
    """Build and sign the Apple TV Top Shelf extension before signing its enclosing app."""
    bundle = app / f"PlugIns/{TOP_SHELF_NAME}.appex"
    bundle.mkdir(parents=True)
    metadata = top_shelf_info_plist(info)
    (bundle / "Info.plist").write_bytes(plistlib.dumps(metadata, fmt=plistlib.FMT_BINARY))
    localized_strings(bundle, ("Continue", "Games", "PCs", "Recently played"))
    for card in TOP_SHELF_CARDS:
        for scale, size in TOP_SHELF_ART_SIZES.items():
            top_shelf_png(bundle / f"{card}-{scale}.png", card, size)
    binary = bundle / metadata["CFBundleExecutable"]
    deploy = info["MinimumOSVersion"]
    simulator = sdk == "appletvsimulator"
    section = ["-sectcreate", "__TEXT", "__entitlements", str(entitlements)] if simulator else []
    target = f"{arch}-apple-tvos{deploy}" + ("-simulator" if simulator else "")
    subprocess.run([
        "xcrun", "--sdk", sdk, "swiftc", "-sdk", output("xcrun", "--sdk", sdk, "--show-sdk-path"),
        "-target", target, "-application-extension", "-parse-as-library", "-O", "-swift-version", "5",
        "-module-name", TOP_SHELF_NAME,
        *[part for flag in section for part in ("-Xlinker", flag)],
        # An extension has no main of its own: the system's entry point loads the principal class.
        "-Xlinker", "-e", "-Xlinker", "_NSExtensionMain",
        str(DESKTOP / "packaging/tvos/NightjarTopShelf.swift"), "-o", str(binary),
    ], check=True)
    check_binary(binary, arch, "tvos", simulator, deploy)
    check_extension_entry(binary)
    check_principal_class(binary, TOP_SHELF_CLASS)
    subprocess.run(["codesign", "--force", "--sign", "-", "--entitlements", str(entitlements), str(bundle)], check=True)


def objc_class_names(listing):
    """Names of the classes a binary defines, from the text of `otool -oV`."""
    names, inside, expect_name = set(), False, False
    for line in listing.splitlines():
        if line.startswith("Contents of "):
            inside = "__objc_classlist" in line
        elif inside:
            # Only the first name in each class record identifies the class.
            # Nested method and property records have their own name fields.
            if re.match(r"^[0-9a-f]{8,}\s", line):
                expect_name = True
            elif line.startswith("Meta Class"):
                expect_name = False
            elif expect_name and line.lstrip().startswith("name "):
                expect_name = False
                match = re.match(r"^\s+name\s+0x[0-9a-f]+\s+([^\s(]\S*)\s*$", line)
                if match:
                    names.add(match.group(1))
    return names


def check_principal_class(binary, name):
    """The class Info.plist names has to be in the Objective-C metadata, which stripping leaves alone."""
    if name not in objc_class_names(output("otool", "-oV", binary)):
        raise RuntimeError(f"{binary.name} does not define the principal class {name}")


def output_paths(target, version, platform, arch, top_shelf):
    """Keep single-profile builds out of the release glob."""
    if platform == "tvos" and not top_shelf:
        return (target / "static-only/Nightjar.app",
                target / f"Nightjar-{version}-{platform}-static-{arch}.ipa")
    return target / "Nightjar.app", target / f"Nightjar-{version}-{platform}-{arch}.ipa"


def copy_licenses(notices, prefix):
    """Copies GPL/third-party notices and FFmpeg patches into the bundle's Licenses/ directory."""
    notices.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "LICENSE.txt", notices / "Nightjar-GPL-3.0.txt")
    shutil.copy2(ROOT / "CONTRIBUTORS.md", notices)
    shutil.copy2(DESKTOP / "assets/Figtree-OFL.txt", notices)
    shutil.copy2(DESKTOP / "assets/EguiFonts-LICENSES.txt", notices)
    shutil.copy2(DESKTOP / "assets/NOTICE-SONORA.txt", notices)
    shutil.copy2(DESKTOP / "assets/NOTICE-DECODERS.txt", notices)
    shutil.copy2(ROOT / "app/src/main/assets/pyrowave_notices.txt", notices)
    for notice in ("NOTICE-FSR1.txt", "NOTICE-SGSR1.txt", "NOTICE-SOUNDS.txt", "PluginFonts-OFL.txt"):
        shutil.copy2(ROOT / "app/src/main/assets" / notice, notices)
    shutil.copytree(prefix / "licenses", notices, dirs_exist_ok=True)
    shutil.copy2(DESKTOP_MEDIA / "ios-deps.sh", notices / "media-sources.sh")


def ios_build_env(base, triple, deploy, deploy_env="IPHONEOS_DEPLOYMENT_TARGET"):
    env = dict(base, **{deploy_env: deploy})
    if triple == "x86_64-apple-ios":
        # openh264-sys2 0.9.10 prefixes NASM symbols for macOS but misses Intel
        # iOS Simulator. Use its portable C++ fallback on this simulator only.
        env["OPENH264_NO_ASM"] = "1"
    return env


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="bundle a debug build")
    parser.add_argument(
        "--tvos",
        action="store_true",
        help="build the Apple TV app (appletvos / appletvsimulator) instead of the iPhone and iPad one",
    )
    parser.add_argument(
        "--simulator",
        action="store_true",
        help="build for the Simulator (iphonesimulator / appletvsimulator) instead of a physical device",
    )
    parser.add_argument(
        "--arch",
        choices=("arm64", "x86_64"),
        default="arm64",
        help="target architecture (default: arm64; x86_64 is simulator-only)",
    )
    parser.add_argument(
        "--ipa",
        action="store_true",
        help="also write an ad-hoc-signed sideloadable .ipa (Payload/Nightjar.app)",
    )
    parser.add_argument(
        "--deploy-target",
        help="minimum OS version (default: $IPHONEOS_DEPLOYMENT_TARGET or 16.0 for iOS, "
        "$TVOS_DEPLOYMENT_TARGET or 17.0 for tvOS)",
    )
    parser.add_argument(
        "--top-shelf",
        action=argparse.BooleanOptionalAction,
        help="include the Top Shelf extension on Apple TV (default on, disable for single-profile builds)",
    )
    parser.add_argument(
        "--app-store",
        action="store_true",
        help="leave out what Apple's App Store refuses, undocumented interfaces: Apple TV's switch to 120 Hz, and on "
             "iPhone and iPad the way to the Home Screen",
    )
    args = parser.parse_args()
    if args.top_shelf is not None and not args.tvos:
        parser.error("--top-shelf is for the Apple TV app: add --tvos")

    if args.top_shelf is None:
        args.top_shelf = args.tvos
    platform = "tvos" if args.tvos else "ios"
    spec = PLATFORMS[platform]
    if sys.platform != "darwin":
        parser.error(f"build the {spec['name']} app on macOS with Xcode installed")
    sdk = spec["sdks"][1 if args.simulator else 0]
    if (sdk, args.arch) not in RUST_TARGETS:
        parser.error(f"unsupported SDK/architecture combination: {sdk} / {args.arch}")
    if args.simulator and args.ipa:
        parser.error(f"--ipa is only for physical device ({spec['sdks'][0]}) builds, not --simulator")
    if platform == "tvos":
        # Every cargo and rustc call below (metadata, sysroot, build) uses the std-building toolchain.
        os.environ["RUSTUP_TOOLCHAIN"] = TVOS_TOOLCHAIN

    triple = RUST_TARGETS[(sdk, args.arch)]
    profile = "debug" if args.debug else "release"
    deploy = args.deploy_target or os.environ.get(spec["deploy_env"]) or spec["default_deploy"]
    target_root = Path(
        json.loads(output("cargo", "metadata", "--no-deps", "--format-version=1"))["target_directory"]
    )

    import fcntl

    target_root.mkdir(parents=True, exist_ok=True)
    lock = (target_root / ".ios-package.lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX)

    env = ios_build_env(os.environ, triple, deploy, spec["deploy_env"])
    # Only the option decides, not what the shell has set.
    env.pop("NIGHTJAR_APP_STORE", None)
    if args.app_store:
        env["NIGHTJAR_APP_STORE"] = "1"
    log = target_root / f"ios-deps-{sdk}-{args.arch}.log"
    with log.open("w", encoding="utf-8") as stream:
        result = subprocess.run(
            ["bash", str(DESKTOP_MEDIA / "ios-deps.sh"), str(target_root / "ios-native"), sdk, args.arch],
            env=env,
            stdout=stream,
            stderr=subprocess.STDOUT,
        )
    if result.returncode:
        raise SystemExit(f"{log}\n" + "\n".join(log.read_text(encoding="utf-8").splitlines()[-30:]))
    log_text = log.read_text(encoding="utf-8")
    for line in log_text.splitlines():
        if line.startswith("ios-deps: "):
            print(line)
    prefix = parse_ios_prefix(log_text)
    if not prefix.is_dir():
        raise RuntimeError(f"ios-deps.sh did not print a valid prefix directory: {prefix}")

    pkgconfig = str(prefix / "lib/pkgconfig")
    env.update(
        NIGHTJAR_IOS_DEPS_DIR=str(prefix),
        NIGHTJAR_FFMPEG_DIR=str(prefix),
        PKG_CONFIG_PATH=pkgconfig,
        PKG_CONFIG_LIBDIR=pkgconfig,
        PKG_CONFIG_ALLOW_CROSS="1",
    )

    # Remap host build paths out of panic locations and pass -ObjC so static Objective-C classes
    # and categories inside libSDL3.a and libnightjar_ios_bridges.a are never stripped by ld64.
    # Pass via `--config` (never `RUSTFLAGS` env) so `.cargo/config.toml` ARM crypto cfg flags stay active.
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    roots = [
        (ROOT, "/nightjar"),
        (cargo_home, "/cargo"),
        (Path(output("rustc", "--print", "sysroot")), "/rust"),
        (target_root, "/target"),
    ]
    flags = [f"--remap-path-prefix={source}={public}" for source, public in roots]
    flags += ["-C", "link-arg=-ObjC"]
    config = f"""target.'cfg(target_os = "{platform}")'.rustflags = """ + json.dumps(flags)

    command = [
        "cargo",
        "--config",
        config,
        "build",
        "--locked",
        "-p",
        "nightjar-desktop",
        "--target",
        triple,
        "--message-format=json-render-diagnostics",
        *spec["cargo_args"],
    ]
    if not args.debug:
        command.append("--release")
    elif args.simulator and os.environ.get("GITHUB_ACTIONS") == "true":
        # The simulator smoke test only needs to launch the app. It has no CPU rendering suite.
        command += ["--config", "profile.dev.package.nightjar-desktop-ui.opt-level=0"]

    build = subprocess.run(command, env=env, cwd=WORKSPACE, check=True, stdout=subprocess.PIPE, text=True)
    messages = (json.loads(line) for line in build.stdout.splitlines() if line.startswith("{"))
    version = next(
        value
        for message in messages
        if message.get("reason") == "build-script-executed"
        for name, value in message.get("env", [])
        if name == "NIGHTJAR_VERSION"
    )

    target = target_root / triple / profile
    with tempfile.TemporaryDirectory(dir=target) as work_dir:
        work = Path(work_dir)
        app = work / "Nightjar.app"
        app.mkdir(parents=True)
        binary = app / "nightjar"
        shutil.copy2(target / "nightjar", binary)
        binary.chmod(0o755)
        (app / "PkgInfo").write_bytes(b"APPL????")

        check_binary(binary, args.arch, platform, args.simulator, deploy)
        sys.path.insert(0, str(Path(__file__).resolve().parent / "tests"))
        from verify_ios_bundle import check_home_screen, check_undocumented

        check = check_undocumented if platform == "tvos" else check_home_screen
        check(binary.read_bytes(), app_store=args.app_store)

        if platform == "tvos":
            extra_icon_plist, has_asset_catalog = compile_tv_brand_assets(app, work, deploy, sdk)
        else:
            extra_icon_plist, has_asset_catalog = compile_assets_and_storyboard(app, work, deploy, sdk)
        copy_licenses(app / "Licenses", prefix)
        if os.environ.get("RUBYLIGHT_NETWORK_SDKS") == "1":
            sys.path.insert(0, str(WORKSPACE / "traverse"))
            import apple_networks
            apple_networks.stage(app, apple_networks.Target(sdk, args.arch, deploy), smoke_test=False)

        info = build_info_plist(
            version,
            deploy,
            simulator=args.simulator,
            extra_icon_plist=extra_icon_plist,
            has_asset_catalog=has_asset_catalog,
            platform=platform,
        )
        info.update(sdk_build_keys(sdk))
        with (app / "Info.plist").open("wb") as plist_file:
            plistlib.dump(info, plist_file, fmt=plistlib.FMT_BINARY)

        entitlements = []
        if platform == "ios":
            build_shortcuts(app, info, sdk, args.arch, work)
            build_widget(app, info, sdk, args.arch, work)
        elif args.top_shelf:
            # Without the asset catalog there is no static image to fall back on.
            if not has_asset_catalog:
                raise RuntimeError("--top-shelf needs the compiled Top Shelf image: actool failed")
            group = write_app_group(work / "app-group.entitlements", info)
            build_top_shelf(app, info, sdk, args.arch, group)
            entitlements = ["--entitlements", str(group)]

        # Ad-hoc sign Nightjar.app (required for Apple Silicon Simulator; sideloaders re-sign .ipa).
        subprocess.run(["codesign", "--force", "--sign", "-", *entitlements, str(app)], check=True)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)

        final, final_ipa = output_paths(target, version, platform, args.arch, args.top_shelf)
        ipa_path = work / final_ipa.name
        if args.ipa:
            payload = work / "Payload"
            payload.mkdir()
            subprocess.run(["ditto", str(app), str(payload / "Nightjar.app")], check=True)
            subprocess.run(
                ["ditto", "-c", "-k", "--norsrc", "--keepParent", str(payload), str(ipa_path)],
                check=True,
            )

        final.parent.mkdir(exist_ok=True)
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
        if args.ipa:
            ipa_path.replace(final_ipa)
            print(final_ipa)


if __name__ == "__main__":
    main()
