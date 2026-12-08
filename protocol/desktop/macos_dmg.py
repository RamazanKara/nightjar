"""Create a macOS disk image containing Nightjar.app and an Applications shortcut."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def _default_run(cmd: list[str]) -> None:
    subprocess.run(cmd, check=True)


def create_dmg(
    app: Path,
    dmg_path: Path,
    *,
    volume_name: str = "Nightjar",
    run_cmd=_default_run,
    symlink_fn=os.symlink,
    setfile_bin: Path | None = Path("/usr/bin/SetFile"),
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

        icns = app / "Contents/Resources/Nightjar.icns"
        if icns.is_file():
            shutil.copy2(icns, stage / ".VolumeIcon.icns")
            if setfile_bin is not None and setfile_bin.is_file():
                try:
                    run_cmd([str(setfile_bin), "-a", "C", str(stage)])
                except subprocess.CalledProcessError:
                    pass

        staged_dmg = Path(temp) / dmg_path.name
        run_cmd(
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
            ]
        )
        run_cmd(["hdiutil", "verify", str(staged_dmg)])
        staged_dmg.replace(dmg_path)
    return dmg_path
