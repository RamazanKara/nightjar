"""Build signed iOS or tvOS provider frameworks and a simulator load test.

Use a separate output directory per build. Run the simulator test with
xcrun simctl spawn <udid> <absolute-output-directory>/network-smoke.
"""

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import plistlib
import re
import shlex
import subprocess
import sys
import tempfile

from build_networks import ROOT, TAGS, prepare_go
from libzt import build as libzt

SDKS = {
    "iphoneos": ("iOS", "iPhoneOS", "IOS"),
    "iphonesimulator": ("iOS", "iPhoneSimulator", "IOSSIMULATOR"),
    "appletvos": ("tvOS", "AppleTVOS", "TVOS"),
    "appletvsimulator": ("tvOS", "AppleTVSimulator", "TVOSSIMULATOR"),
}
PROVIDERS = {"tailscale": "rltsnet", "zerotier": "zt"}
EXPORTS = {
    "rltsnet": """
        rlts_start_v2 rlts_login rlts_resolve rlts_dial rlts_pairing rlts_pairing_bound rlts_stream rlts_poll rlts_send rlts_recv rlts_healthy rlts_path rlts_close
    """.split(),
    "zt": """
        rubylight_zt_idle rubylight_zt_interface rubylight_zt_bind rubylight_zt_prefix
        zts_init_from_memory zts_id_new zts_id_pair_is_valid zts_init_allow_net_cache zts_init_allow_roots_cache
        zts_init_allow_port_mapping zts_init_set_roots zts_node_start zts_node_stop zts_node_get_id
        zts_node_is_online zts_net_join zts_net_leave zts_net_get_status zts_addr_get zts_bsd_socket
        zts_bsd_bind zts_bsd_getsockname zts_bsd_poll zts_bsd_sendto zts_bsd_recvfrom zts_bsd_close
    """.split(),
}


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def version(text):
    if not re.fullmatch(r"\d+(?:\.\d+){0,2}", text):
        raise ValueError(f"Invalid deployment version: {text}")
    return tuple(int(n) for n in text.split(".") + ["0"] * (2 - text.count(".")))


@dataclass(frozen=True)
class Target:
    sdk: str
    arch: str
    deploy: str

    @property
    def simulator(self):
        return self.sdk.endswith("simulator")

    def __post_init__(self):
        if self.arch == "x86_64" and not self.simulator:
            raise ValueError("x86_64 requires a simulator SDK")
        version(self.deploy)

    @property
    def triple(self):
        system = SDKS[self.sdk][0].lower()
        return f"{self.arch}-apple-{system}{self.deploy}" + ("-simulator" if self.simulator else "")

    def flags(self, sysroot):
        return ["-target", self.triple, "-isysroot", sysroot]


def check_binary(binary, target):
    if output("lipo", "-archs", binary).split() != [target.arch]:
        raise ValueError(f"Wrong architecture in {binary}")
    build = output("vtool", "-show-build", binary)
    platform = re.findall(r"(?m)^\s*PLATFORM\s+(\S+)", build.upper())
    versions = re.findall(r"(?m)^\s*minos\s+([0-9.]+)", build)
    if (platform != [SDKS[target.sdk][2]] or len(versions) != 1
            or version(versions[0]) != version(target.deploy)):
        raise ValueError(f"Expected {target.triple} in {binary}, got {build}")
    if binary.name in EXPORTS:
        identity = f"@rpath/{binary.name}.framework/{binary.name}"
        deps = [line.strip().split(" (compatibility version ")[0]
                for line in output("otool", "-L", binary).splitlines()[1:]]
        if deps[:1] != [identity] or any(not dep.startswith(("/usr/lib/", "/System/Library/"))
                                        for dep in deps[1:]):
            raise ValueError(f"Unexpected install name or dependencies for {binary}: {deps}")
        exported = output("nm", "-gUj", binary).splitlines()
        for symbol in EXPORTS[binary.name]:
            if "_" + symbol not in exported:
                raise ValueError(f"{binary} missing {symbol}")


def build_tsnet(work, target, sysroot):
    # Go uses GOOS=ios for Darwin mobile. Its linker copies LC_BUILD_VERSION
    # from cgo objects, so compile those with the actual SDK and clang target.
    flags = shlex.join(target.flags(sysroot))
    env = dict(os.environ, GOOS="ios", GOARCH="amd64" if target.arch == "x86_64" else "arm64",
               CGO_ENABLED="1", GOTOOLCHAIN="local", GOWORK="off", CC="clang",
               CGO_CFLAGS=flags, CGO_LDFLAGS=flags)
    offline = env.get("NETWORK_SDK_OFFLINE") == "1"
    prepare_go(ROOT / "tsnet", env, offline)
    archive = work / "rltsnet.a"
    subprocess.run(["go", "build", "-mod=vendor" if offline else "-mod=readonly",
                    "-buildmode=c-archive", "-trimpath", "-buildvcs=false", "-tags", TAGS,
                    "-o", archive, "."], cwd=ROOT / "tsnet", env=env, check=True)
    return archive, env


def build_zt(work, target, sysroot):
    source = work / "libzt"
    source.mkdir()
    libzt.prepare(source)
    # Nightjar turns off port mapping. Do not compile the gateway discovery
    # code (net/route.h is not part of the public mobile SDK).
    options = work / "apple.cmake"
    options.write_text("add_compile_options(-UZT_USE_MINIUPNPC)\n", encoding="utf-8")
    build = work / "build"
    subprocess.run([
        "cmake", "-S", source, "-B", build, "-G", "Unix Makefiles", "-DCMAKE_BUILD_TYPE=Release",
        "-DCMAKE_POLICY_VERSION_MINIMUM=3.5", "-DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY",
        f"-DCMAKE_PROJECT_INCLUDE={options}", f"-DCMAKE_SYSTEM_NAME={SDKS[target.sdk][0]}",
        f"-DCMAKE_OSX_SYSROOT={sysroot}", f"-DCMAKE_OSX_ARCHITECTURES={target.arch}",
        f"-DCMAKE_OSX_DEPLOYMENT_TARGET={target.deploy}", "-DCMAKE_CXX_FLAGS=-include stdexcept",
        "-DALLOW_INSTALL_TARGET=OFF", "-DBUILD_STATIC_LIB=OFF", "-DBUILD_SHARED_LIB=OFF",
        "-DBUILD_HOST_SELFTEST=OFF", "-DZTS_DISABLE_CENTRAL_API=ON",
    ], check=True)
    targets = ("zt_pic", "zto_pic", "lwip_pic")
    subprocess.run(["cmake", "--build", build, "--target", *targets, "--parallel",
                    os.getenv("CMAKE_BUILD_PARALLEL_LEVEL", "4")], check=True)
    return [build / "lib" / f"lib{name}.a" for name in targets]


def sign(path):
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", path], check=True)
    subprocess.run(["codesign", "--verify", "--strict", path], check=True)


def framework(work, dest, target, sysroot, name):
    folder = dest / "Frameworks" / f"{name}.framework"
    folder.mkdir(parents=True)
    binary = folder / name
    install_name = f"@rpath/{folder.name}/{name}"
    exports = work / "exports.txt"
    exports.write_text("".join(f"_{symbol}\n" for symbol in EXPORTS[name]), encoding="utf-8")
    link = ["xcrun", "--sdk", target.sdk, "clang++" if name == "zt" else "clang", *target.flags(sysroot),
            "-dynamiclib", "-install_name", install_name, "-Wl,-all_load",
            "-Wl,-exported_symbols_list," + str(exports), "-o", binary]
    if name == "rltsnet":
        archive, env = build_tsnet(work, target, sysroot)
        # A C archive needs its consumer to pass Go's DNS and TLS linker flags.
        link.extend([archive, "-lresolv", "-framework", "CoreFoundation", "-framework", "Security"])
    else:
        link.extend(build_zt(work, target, sysroot))
    subprocess.run(link, check=True)
    (folder / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleExecutable": name, "CFBundleName": name, "CFBundlePackageType": "FMWK",
        "CFBundleIdentifier": f"io.github.ramazankara.nightjar.{name}",
        "CFBundleInfoDictionaryVersion": "6.0", "CFBundleVersion": "1",
        "CFBundleShortVersionString": "1.0", "MinimumOSVersion": target.deploy,
        "CFBundleSupportedPlatforms": [SDKS[target.sdk][1]],
    }))
    sign(folder)
    check_binary(binary, target)
    notice = dest / "Licenses" / f"{name}.notices.txt"
    if name == "rltsnet":
        with notice.open("wb") as stream:
            subprocess.run([sys.executable, ROOT / "tsnet/notices.py", binary],
                           env=env, stdout=stream, check=True)
    else:
        with notice.open("w", encoding="utf-8") as stream:
            libzt.write_notices(work / "libzt", binary, stream, extra_changes=(
                "Rubylight changes, 2026-12-28: omit UPnP and NAT-PMP from Apple mobile builds."
            ))


def smoke_source(names):
    # Calling into Go waits for runtime initialization. An empty state path
    # fails immediately, before tsnet can open a socket or enroll a node.
    probes = {
        "rltsnet": '((uintptr_t (*)(char *, char *, char *))dlsym(lib, "rlts_start_v2"))("", "", "") != 0',
        "zt": '((int (*)(void))dlsym(lib, "rubylight_zt_idle"))() != 1',
    }
    source = "#include <stdint.h>\n#include <stdio.h>\n#include <dlfcn.h>\nint main(void) {\n"
    for name in names:
        symbols = ", ".join(f'"{symbol}"' for symbol in EXPORTS[name])
        source += f"""
    {{
        const char *symbols[] = {{{symbols}}};
        void *lib = dlopen("@executable_path/Frameworks/{name}.framework/{name}", RTLD_NOW | RTLD_LOCAL);
        if (!lib) {{ fprintf(stderr, "%s\\n", dlerror()); return 1; }}
        for (size_t i = 0; i < sizeof(symbols) / sizeof(*symbols); i++) {{
            if (!dlsym(lib, symbols[i])) {{ fprintf(stderr, "%s\\n", dlerror()); return 1; }}
        }}
        if ({probes[name]}) {{ fputs("{name} probe failed\\n", stderr); return 1; }}
        puts("{name} loaded and probed");
    }}
"""
    return source + "return 0;\n}\n"


def stage(dest, target, provider="both", *, smoke_test=True):
    sysroot = output("xcrun", "--sdk", target.sdk, "--show-sdk-path")
    names = PROVIDERS.values() if provider == "both" else [PROVIDERS[provider]]
    (dest / "Licenses").mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest) as work:
        for name in names:
            framework(Path(work), dest, target, sysroot, name)
        if target.simulator and smoke_test:
            smoke = dest / "network-smoke"
            subprocess.run(["xcrun", "--sdk", target.sdk, "clang", *target.flags(sysroot), "-x", "c", "-",
                            "-o", smoke], input=smoke_source(names), text=True, check=True)
            sign(smoke)
            check_binary(smoke, target)


def signing_team(bundle):
    info = subprocess.check_output(["codesign", "-dv", "--verbose=2", bundle],
                                   stderr=subprocess.STDOUT, text=True)
    team = re.search(r"^TeamIdentifier=([A-Z0-9]+)$", info, re.MULTILINE)
    if not team:
        raise ValueError(f"{bundle.name}: missing signing team")
    return team[1]


def verify(app, target, *, resigned=False):
    """Check the final signed frameworks, including those unpacked from a release IPA."""
    from verify_networks import check_payload, check_inventory

    team = signing_team(app) if resigned else None

    arch = "amd64" if target.arch == "x86_64" else target.arch
    for name in PROVIDERS.values():
        folder = app / "Frameworks" / f"{name}.framework"
        binary = folder / name
        notice = app / "Licenses" / f"{name}.notices.txt"
        info = plistlib.loads((folder / "Info.plist").read_bytes())
        if (info.get("CFBundleExecutable") != name or info.get("CFBundlePackageType") != "FMWK"
                or info.get("CFBundleSupportedPlatforms") != [SDKS[target.sdk][1]]
                or version(info["MinimumOSVersion"]) != version(target.deploy)):
            raise ValueError(f"{name}: wrong framework metadata for {target.sdk}")
        check_binary(binary, target)
        if resigned:
            # The original release hash covers the old signature. The bundle
            # verifier checks the new signature recursively before this step.
            if signing_team(folder) != team:
                raise ValueError(f"{name}: framework signing team differs from app")
            check_inventory(name, binary.read_bytes(), notice.read_text(encoding="utf-8"), arch, "ios")
        else:
            check_payload(name, binary.read_bytes(), notice.read_bytes(), arch, "ios")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--sdk", choices=SDKS, required=True)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), default="arm64")
    parser.add_argument("--deploy", required=True)
    parser.add_argument("--provider", choices=(*PROVIDERS, "both"), default="both")
    args = parser.parse_args()
    stage(args.output.resolve(), Target(args.sdk, args.arch, args.deploy), args.provider)
