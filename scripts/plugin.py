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
# Leave room for the stamp within 245,000 bytes per folder.
TARGET_SHOT = 15_300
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


def check_fields(data):
    """Report the exact paths for constraints JSON Schema cannot express across fields."""
    require(data.get("needs", 1) <= 1, "needs: this Nightjar supports parts 1")
    ids = set()
    for i, palette in enumerate(data["palettes"]):
        name = palette["id"]
        require(name not in ids, f"palettes[{i}].id: {name!r} is used twice. Pick a unique id.")
        ids.add(name)
    for lang, labels in data.get("texts", {}).items():
        for key in labels.get("palettes", {}):
            require(key in ids, f"texts.{lang}.palettes.{key}: choose one of {', '.join(sorted(ids))}")

    def visit(value, field):
        if isinstance(value, dict):
            for key, child in value.items():
                visit(child, f"{field}.{key}")
        elif isinstance(value, list):
            for i, child in enumerate(value):
                visit(child, f"{field}[{i}]")
        elif isinstance(value, str):
            require(value.strip() and "www." not in value.lower()
                    and not re.search(r"[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]", value),
                    f"{field}: use visible text without links or control characters")
        elif isinstance(value, float) and not field.endswith(".focus.grow"):
            raise ValueError(f"{field}: write a whole number without a decimal point")
    visit(data, "$")


def recipe(folder, previous_version=0):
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
        detail = error.message
        if error.validator == "oneOf" and error.json_path.endswith(".control"):
            detail = 'use a whole number from 0 to 26 or "round"'
        elif error.validator == "pattern":
            detail = error.schema.get("description", "use plain text without paths, markup or control characters")
        raise ValueError(f"{error.json_path}: {detail}")
    require(data["id"] == folder.name, f"id: use the folder name {folder.name!r}")
    check_fields(data)
    require(data["version"] > previous_version, f"version: increase it above {previous_version} for this update")
    cargo("run", "--locked", "--quiet", "-p", "nightjar-policy", "--example", "plugin_check", input=raw)
    return raw


def webp(png):
    from PIL import Image
    with Image.open(png, formats=["PNG"]) as source:
        image = source.convert("RGB")
    for edge in (640, 560, 480, 400, 320):
        image.thumbnail((edge, edge), Image.Resampling.LANCZOS)
        for quality in (85, 75, 65, 55):
            out = io.BytesIO()
            image.save(out, format="WEBP", quality=quality, method=6)
            if out.tell() <= TARGET_SHOT:
                return out.getvalue()
    raise ValueError(f"Unable to fit {png.name} into {TARGET_SHOT} bytes")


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


def write_shots(dest, out, stamp):
    dest.mkdir(parents=True, exist_ok=True)
    expected = {"-".join(key) + ".webp" for key in PREVIEWS} | {STAMP}
    for path in dest.iterdir():
        require(path.name in expected and not path.is_symlink() and path.is_file(), f"Unexpected path {path}")
    for form, mode, page in PREVIEWS:
        png = out / f"{form}-{mode}-en-{page}.png"
        (dest / f"{form}-{mode}-{page}.webp").write_bytes(webp(png))
    (dest / STAMP).write_text(stamp + "\n", encoding="ascii", newline="\n")


def check(folder, update, artifacts, previous_version=0):
    raw = recipe(folder, previous_version)
    with tempfile.TemporaryDirectory(prefix="nightjar-plugins-", dir=ROOT / "client") as tmp:
        out = Path(tmp)
        render(folder, out)
        if artifacts:
            target = artifacts / folder.name
            target.mkdir(parents=True, exist_ok=True)
            for path in out.glob("*.png"):
                (target / path.name).write_bytes(path.read_bytes())
        if update:
            stamp = hashlib.sha256(raw.replace(b"\r\n", b"\n")).hexdigest()
            write_shots(folder / "shots", out, stamp)
    print(f"{folder.name} passed, {len(raw)} bytes, 48 renders" + (", 16 packaged pictures" if update else ""))


def submission(base):
    diff = subprocess.check_output(
        ["git", "diff", "--no-renames", "--name-status", "-z", base, "HEAD"], cwd=ROOT
    ).decode().split("\0")[:-1]
    require(len(diff) == 2, "Submit only one plugin.json file. Nightjar makes the pictures for you.")
    status, path = diff
    match = re.fullmatch(r"client/plugins/([a-z][a-z0-9-]{0,31})/plugin\.json", path)
    require(match, "Submit only plugin.json. Nightjar makes the pictures for you.")
    require(status in ("A", "M"), "Keep the original folder and its plugin.json")
    name = match[1]
    require(name not in {"own", "nightjar"}, "id: own and nightjar are reserved")
    if status == "A":
        return name, 0
    original = subprocess.check_output(["git", "show", f"{base}:{path}"], cwd=ROOT)
    return name, json.loads(original)["version"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "shots"])
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("id", nargs="?")
    target.add_argument("--all", action="store_true")
    target.add_argument("--added-since")
    parser.add_argument("--artifacts", type=Path)
    args = parser.parse_args()
    previous_version = 0
    if args.all:
        names = sorted({"own"} | {p.name for p in PLUGINS.iterdir() if p.is_dir()})
    elif args.added_since:
        name, previous_version = submission(args.added_since)
        names = [name]
    else:
        names = [args.id]
    for name in names:
        require(name and ID.fullmatch(name), "Provide an id")
        if name == "own":
            (PLUGINS / "own").mkdir(exist_ok=True)
        check(PLUGINS / name, args.command == "shots", args.artifacts, previous_version)


if __name__ == "__main__":
    try:
        main()
    except ModuleNotFoundError as error:
        sys.exit(f"Missing {error.name}. From the repository root run python3 -m pip install -r tools/requirements-plugin.txt")
    except subprocess.CalledProcessError:
        sys.exit("Plugin check failed. See the field or build error above.")
    except (ValueError, RecursionError, OSError) as error:
        sys.exit(f"Plugin check failed: {error}")
