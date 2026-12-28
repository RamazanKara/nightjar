#!/usr/bin/env python3
"""Rebuild the decoder loss-evidence clips and their checksums.

The portable clips are encoded with the same encoder libraries Nightjar's host uses:
  * x264/x265: the host's software encoder (libx264/libx265) on any PC;
  * AMF: a real AMF encoder when available (FFmpeg h264_amf/hevc_amf on an AMD PC).

Run from the repository root:
    python3 client/protocol/desktop-media/tests/fixtures/evidence/generate.py --write
"""
import argparse
import json
import pathlib
import struct
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
PRIME = 0x100000001B3
OFFSET = 0xCBF29CE484222325
MASK = (1 << 64) - 1
SOURCE = "testsrc2=size=256x144:rate=60"


def fnv(data: bytes) -> int:
    h = OFFSET
    for b in data:
        h = ((h ^ b) * PRIME) & MASK
    return h


def mix(h: int, value: int) -> int:
    for b in struct.pack("<Q", value):
        h = ((h ^ b) * PRIME) & MASK
    return h


def checksum(width: int, height: int, frames: list[bytes]) -> int:
    h = OFFSET
    h = mix(h, width)
    h = mix(h, height)
    h = mix(h, len(frames))
    for picture in sorted(fnv(f) for f in frames):
        h = mix(h, picture)
    return h


def run(command: list[str], **kwargs):
    print("+", " ".join(command), file=sys.stderr)
    subprocess.run(command, check=True, **kwargs)


def make_x264(out: pathlib.Path):
    run([
        "ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", SOURCE,
        "-frames:v", "60", "-c:v", "libx264", "-pix_fmt", "yuv420p",
        "-preset", "veryfast", "-bf", "0", "-refs", "3", "-g", "20",
        "-keyint_min", "20", "-sc_threshold", "0",
        "-x264-params", "repeat-headers=1:aud=1",
        "-movflags", "+faststart", str(out),
    ])


def make_h264_slices(out: pathlib.Path):
    run([
        "ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", SOURCE,
        "-frames:v", "60", "-c:v", "libx264", "-pix_fmt", "yuv420p",
        "-preset", "veryfast", "-bf", "0", "-refs", "3", "-g", "20",
        "-keyint_min", "20", "-sc_threshold", "0",
        "-x264-params", "repeat-headers=1:aud=1:slices=4",
        "-movflags", "+faststart", str(out),
    ])


def make_x265(out: pathlib.Path):
    run([
        "ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", SOURCE,
        "-frames:v", "60", "-c:v", "libx265", "-pix_fmt", "yuv420p",
        "-preset", "veryfast", "-bf", "0", "-refs", "3",
        "-x265-params", "open-gop=0:keyint=20:min-keyint=20:scenecut=0:repeat-headers=1:aud=1:info=0",
        "-tag:v", "hvc1", "-movflags", "+faststart", str(out),
    ])


def make_amf(codec: str, out: pathlib.Path):
    # AMD AMF through FFmpeg, where the AMF runtime is present (Windows AMD hosts).
    run([
        "ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", SOURCE,
        "-frames:v", "60", "-c:v", f"{codec}_amf", "-rc", "cqp", "-qp_i", "28",
        "-qp_p", "30", "-g", "20", "-bf", "0",
        *(["-tag:v", "hvc1"] if codec == "hevc" else []),
        "-movflags", "+faststart", str(out),
    ])


def probe(path: pathlib.Path) -> tuple[int, int]:
    out = subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=width,height",
        "-of", "json", str(path),
    ])
    stream = json.loads(out)["streams"][0]
    return int(stream["width"]), int(stream["height"])


def file_checksum(path: pathlib.Path) -> tuple[int, int, int, int]:
    width, height = probe(path)
    # Nightjar's software decoder runs one slice thread; FFmpeg's default frame threading can
    # reorder or race on a hardware encoder's stream, so match it explicitly.
    raw = subprocess.check_output([
        "ffmpeg", "-xerror", "-v", "error", "-threads", "1", "-i", str(path), "-map", "0:v:0",
        "-f", "rawvideo", "-pix_fmt", "nv12", "-",
    ])
    size = width * height * 3 // 2
    assert len(raw) % size == 0, (path, len(raw), size)
    pictures = [raw[i : i + size] for i in range(0, len(raw), size)]
    return width, height, len(pictures), checksum(width, height, pictures)


SOURCES = {
    **{
        f"{codec}-host-{variant}.mp4": (
            f"Rubylight AMF {codec} {variant}, RX 7900 XT, 256x144@120, 750 kbps, two forced LTR repairs"
        )
        for codec in ("h264", "hevc")
        for variant in ("full", "wire")
    },
    "h264-x264.mp4": "libx264 (host software encoder library), 256x144@60, 3 IDRs, 3 refs, no B-frames",
    "h264-slices.mp4": "libx264 (host software encoder library), 256x144@60, 3 IDRs, 4 slices per picture",
    "hevc-x265.mp4": "libx265 (host software encoder library), 256x144@60, 3 IDRs, 3 refs, no B-frames",
    "h264-amf.mp4": "AMD AMF encoder (FFmpeg h264_amf on Radeon RX 7900 XT), 256x144@60, 3 IDRs, CQP",
    "hevc-amf.mp4": "AMD AMF encoder (FFmpeg hevc_amf on Radeon RX 7900 XT), 256x144@60, 3 IDRs, CQP",
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true", help="rewrite the clips and checksums.json")
    parser.add_argument("--amf", action="store_true", help="also encode h264-amf/hevc-amf when available")
    args = parser.parse_args()
    outputs = {}
    if args.write:
        make_x264(HERE / "h264-x264.mp4")
        make_x265(HERE / "hevc-x265.mp4")
        make_h264_slices(HERE / "h264-slices.mp4")
        if args.amf:
            make_amf("h264", HERE / "h264-amf.mp4")
            make_amf("hevc", HERE / "hevc-amf.mp4")
    for name in sorted(SOURCES):
        width, height, frames, sum_value = file_checksum(HERE / name)
        outputs[name] = {
            "width": width,
            "height": height,
            "frames": frames,
            "checksum": f"0x{sum_value:016x}",
            "source": SOURCES[name],
        }
    text = json.dumps(outputs, indent=2, sort_keys=True) + "\n"
    if args.write:
        (HERE / "checksums.json").write_text(text)
    else:
        expected = json.loads((HERE / "checksums.json").read_text())
        if expected != outputs:
            print("checksums differ:\n" + text, file=sys.stderr)
            sys.exit(1)
    print(text, end="")


if __name__ == "__main__":
    main()
