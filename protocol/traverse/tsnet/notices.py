"""Write the tsnet binary's Go module inventory and notices to stdout."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def go(*args):
    return subprocess.check_output(
        ["go", *args], cwd=Path(__file__).parent, encoding="utf-8"
    ).strip()


def inventory(binary):
    info = json.loads(go("version", "-m", "-json", binary.resolve()))
    settings = {s["Key"]: s["Value"] for s in info["Settings"]}
    for key in ("GOOS", "GOARCH", "CGO_ENABLED", "GOARM"):
        if key in settings:
            os.environ[key] = settings[key]
    root = Path(go("env", "GOROOT"))
    if info["GoVersion"] != go("env", "GOVERSION"):
        raise SystemExit("Use the toolchain that built the tsnet binary")

    # Include nested licenses between each imported package and its module
    # root, including vendored packages under the Go runtime source tree.
    deps = {d["Path"]: d for d in info["Deps"]}
    notices = {}
    fmt = "{{.Dir}}|{{with .Module}}{{.Path}}|{{.Version}}|{{.Dir}}{{end}}"
    packages = go("list", "-deps", "-tags", settings["-tags"], "-f", fmt, ".")
    for row in packages.splitlines():
        directory, _, module = row.partition("|")
        if module:
            name, version, base = module.split("|")
            if name == info["Main"]["Path"]:
                continue
            if name not in deps or deps[name]["Version"] != version:
                raise SystemExit(f"Module mismatch for {name} {version}")
            base = Path(base) if base else Path(__file__).resolve().parent / "vendor" / name
        else:
            name, base = info["GoVersion"], root
        folder = Path(directory)
        while True:
            label = (Path(name) / folder.relative_to(base)).as_posix()
            if label in notices:
                break
            notices[label] = sorted(
                p for p in folder.iterdir()
                if p.is_file() and p.suffix != ".go" and p.name.upper().startswith(
                    ("LICENSE", "LICENCE", "COPYING", "NOTICE", "PATENTS", "COPYRIGHT")
                )
            )
            if folder == base:
                break
            folder = folder.parent

    for name in [info["GoVersion"], *deps]:
        if not notices.get(name):
            raise SystemExit(f"Missing notices for {name}")
    print(binary.name, "SHA256", hashlib.sha256(binary.read_bytes()).hexdigest())
    print(info["GoVersion"], settings["GOOS"], settings["GOARCH"])
    print("Build tags", settings["-tags"])
    for dep in deps.values():
        print(dep["Path"], dep["Version"], dep.get("Sum") or "(vendored)")
    for label, files in sorted(notices.items()):
        for path in files:
            print(f"\n--- {label}/{path.name} ---\n")
            print(path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    inventory(Path(sys.argv[1]))
