"""Create a macOS disk image containing Nightjar.app and an Applications shortcut."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

# macOS may still hold the image it is writing, for Spotlight or a scan, and hdiutil then ends with
# "Resource busy". A little later the same command works.
CREATE_ATTEMPTS = 5
CREATE_PAUSE_SECONDS = 5


def _default_run(cmd: list[str]) -> None:
    subprocess.run(cmd, check=True)


def _create_with_patience(cmd: list[str], run_cmd, sleep) -> None:
    for attempt in range(1, CREATE_ATTEMPTS + 1):
        try:
            return run_cmd(cmd)
        except subprocess.CalledProcessError:
            if attempt == CREATE_ATTEMPTS:
                raise
            print(f"hdiutil create failed, attempt {attempt} of {CREATE_ATTEMPTS}", flush=True)
            sleep(CREATE_PAUSE_SECONDS)


def create_dmg(
    app: Path,
    dmg_path: Path,
    *,
    volume_name: str = "Nightjar",
    readme: Path | None = None,
    run_cmd=_default_run,
    symlink_fn=os.symlink,
    setfile_bin: Path | None = Path("/usr/bin/SetFile"),
    sleep=time.sleep,
) -> Path:
    """Package the app and an Applications symlink into a compressed UDZO disk image."""
    if not app.is_dir() or not (app / "Contents/Info.plist").is_file():
        raise ValueError(f"{app}: expected a valid macOS .app bundle")
    dmg_path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dmg_path.parent, prefix=".nightjar-dmg-") as temp:
        stage = Path(temp) / "stage"
        stage.mkdir()
        # Preserve resource forks, symlinks, and code signatures.
        run_cmd(["ditto", str(app), str(stage / app.name)])
        symlink_fn("/Applications", stage / "Applications")

        if readme is not None:
            shutil.copyfile(readme, stage / readme.name)

        icns = app / "Contents/Resources/Nightjar.icns"
        if icns.is_file():
            shutil.copy2(icns, stage / ".VolumeIcon.icns")
            if setfile_bin is not None and setfile_bin.is_file():
                try:
                    run_cmd([str(setfile_bin), "-a", "C", str(stage)])
                except subprocess.CalledProcessError:
                    pass

        staged_dmg = Path(temp) / dmg_path.name
        _create_with_patience(
            [
                "hdiutil",
                "create",
                "-volname",
                volume_name,
                "-srcfolder",
                str(stage),
                "-ov",
                "-format",
                "UDZO",
                "-imagekey",
                "zlib-level=9",
                str(staged_dmg),
            ],
            run_cmd,
            sleep,
        )
        run_cmd(["hdiutil", "verify", str(staged_dmg)])
        staged_dmg.replace(dmg_path)
    return dmg_path
