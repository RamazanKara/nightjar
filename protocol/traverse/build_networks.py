"""Stage desktop or Android network providers with their per-build license records."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from libzt.build import strip_android

ROOT = Path(__file__).resolve().parent
TAGS = "ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus"
# The TV image does not guarantee glibc's optional libresolv.so.2.
WEBOS_TAGS = TAGS + ",netgo"
# Nightjar on Android also leaves out features that tsnet/main.go cannot reach.
ANDROID_TAGS = ",".join((
    TAGS,
    "ts_omit_appconnectors",  # advertising this device as an app connector
    "ts_omit_debug",  # profiling and debug endpoints
    "ts_omit_drive",  # Taildrive file sharing
    "ts_omit_oauthkey",  # OAuth client secrets, which rlts_start_v2 refuses
    "ts_omit_serve",  # publishing local services with Serve and Funnel
))


def prepare_go(tsnet, env, offline=False):
    version = subprocess.check_output(["go", "env", "GOVERSION"], env=env,
                                      cwd=tsnet, text=True).strip()
    if version != "go1.27.5":
        raise SystemExit("Install Go 1.27.5 for the pinned network SDK build")
    if not offline:
        # The module server can be away for a moment. What is there already is kept.
        for pause in (5, 20, None):
            done = subprocess.run(["go", "mod", "download"], check=pause is None, env=env, cwd=tsnet)
            if done.returncode == 0:
                break
            time.sleep(pause)
        subprocess.run(["go", "mod", "verify"], check=True, env=env, cwd=tsnet)


def build_tsnet(library, env, *, tags=TAGS, ldflags=None, android=False):
    def run(*cmd, stdout=None):
        subprocess.run(cmd, check=True, env=env, cwd=ROOT / "tsnet", stdout=stdout)

    offline = env.get("NETWORK_SDK_OFFLINE") == "1"
    prepare_go(ROOT / "tsnet", env, offline)
    run("go", "build", "-mod=vendor" if offline else "-mod=readonly", "-trimpath", "-buildvcs=false",
        "-tags", tags, "-buildmode=c-shared", *([f"-ldflags={ldflags}"] if ldflags else []),
        "-o", library, ".")
    if android:
        # Before the notices, which record the hash of the packaged bytes.
        strip_android(library)
    with library.with_name(library.name + ".notices.txt").open("wb") as notices:
        run(sys.executable, ROOT / "tsnet/notices.py", library, stdout=notices)


def stage(output, android_abi=None, go_env=None, *, tags=TAGS, ldflags=None, toolchain=None):
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    target = "linux" if android_abi or toolchain else sys.platform
    name = {"win32": "rltsnet.dll", "darwin": "librltsnet.dylib",
            "linux": "librltsnet.so"}[target]
    zt = {"win32": "libzt-shared.dll", "darwin": "libzt.dylib",
          "linux": "libzt.so"}[target]
    libraries = output / "jniLibs" / android_abi if android_abi else output
    notices = output / "assets/overlay-notices" / android_abi if android_abi else output
    with tempfile.TemporaryDirectory(dir=output) as temp:
        dest = Path(temp)
        env = dict(os.environ, CGO_ENABLED="1", GOTOOLCHAIN="local", GOWORK="off",
                   GOTMPDIR=temp, TMPDIR=temp, TMP=temp, TEMP=temp)
        if toolchain:
            env["CMAKE_TOOLCHAIN_FILE"] = str(toolchain)
        if target == "win32" and os.environ.get("NETWORK_CC"):
            go_env = {"CC": os.environ["NETWORK_CC"]}
        build_tsnet(dest / name, {**env, **(go_env or {})}, tags=tags, ldflags=ldflags,
                    android=bool(android_abi))
        args = ["--android-abi", android_abi] if android_abi else []
        if toolchain:
            args.append("--webos")
        subprocess.run([sys.executable, ROOT / "libzt/build.py", dest, *args], env=env, check=True)
        for lib in (name, zt):
            digest = hashlib.sha256((dest / lib).read_bytes()).hexdigest()
            with (dest / (lib + ".notices.txt")).open(encoding="utf-8") as record:
                if record.readline().strip() != f"{lib} SHA256 {digest}":
                    raise SystemExit(f"Wrong network component notices for {lib}")
        libraries.mkdir(parents=True, exist_ok=True)
        notices.mkdir(parents=True, exist_ok=True)
        for lib in (name, zt):
            shutil.copy2(dest / lib, libraries)
            shutil.copy2(dest / (lib + ".notices.txt"), notices)
        if android_abi:
            # Beside jniLibs and assets, the two directories Gradle packages.
            shutil.copytree(dest / "debug-symbols", output / "debug-symbols" / android_abi, dirs_exist_ok=True)


if __name__ == "__main__":
    stage(Path(sys.argv[1]))
