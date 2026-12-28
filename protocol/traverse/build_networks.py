"""Stage desktop or Android network providers with their per-build license records."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent
TAGS = "ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus"


def prepare_go(tsnet, env, offline=False):
    version = subprocess.check_output(["go", "env", "GOVERSION"], env=env,
                                      cwd=tsnet, text=True).strip()
    if version != "go1.27.5":
        raise SystemExit("Install Go 1.27.5 for the pinned network SDK build")
    if not offline:
        for action in ("download", "verify"):
            subprocess.run(["go", "mod", action], check=True, env=env, cwd=tsnet)


def build_tsnet(library, env):
    def run(*cmd, stdout=None):
        subprocess.run(cmd, check=True, env=env, cwd=ROOT / "tsnet", stdout=stdout)

    offline = env.get("NETWORK_SDK_OFFLINE") == "1"
    prepare_go(ROOT / "tsnet", env, offline)
    run("go", "build", "-mod=vendor" if offline else "-mod=readonly", "-trimpath", "-buildvcs=false",
        "-tags", TAGS, "-buildmode=c-shared",
        "-o", library, ".")
    with library.with_name(library.name + ".notices.txt").open("wb") as notices:
        run(sys.executable, ROOT / "tsnet/notices.py", library, stdout=notices)


def stage(output, android_abi=None, go_env=None):
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    target = "linux" if android_abi else sys.platform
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
        if target == "win32" and os.environ.get("NETWORK_CC"):
            go_env = {"CC": os.environ["NETWORK_CC"]}
        build_tsnet(dest / name, {**env, **(go_env or {})})
        args = ["--android-abi", android_abi] if android_abi else []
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


if __name__ == "__main__":
    stage(Path(sys.argv[1]))
