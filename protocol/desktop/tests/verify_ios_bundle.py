#!/usr/bin/env python3
"""Verify a built iOS/iPadOS or Apple TV Nightjar.app or sideloadable .ipa bundle."""
import argparse
from datetime import datetime, timezone
import json
import os
import sys
from pathlib import Path
import plistlib
import re
import struct
import subprocess
import tempfile
import zipfile

COMMON_KEYS = (
    "CFBundleExecutable",
    "CFBundleIdentifier",
    "CFBundleShortVersionString",
    "CFBundleVersion",
    "LSRequiresIPhoneOS",
    "MinimumOSVersion",
    "GCSupportedGameControllers",
    "NSLocalNetworkUsageDescription",
    "NSBonjourServices",
    "CFBundleURLTypes",
)


REQUIRED_INFO_KEYS = COMMON_KEYS + (
    "UILaunchStoryboardName",
    "CADisableMinimumFrameDurationOnPhone",
    "UIApplicationSupportsIndirectInputEvents",
    "NSMicrophoneUsageDescription",
    "NSCameraUsageDescription",
    "NSPhotoLibraryAddUsageDescription",
    "NSSupportsLiveActivities",
)
TVOS_KEYS = COMMON_KEYS + ("DTPlatformName", "DTPlatformVersion", "DTSDKName", "DTSDKBuild")
WORKSPACE = Path(__file__).resolve().parents[2]
TOP_SHELF_APPEX = "NightjarTopShelf.appex"
TOP_SHELF_CLASS = "NightjarTopShelfProvider"
TOP_SHELF_ART = {f"{card}-{scale}.png": size for card in ("continue", "games", "pcs")
                 for scale, size in (("1x", 608), ("2x", 1216))}
APP_GROUPS = "com.apple.security.application-groups"


def parse_version_tuple(version):
    """Normalizes a dotted version string or numeric tuple into `(major, minor, patch)`."""
    if isinstance(version, tuple):
        if not 1 <= len(version) <= 3 or any(not isinstance(n, int) or n < 0 for n in version):
            raise ValueError(f"Invalid version tuple: {version!r}")
        return tuple(list(version) + [0] * (3 - len(version)))
    raw = str(version).strip()
    if not re.fullmatch(r"\d+(?:\.\d+){0,2}", raw):
        raise ValueError(f"Invalid version string: {version!r}")
    parts = [int(n) for n in raw.split(".")]
    while len(parts) < 3:
        parts.append(0)
    return tuple(parts)


def check_info_plist(info, *, platform, bundle_id=None):
    """Validates required Info.plist keys, entitlements metadata, and platform alignment."""
    tvos = platform == "tvos"
    required = TVOS_KEYS if tvos else REQUIRED_INFO_KEYS
    missing = [key for key in required if key not in info]
    if missing:
        raise ValueError(f"Info.plist is missing required keys: {', '.join(missing)}")
    suffix = "tvos" if tvos else "ios"
    if info["CFBundleIdentifier"] != (bundle_id or f"io.github.ramazankara.nightjar.{suffix}"):
        raise ValueError(f"Unexpected CFBundleIdentifier: {info['CFBundleIdentifier']}")
    if not info["LSRequiresIPhoneOS"]:
        raise ValueError("LSRequiresIPhoneOS must be true")
    if tvos:
        if "NSSupportsLiveActivities" in info:
            raise ValueError("Apple TV does not use Live Activities")
        for ios_only in (
            "NSMicrophoneUsageDescription",
            "NSCameraUsageDescription",
            "NSPhotoLibraryAddUsageDescription",
        ):
            if ios_only in info:
                raise ValueError(f"Apple TV must not declare iOS-only key {ios_only}")
        if info.get("UIDeviceFamily") != [3] or info["DTPlatformName"] != "appletvos":
            raise ValueError("Expected the Apple TV device family and platform")
        if not info["DTSDKBuild"] or info["DTSDKName"] != "appletvos" + info["DTPlatformVersion"]:
            raise ValueError("Expected Apple TV SDK metadata for re-signing")
        profiles = {controller.get("ProfileName") for controller in info["GCSupportedGameControllers"]}
        if not {"MicroGamepad", "ExtendedGamepad"} <= profiles:
            raise ValueError("Both the Siri Remote and extended gamepads must be supported")
        if info.get("GCSupportsControllerUserInteraction") is not True:
            raise ValueError("Apple TV must enable GCSupportsControllerUserInteraction for remote/pad UI")
        if info.get("GCSupportsMultipleMicroGamepads") is not True:
            raise ValueError("The Siri Remote must be separate from the Apple TV Remote app")
    elif info["NSSupportsLiveActivities"] is not True:
        raise ValueError("NSSupportsLiveActivities must be true")
    elif not info["CADisableMinimumFrameDurationOnPhone"]:
        raise ValueError("CADisableMinimumFrameDurationOnPhone must be true for 120 Hz ProMotion")
    if "_nvstream._tcp" not in info["NSBonjourServices"]:
        raise ValueError("NSBonjourServices must advertise _nvstream._tcp")
    schemes = [
        scheme
        for entry in info["CFBundleURLTypes"]
        for scheme in entry.get("CFBundleURLSchemes", [])
    ]
    if "rubylight" not in schemes:
        raise ValueError("CFBundleURLTypes must register the rubylight URL scheme")
    supported = info.get("CFBundleSupportedPlatforms") or []
    want_supported = {"device": "iPhoneOS", "simulator": "iPhoneSimulator", "tvos": "AppleTVOS"}[platform]
    if supported != [want_supported]:
        raise ValueError(
            f"CFBundleSupportedPlatforms is {supported}, expected [{want_supported!r}]"
        )


def check_links(binary):
    """Ensures an Apple binary links exclusively against Apple system frameworks and /usr/lib."""
    lines = subprocess.check_output(["otool", "-L", str(binary)], text=True).splitlines()[1:]
    names = []
    for line in lines:
        name = line.strip().rsplit(" (compatibility version ", 1)[0]
        if not name.startswith(("/usr/lib/", "/System/Library/")):
            raise ValueError(f"{binary.name} links a non-system dynamic library: {name}")
        names.append(name)
    return names


def check_top_shelf_links(binary):
    """Privacy contract: the Top Shelf extension never accesses the Keychain or network."""
    for name in check_links(binary):
        for forbidden in ("/Security.framework/", "/Network.framework/", "/CFNetwork.framework/"):
            if forbidden in name:
                raise ValueError(
                    f"Top Shelf extension {binary.name} must stay offline and Keychain-free (linked {name})"
                )


def check_extension_entry(binary):
    """An extension that starts anywhere but in the system's entry point crashes at launch, though it builds,
    signs and installs. Reads the address the process starts at and which import that is."""
    commands = subprocess.check_output(["otool", "-l", str(binary)], text=True)
    base = re.search(r"segname __TEXT\n\s+vmaddr (0x[0-9a-f]+)", commands)
    entry = re.search(r"cmd LC_MAIN\n\s+cmdsize \d+\n\s+entryoff (\d+)", commands)
    if not base or not entry:
        raise ValueError(f"Could not read where {binary.name} starts")
    start = int(base.group(1), 16) + int(entry.group(1))
    imports = subprocess.check_output(["otool", "-Iv", str(binary)], text=True)
    names = [name for address, name in re.findall(r"^(0x[0-9a-f]+)\s+\d+\s+(\S+)$", imports, re.MULTILINE)
             if int(address, 16) == start]
    if names != ["_NSExtensionMain"]:
        raise ValueError(f"{binary.name} does not start at _NSExtensionMain")


def check_widget_main(binary):
    """The system's entry point goes on to the widget's own @main. The linker does not miss it."""
    symbols = subprocess.check_output(["nm", "-gU", str(binary)], text=True)
    if not re.search(r" T _main$", symbols, re.MULTILINE):
        raise ValueError(f"{binary.name} has no @main widget")


def check_vtool(binary, *, platform, max_minos):
    """Verifies Mach-O platform and deployment target ceiling."""
    text = subprocess.check_output(["vtool", "-show-build", str(binary)], text=True)
    plat_match = re.search(r"^\s*platform\s+(\S+)", text, re.MULTILINE)
    minos_match = re.search(r"^\s*minos\s+([0-9.]+)", text, re.MULTILINE)
    if not plat_match or not minos_match:
        raise ValueError(f"Could not parse vtool -show-build output:\n{text}")
    got_plat = plat_match.group(1).upper()
    want_plat = {"device": "IOS", "simulator": "IOSSIMULATOR", "tvos": "TVOS",
                 "tvossimulator": "TVOSSIMULATOR"}[platform]
    if got_plat != want_plat:
        raise ValueError(f"{binary.name} has Mach-O platform {got_plat}, expected {want_plat}")
    got_minos = parse_version_tuple(minos_match.group(1))
    allowed_minos = parse_version_tuple(max_minos)
    if got_minos > allowed_minos:
        raise ValueError(f"{binary.name} minos {got_minos} exceeds allowed {allowed_minos}")


def check_widget_info(info, widget):
    expected = {
        "CFBundleIdentifier": info["CFBundleIdentifier"] + ".widget",
        "CFBundleExecutable": "NightjarWidget",
        "CFBundlePackageType": "XPC!",
        "NSExtension": {"NSExtensionPointIdentifier": "com.apple.widgetkit-extension"},
    }
    for key in ("CFBundleVersion", "CFBundleShortVersionString", "MinimumOSVersion",
                "CFBundleSupportedPlatforms", "UIDeviceFamily", "DTPlatformName"):
        if key not in info:
            raise ValueError(f"Missing app {key} for widget")
        expected[key] = info[key]
    for key, value in expected.items():
        if widget.get(key) != value:
            raise ValueError(f"Unexpected widget {key}: {widget.get(key)!r}")


def check_weak_link(binary, framework):
    # Both processes have to launch on iOS 16.0, which shipped without ActivityKit and with the first
    # AppIntents.
    commands = subprocess.check_output(["otool", "-l", str(binary)], text=True)
    links = [block for block in commands.split("Load command ")
             if f"/{framework}.framework/{framework} " in block]
    if not links or not all("cmd LC_LOAD_WEAK_DYLIB" in block for block in links):
        raise ValueError(f"{binary.name} must weak-link {framework} for iOS 16.0")


def check_binary(binary, *, platform, arch, max_minos):
    if not binary.is_file():
        raise ValueError(f"Missing executable {binary}")
    slices = subprocess.check_output(["lipo", "-archs", str(binary)], text=True).split()
    if slices != [arch]:
        raise ValueError(f"{binary.name}: expected [{arch}], found {slices}")
    check_vtool(binary, platform=platform, max_minos=max_minos)
    check_links(binary)
    if not platform.startswith("tvos"):
        check_weak_link(binary, "ActivityKit")
        check_weak_link(binary, "AppIntents")


# What ios_bridge/tv_mode.m leaves in a program: the interface's names, then its own.
UNDOCUMENTED = ("CADisplay", "TVOut", "setCurrentMode:", "hdrMode", "NightjarTvMode")
UNDOCUMENTED_SYMBOLS = ("nj_tv_mode", "nj_tv_modes", "nj_tv_set_mode", "nj_tv_hold", "nj_tv_keep", "nj_tv_kept")


def check_undocumented(data, *, app_store):
    """The interface behind Apple TV's 120 Hz output (ios_bridge/tv_mode.m): in the downloads, in no build for
    the App Store. To the end of each string, as CADisplayLink is an interface of its own. What comes before
    is no matter: the first string of a section follows anything. package-ios.py checks its builds with this."""
    found = [name for name in UNDOCUMENTED + UNDOCUMENTED_SYMBOLS if f"{name}\0".encode() in data]
    if app_store and found:
        raise ValueError(f"The App Store refuses undocumented interfaces: {', '.join(found)}")
    if not app_store and not set(UNDOCUMENTED) <= set(found):
        raise ValueError("The Apple TV app lacks its switch to 120 Hz: built with NIGHTJAR_APP_STORE=1?")


# What an iPhone's and iPad's way to the Home Screen leaves in a program: the undocumented call and its function
# (ios_bridge/home_screen.m). Ours is quick_suspend, a word of its own.
HOME_SCREEN = {
    "suspend": rb"(?<!\w)suspend\0",
    "nj_ios_go_home": rb"nj_ios_go_home\0",
}


def loaded_part(data):
    """A program without its link table (__LINKEDIT, always last): there an unstripped build has the names of
    Nightjar's own functions, cut into pieces such as "suspend"."""
    if data[:4] != b"\xcf\xfa\xed\xfe":
        return data
    at = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        command, size = struct.unpack_from("<II", data, at)
        if command == 0x19 and data[at + 8 : at + 24].rstrip(b"\0") == b"__LINKEDIT":
            return data[: struct.unpack_from("<Q", data, at + 40)[0]]
        at += size
    return data


def check_home_screen(data, *, app_store):
    """As check_undocumented, for iPhone and iPad."""
    loaded = loaded_part(data)
    found = [
        name
        for name, pattern in HOME_SCREEN.items()
        if re.search(pattern, data if name == "nj_ios_go_home" else loaded)
    ]
    if app_store and found:
        raise ValueError(f"The App Store refuses undocumented interfaces: {', '.join(found)}")
    if not app_store and "suspend" not in found:
        raise ValueError("The iPhone app lacks its way to the Home Screen: built with NIGHTJAR_APP_STORE=1?")


def check_top_shelf_info(info, extension):
    expected = {
        "CFBundleIdentifier": info["CFBundleIdentifier"] + ".topshelf",
        "CFBundleExecutable": "NightjarTopShelf",
        "CFBundlePackageType": "XPC!",
        "NSExtension": {
            "NSExtensionPointIdentifier": "com.apple.tv-top-shelf",
            "NSExtensionPrincipalClass": TOP_SHELF_CLASS,
        },
    }
    for key in ("CFBundleVersion", "CFBundleShortVersionString", "MinimumOSVersion",
                "CFBundleSupportedPlatforms", "UIDeviceFamily", "DTPlatformName",
                "DTPlatformVersion", "DTSDKName", "DTSDKBuild"):
        if key not in info:
            raise ValueError(f"Missing app {key} for the Top Shelf extension")
        expected[key] = info[key]
    for key, value in expected.items():
        if extension.get(key) != value:
            raise ValueError(f"Unexpected Top Shelf extension {key}: {extension.get(key)!r}")


def check_principal_class(binary, name):
    """Reads the Objective-C class list, not the symbol table, so stripping does not change the answer."""
    listing = subprocess.check_output(["otool", "-oV", str(binary)], text=True)
    inside, expect_name = False, False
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
                if match and match.group(1) == name:
                    return
    raise ValueError(f"{binary.name} does not define the principal class {name}")


def check_top_shelf_resources(bundle):
    for name, size in TOP_SHELF_ART.items():
        path = bundle / name
        data = path.read_bytes()[:24] if path.is_file() else b""
        if not data.startswith(b"\x89PNG\r\n\x1a\n"):
            raise ValueError(f"Top Shelf card art {name} is missing or not a PNG")
        got = (int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big"))
        if got != (size, size):
            raise ValueError(f"Top Shelf card art {name} is {got[0]}x{got[1]}, expected {size}x{size}")
    locales = {"pt_br": "pt-BR", "zh_hans": "zh-Hans", "zh_hant": "zh-Hant"}
    tables = (WORKSPACE / "desktop-config/src/strings").glob("*.jsonl")
    for locale in ["en", *(locales.get(path.stem, path.stem) for path in tables)]:
        path = bundle / f"{locale}.lproj/Localizable.strings"
        if not path.is_file():
            raise ValueError(f"Top Shelf extension is missing {locale} strings")
        strings = plistlib.loads(path.read_bytes())
        if not all(strings.get(key) for key in ("Continue", "Games", "PCs", "Recently played")):
            raise ValueError(f"Top Shelf extension has incomplete {locale} strings")


def check_static_top_shelf(app, info):
    """tvOS shows the app's own images whenever the extension supplies nothing."""
    images = info.get("TVTopShelfImage") or {}
    names = [images.get(key) for key in ("TVTopShelfPrimaryImage", "TVTopShelfPrimaryImageWide")]
    if not all(names) or not (app / "Assets.car").is_file():
        raise ValueError("The app's static Top Shelf image is missing")
    listing = subprocess.check_output(
        ["xcrun", "--sdk", "appletvos", "assetutil", "--info", str(app / "Assets.car")], text=True)
    compiled = {entry.get("Name") for entry in json.loads(listing)}
    for name in names:
        if name not in compiled:
            raise ValueError(f"Assets.car has no static Top Shelf image {name!r}")


def signed_entitlements(bundle):
    result = subprocess.run(["codesign", "-d", "--entitlements", "-", "--xml", str(bundle)],
                            check=True, capture_output=True)
    return plistlib.loads(result.stdout) if result.stdout.strip() else {}


def check_profile(profile, entitlements, identifier, *, platform):
    """Check the decoded profile against the signed bundle, without logging device IDs."""
    if platform not in profile.get("Platform", []):
        raise ValueError(f"Expected provisioning profile for {platform}")
    expires = profile.get("ExpirationDate")
    if not expires or expires.replace(tzinfo=timezone.utc) <= datetime.now(timezone.utc):
        raise ValueError("Missing or expired provisioning profile date")
    team_key = "com.apple.developer.team-identifier"
    team = entitlements.get(team_key)
    permitted_entitlements = profile.get("Entitlements", {})
    if (not team or team not in profile.get("TeamIdentifier", [])
            or permitted_entitlements.get(team_key, team) != team):
        raise ValueError("Provisioning team does not match the signature")
    signed = entitlements.get("application-identifier")
    permitted = permitted_entitlements.get("application-identifier", "")
    if not signed or signed not in [f"{prefix}.{identifier}" for prefix in profile.get("ApplicationIdentifierPrefix", [])]:
        raise ValueError("Signed application identifier does not match the bundle")
    if signed != permitted and not (permitted.endswith(".*") and signed.startswith(permitted[:-1])):
        raise ValueError("Profile does not permit this application identifier")
    return team


def check_app_group(bundle, info):
    group = "group." + info["CFBundleIdentifier"]
    if signed_entitlements(bundle).get(APP_GROUPS) != [group]:
        raise ValueError(f"{bundle.name} requires exactly {group}")
    return group


def report_provisioning(bundle, *, platform, resigned, group=None):
    """Prints what a re-signed install is diagnosed with, and checks shared storage access."""
    entitlements = signed_entitlements(bundle)
    details = subprocess.run(["codesign", "-d", "--verbose=2", str(bundle)],
                             check=True, capture_output=True, text=True).stderr
    signature = [line for line in details.splitlines()
                 if line.startswith(("Identifier=", "TeamIdentifier=", "Signature=", "Authority="))]
    path = bundle / "embedded.mobileprovision"
    print(f"{bundle.name}: {', '.join(signature)}, profile present={path.is_file()}, "
          f"entitlement keys={sorted(entitlements)}")
    if group is None and APP_GROUPS in entitlements:
        raise ValueError(f"{bundle.name} must not have an app group entitlement")
    if not path.is_file():
        if resigned or "application-identifier" in entitlements:
            raise ValueError(f"{bundle.name} lacks a provisioning profile")
        return None
    profile = plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", str(path)]))
    identifier = plistlib.loads((bundle / "Info.plist").read_bytes())["CFBundleIdentifier"]
    if group and group not in profile.get("Entitlements", {}).get(APP_GROUPS, []):
        raise ValueError(f"{bundle.name} profile does not grant {group}")
    team = check_profile(profile, entitlements, identifier, platform=platform)
    if re.findall(r"^TeamIdentifier=([A-Z0-9]+)$", details, re.MULTILINE) != [team]:
        raise ValueError(f"{bundle.name} signing team does not match the provisioning profile")
    return team


def check_provisioning(app, extension, *, platform, resigned):
    if platform == "simulator" or (platform == "device" and not resigned):
        return
    expected = "tvOS" if platform == "tvos" else "iOS"
    group = None
    if platform == "tvos" and extension:
        info = plistlib.loads((app / "Info.plist").read_bytes())
        group = check_app_group(app, info)
        check_app_group(extension, info)
    team = report_provisioning(app, platform=expected, resigned=resigned, group=group)
    if extension and report_provisioning(extension, platform=expected, resigned=resigned, group=group) != team:
        raise ValueError(f"App and {extension.name} must be provisioned together by the same team")


def check_tvos_extensions(app, info, *, top_shelf, platform, arch, max_minos):
    plugins = app / "PlugIns"
    entries = sorted(path.name for path in plugins.iterdir()) if plugins.is_dir() else []
    wanted = [TOP_SHELF_APPEX] if top_shelf else []
    extensions = sorted(path.relative_to(app).as_posix() for path in app.rglob("*.appex"))
    if entries != wanted or extensions != [f"PlugIns/{name}" for name in wanted]:
        raise ValueError(f"Expected PlugIns {wanted}, found {entries} and extensions {extensions}")
    check_static_top_shelf(app, info)
    if not top_shelf:
        return None
    bundle = plugins / TOP_SHELF_APPEX
    if not (bundle / "Info.plist").is_file():
        raise ValueError(f"Missing {TOP_SHELF_APPEX}/Info.plist")
    extension = plistlib.loads((bundle / "Info.plist").read_bytes())
    check_top_shelf_info(info, extension)
    binary = bundle / extension["CFBundleExecutable"]
    check_binary(binary, platform=platform, arch=arch, max_minos=max_minos)
    check_top_shelf_links(binary)
    check_extension_entry(binary)
    check_principal_class(binary, extension["NSExtension"]["NSExtensionPrincipalClass"])
    check_top_shelf_resources(bundle)
    return bundle


def check_leave_intent(action, *, label):
    if action.get("isDiscoverable", True) or action.get("openAppWhenRun", True):
        raise ValueError(f"{label} LeaveStreamIntent must stay hidden and never open the app")
    params = [param.get("name") for param in action.get("parameters", [])]
    if params != ["token"]:
        raise ValueError(f"Unexpected {label} LeaveStreamIntent parameters: {params!r}")


def check_shortcuts(app):
    """iOS offers Siri and Shortcuts only the actions this metadata names, plus the hidden
    Live Activity Leave intent."""
    path = app / "Metadata.appintents/extract.actionsdata"
    if not path.is_file():
        raise ValueError("The Siri and Shortcuts metadata is missing")
    metadata = json.loads(path.read_text(encoding="utf-8"))
    siri = {"ContinueLastGame", "ShowGames", "ShowPCs"}
    offered = {shortcut["actionIdentifier"] for shortcut in metadata.get("autoShortcuts", [])}
    actions = metadata["actions"]
    if offered != siri or set(actions) != (siri | {"LeaveStreamIntent"}):
        raise ValueError(f"Unexpected Siri and Shortcuts actions: {sorted(offered)}")
    if any(actions[name].get("parameters") for name in siri):
        raise ValueError("Siri actions must take no parameters")
    check_leave_intent(actions["LeaveStreamIntent"], label="App")
    # The tool that trains the phrases also ends well when it found none.
    if not (app / "en.lproj/nlu.appintents").is_dir():
        raise ValueError("The Siri phrases are not trained")


def check_widget_intents(bundle):
    """The widget extension carries only the hidden Live Activity Leave intent metadata."""
    path = bundle / "Metadata.appintents/extract.actionsdata"
    if not path.is_file():
        raise ValueError("The widget Live Activity intent metadata is missing")
    metadata = json.loads(path.read_text(encoding="utf-8"))
    actions = metadata.get("actions", {})
    if set(actions) != {"LeaveStreamIntent"} or metadata.get("autoShortcuts"):
        raise ValueError(f"Unexpected widget intent actions: {sorted(actions)}")
    check_leave_intent(actions["LeaveStreamIntent"], label="Widget")


def verify_app(app_path, *, platform, arch, max_minos=(16, 0, 0), top_shelf=False, bundle_id=None, resigned=False,
               app_store=False):
    if top_shelf and platform != "tvos":
        raise ValueError("The Top Shelf extension is only for Apple TV")
    app = Path(app_path)
    if not app.is_dir():
        raise ValueError(f"{app} is not an .app directory")
    if (app / "Contents").exists():
        raise ValueError(f"{app} uses a macOS Contents/ layout instead of flat iOS bundle layout")

    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)

    info_path = app / "Info.plist"
    if not info_path.is_file():
        raise ValueError(f"{app} is missing Info.plist")
    info = plistlib.loads(info_path.read_bytes())
    check_info_plist(info, platform=platform, bundle_id=bundle_id)
    if (resigned or os.environ.get("RUBYLIGHT_NETWORK_SDKS") == "1"
            or any((app / "Frameworks" / f"{name}.framework").exists() for name in ("rltsnet", "zt"))):
        sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "traverse"))
        import apple_networks
        sdk = {"device": "iphoneos", "simulator": "iphonesimulator", "tvos": "appletvos"}[platform]
        apple_networks.verify(app, apple_networks.Target(sdk, arch, info["MinimumOSVersion"]),
                              resigned=resigned)

    check_binary(app / info["CFBundleExecutable"], platform=platform, arch=arch, max_minos=max_minos)

    if platform == "tvos":
        check_undocumented((app / info["CFBundleExecutable"]).read_bytes(), app_store=app_store)
        bundle = check_tvos_extensions(app, info, top_shelf=top_shelf, platform=platform, arch=arch,
                                       max_minos=max_minos)
    else:
        check_home_screen((app / info["CFBundleExecutable"]).read_bytes(), app_store=app_store)
        bundle = app / "PlugIns/NightjarWidget.appex"
        if not (bundle / "Info.plist").is_file():
            raise ValueError("Missing NightjarWidget.appex or its Info.plist")
        widget = plistlib.loads((bundle / "Info.plist").read_bytes())
        check_widget_info(info, widget)
        check_binary(bundle / widget["CFBundleExecutable"], platform=platform, arch=arch, max_minos=max_minos)
        check_weak_link(bundle / widget["CFBundleExecutable"], "_AppIntents_SwiftUI")
        check_extension_entry(bundle / widget["CFBundleExecutable"])
        check_widget_main(bundle / widget["CFBundleExecutable"])
        check_widget_intents(bundle)
        storyboardc = app / f"{info['UILaunchStoryboardName']}.storyboardc"
        if not storyboardc.is_dir():
            raise ValueError(f"{app} is missing compiled launch storyboard {storyboardc.name}")
    check_provisioning(app, bundle, platform=platform, resigned=resigned)
    if platform != "tvos":
        check_shortcuts(app)
        check_weak_link(app / info["CFBundleExecutable"], "AppIntents")
    if not (app / "Assets.car").is_file() and (platform == "tvos" or not (app / "AppIcon-1024.png").is_file()):
        raise ValueError(f"{app} is missing Assets.car and fallback AppIcon PNGs")

    patches = Path(__file__).resolve().parents[2] / "desktop-media/ffmpeg-patches/macos"
    missing_patches = [
        p.name for p in sorted(patches.glob("*.patch"))
        if not (app / "Licenses/FFmpeg" / p.name).is_file()
    ]
    if missing_patches:
        raise ValueError(f"FFmpeg is bundled without its patches: {', '.join(missing_patches)}")
    for notice in (
        "Nightjar-GPL-3.0.txt",
        "Figtree-OFL.txt",
        "EguiFonts-LICENSES.txt",
        "PluginFonts-OFL.txt",
        "NOTICE-SONORA.txt",
        "NOTICE-DECODERS.txt",
        "libde265/COPYING",
        "pyrowave_notices.txt",
        "NOTICE-FSR1.txt",
        "NOTICE-SGSR1.txt",
        "NOTICE-SOUNDS.txt",
        "media-sources.sh",
    ):
        if not (app / "Licenses" / notice).is_file():
            raise ValueError(f"{app} is missing Licenses/{notice}")

    print(
        f"Verified {platform} {arch} bundle: Nightjar {info['CFBundleShortVersionString']} "
        f"(minimum OS {info['MinimumOSVersion']})"
    )


def verify_ipa(ipa_path, *, platform, arch, max_minos=(16, 0, 0), top_shelf=False, bundle_id=None, resigned=False,
               app_store=False):
    ipa = Path(ipa_path)
    if not ipa.is_file():
        raise ValueError(f"{ipa} does not exist")
    with tempfile.TemporaryDirectory(prefix="Nightjar ipa verify ") as tmp:
        with zipfile.ZipFile(ipa) as zf:
            names = zf.namelist()
            if not any(n.startswith("Payload/Nightjar.app/") for n in names):
                raise ValueError(f"{ipa.name} does not contain Payload/Nightjar.app/")
        # Use ditto on macOS so Unix executable bits and symlinks survive extraction for codesign.
        subprocess.run(["ditto", "-x", "-k", str(ipa), tmp], check=True)
        verify_app(
            Path(tmp) / "Payload/Nightjar.app",
            platform=platform,
            arch=arch,
            max_minos=max_minos,
            top_shelf=top_shelf, bundle_id=bundle_id, resigned=resigned, app_store=app_store,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="path to Nightjar.app or Nightjar-*.ipa")
    parser.add_argument(
        "--platform",
        choices=("device", "simulator", "tvos"),
        default="device",
        help="expected Mach-O platform (device=IOS, simulator=IOSSIMULATOR, tvos=TVOS)",
    )
    parser.add_argument("--arch", choices=("arm64", "x86_64"), default="arm64")
    parser.add_argument(
        "--max-minos",
        default=None,
        help="maximum allowed deployment target (defaults to 17.0 for tvos, 16.0 for iOS)",
    )
    parser.add_argument(
        "--top-shelf", action=argparse.BooleanOptionalAction,
        help="require the Top Shelf extension on Apple TV (default on, disable for single-profile builds)")
    parser.add_argument("--resigned", action="store_true",
                        help="check the new signing team and SDK inventory after re-signing a verified release")
    parser.add_argument("--app-store", action="store_true",
                        help="the build is for Apple's App Store, without undocumented interfaces")
    parser.add_argument("--bundle-id", help="expected app identifier after re-signing")
    args = parser.parse_args()
    if args.bundle_id and args.platform != "tvos" and not args.resigned:
        parser.error("--bundle-id needs --resigned or --platform tvos")
    if args.top_shelf is not None and args.platform != "tvos":
        parser.error("--top-shelf needs --platform tvos")
    if args.top_shelf is None:
        args.top_shelf = args.platform == "tvos"
    max_minos_raw = args.max_minos or ("17.0" if args.platform == "tvos" else "16.0")
    max_minos = parse_version_tuple(max_minos_raw)
    if args.target.suffix.lower() == ".ipa":
        verify_ipa(args.target, platform=args.platform, arch=args.arch, max_minos=max_minos,
                   top_shelf=args.top_shelf, bundle_id=args.bundle_id, resigned=args.resigned,
                   app_store=args.app_store)
    else:
        verify_app(args.target, platform=args.platform, arch=args.arch, max_minos=max_minos,
                   top_shelf=args.top_shelf, bundle_id=args.bundle_id, resigned=args.resigned,
                   app_store=args.app_store)


if __name__ == "__main__":
    main()
