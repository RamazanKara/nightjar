#!/usr/bin/env python3
"""Check an offline Nightjar plugin or render previews with the fixed demo library. See plugins/README.md."""
import argparse
import hashlib
import io
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
PLUGINS = ROOT / "client/plugins"
FORMS = ("phone", "tablet", "desktop", "tv")
MODES = ("night", "day")
PAGES = ("home", "game")
PREVIEWS = tuple(itertools.product(FORMS, MODES, PAGES))
MAX_SHOT = 40 * 1024
STAMP = "plugin.sha256"
ID = re.compile(r"[a-z][a-z0-9-]{0,31}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def object_pairs(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"Repeated JSON key {key!r}")
        result[key] = value
    return result


def cargo(*args, **kwargs):
    # Local batches can reuse the two binaries from a single build. CI always builds from source.
    renderer = args[0] == "test"
    binary = os.environ.get("NIGHTJAR_PLUGIN_RENDERER" if renderer else "NIGHTJAR_PLUGIN_CHECKER")
    if binary and not os.getenv("CI"):
        path = Path(binary)
        require(path.is_absolute() and path.is_file(), f"Expected an absolute binary path, got {binary}")
        command = [path, "plugin_pictures", "--ignored", "--nocapture"] if renderer else [path]
        subprocess.run(command, cwd=ROOT / "client/protocol/desktop-ui", check=True, **kwargs)
        return
    subprocess.run([sys.executable, "tools/dev.py", "cargo", "--client", "--", *args],
                   cwd=ROOT, check=True, **kwargs)


def recipe(folder):
    """No executable input. Read at most one bounded ordinary file."""
    own = folder.name == "own"
    require(ID.fullmatch(folder.name) and not folder.is_symlink() and folder.is_dir(), "Invalid plugin folder")
    allowed = {"shots"} if own else {"shots", "plugin.json"}
    for child in folder.iterdir():
        require(child.name in allowed and not child.is_symlink(), f"Unexpected path {child}")
    if own:
        return b"own"
    path = folder / "plugin.json"
    require(path.is_file() and path.stat().st_size <= 16384, "Missing plugin.json or over 16 KB")
    raw = path.read_bytes()
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=object_pairs)
    import jsonschema
    schema = json.loads((PLUGINS / "schema.json").read_text(encoding="utf-8"))
    error = next(jsonschema.Draft202012Validator(schema).iter_errors(data), None)
    if error:
        raise ValueError(f"{error.json_path}: {error.message}")
    require(data["id"] == folder.name, "Folder and id differ")
    cargo("run", "--locked", "--quiet", "-p", "nightjar-policy", "--example", "plugin_check", input=raw)
    return raw


def webp(png):
    from PIL import Image
    with Image.open(png, formats=["PNG"]) as source:
        image = source.convert("RGB")
    for edge in (960, 800, 640, 480):
        image.thumbnail((edge, edge), Image.Resampling.LANCZOS)
        for quality in (85, 75, 65, 55):
            out = io.BytesIO()
            image.save(out, format="WEBP", quality=quality, method=6)
            if out.tell() <= MAX_SHOT:
                return out.getvalue()
    raise ValueError(f"Unable to fit {png.name} into 40 KB")


def render(folder, out):
    """plugin_pictures uses only the invented game records and artwork in the demo fixtures."""
    from PIL import Image
    env = dict(os.environ, NIGHTJAR_SHOTS=str(out),
               NIGHTJAR_PLUGIN="own" if folder.name == "own" else str(folder / "plugin.json"))
    cargo("test", "--locked", "-p", "nightjar-desktop-ui", "plugin_pictures", "--",
          "--ignored", "--nocapture", env=env)
    for form, mode, page in PREVIEWS:
        for language in ("en", "de", "ja"):
            path = out / f"{form}-{mode}-{language}-{page}.png"
            require(path.is_file(), f"The renderer did not write {path.name}")
            with Image.open(path, formats=["PNG"]) as im:
                im.verify()


def packaged(folder, stamp):
    from PIL import Image
    shots = folder / "shots"
    require(not shots.is_symlink() and shots.is_dir(), "Missing shots directory. Run shots first.")
    expected = {"-".join(key) + ".webp" for key in PREVIEWS} | {STAMP}
    require({p.name for p in shots.iterdir()} == expected, "Missing or unexpected files in shots")
    for path in shots.iterdir():
        require(not path.is_symlink() and path.is_file(), f"Not a regular file: {path.name}")
        require(0 < path.stat().st_size <= MAX_SHOT, f"{path.name} is empty or over 40 KB")
        if path.name == STAMP:
            require(path.read_text(encoding="ascii").strip() == stamp, "Stale pictures. Run shots again.")
        else:
            with Image.open(path, formats=["WEBP"]) as image:
                require(max(image.size) <= 960 and not image.is_animated, f"Invalid picture {path.name}")
                image.load()


def check(folder, update, artifacts):
    raw = recipe(folder)
    stamp = hashlib.sha256(raw).hexdigest()
    dest = folder / "shots"
    if not update:
        packaged(folder, stamp)
    with tempfile.TemporaryDirectory(prefix="nightjar-plugins-", dir=ROOT / "client") as tmp:
        out = Path(tmp)
        render(folder, out)
        if update:
            dest.mkdir(exist_ok=True)
            require(not any(p.is_symlink() or not p.is_file() for p in dest.iterdir()), "Invalid shots entry")
            for form, mode, page in PREVIEWS:
                png = out / f"{form}-{mode}-en-{page}.png"
                (dest / f"{form}-{mode}-{page}.webp").write_bytes(webp(png))
            (dest / STAMP).write_text(stamp + "\n", encoding="ascii", newline="\n")
            packaged(folder, stamp)
        if artifacts:
            target = artifacts / folder.name
            target.mkdir(parents=True, exist_ok=True)
            for path in out.glob("*.png"):
                (target / path.name).write_bytes(path.read_bytes())
    print(f"{folder.name} passed, {len(raw)} bytes, 48 renders, 16 packaged pictures")


def added_folder(base):
    paths = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD"],
                                    cwd=ROOT).decode().split("\0")[:-1]
    require(paths and all(re.fullmatch(r"client/plugins/[a-z][a-z0-9-]{0,31}/.+", p) for p in paths),
            "A plugin submission may only add one plugin folder")
    ids = {p.split("/")[2] for p in paths}
    require(len(ids) == 1, "Submit one plugin per pull request")
    name = ids.pop()
    require(name != "own" and not subprocess.check_output(
        ["git", "ls-tree", base, "--", f"client/plugins/{name}"], cwd=ROOT), "Expected one new folder")
    return name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "shots"])
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("id", nargs="?")
    target.add_argument("--all", action="store_true")
    target.add_argument("--added-since")
    parser.add_argument("--artifacts", type=Path)
    args = parser.parse_args()
    if args.all:
        names = sorted({"own"} | {p.name for p in PLUGINS.iterdir() if p.is_dir()})
    else:
        names = [added_folder(args.added_since) if args.added_since else args.id]
    for name in names:
        require(name and ID.fullmatch(name), "Provide an id")
        if name == "own" and args.command == "shots":
            (PLUGINS / "own").mkdir(exist_ok=True)
        check(PLUGINS / name, args.command == "shots", args.artifacts)


if __name__ == "__main__":
    try:
        main()
    except ModuleNotFoundError as error:
        sys.exit(f"Missing {error.name}. From the repository root run python3 -m pip install -r tools/requirements-plugin.txt")
    except (ValueError, RecursionError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Plugin check failed: {error}")
