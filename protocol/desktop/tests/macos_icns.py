"""Check that every picture in Nightjar.icns still shows its artwork, with macOS's own decoder."""
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

PNG = b"\x89PNG\r\n\x1a\n"
# The 16 and 32 pixel entries for standard displays. macOS reads run-length encoded colours here.
RUN_LENGTH_ENCODED = frozenset({"icp4", "icp5", "ic04", "ic05"})
# What iconutil calls each picture, and its width in pixels.
PICTURES = {
    "icon_16x16": 16,
    "icon_16x16@2x": 32,
    "icon_32x32": 32,
    "icon_32x32@2x": 64,
    "icon_128x128": 128,
    "icon_128x128@2x": 256,
    "icon_256x256": 256,
    "icon_256x256@2x": 512,
    "icon_512x512": 512,
    "icon_512x512@2x": 1024,
}
# iconutil stores the small pictures faithfully but brightens their translucent edge as it extracts
# them: 1.3 of 255 on average at 16 pixels. PNG data read as colours is off by 45 and more.
COLOUR_TOLERANCE = 4
ALPHA_TOLERANCE = 2


def entries(data):
    """The (tag, body) pairs of an icns file."""
    if len(data) < 8 or data[:4] != b"icns" or struct.unpack(">I", data[4:8])[0] != len(data):
        raise ValueError("not a whole icns file")
    found, offset = [], 8
    while offset < len(data):
        tag, length = struct.unpack(">4sI", data[offset:offset + 8].ljust(8, b"\0"))
        if length < 8 or offset + length > len(data):
            raise ValueError("not a whole icns file")
        found.append((tag.decode("latin-1"), data[offset + 8:offset + length]))
        offset += length
    return found


def read_png(path):
    """(width, height, RGBA bytes) of an 8-bit RGBA PNG, which the artwork and iconutil's pictures are."""
    data = path.read_bytes()
    if not data.startswith(PNG):
        raise ValueError(f"{path.name} is not a PNG")
    offset, packed, header = len(PNG), b"", None
    while offset < len(data):
        length, kind = struct.unpack(">I4s", data[offset:offset + 8])
        body = data[offset + 8:offset + 8 + length]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            packed += body
        offset += length + 12
    if header is None or header[2:] != (8, 6, 0, 0, 0):
        raise ValueError(f"{path.name} is not a plain 8-bit RGBA PNG")
    width, height = header[:2]
    stride, raw = width * 4, zlib.decompress(packed)
    pixels, above = bytearray(), bytearray(stride)
    if len(raw) != height * (stride + 1):
        raise ValueError(f"{path.name} has an invalid pixel count")
    for start in range(0, len(raw), stride + 1):
        if raw[start] > 4:
            raise ValueError(f"{path.name} has an invalid row filter")
        row = bytearray(raw[start + 1:start + 1 + stride])
        unfilter(raw[start], row, above)
        pixels += row
        above = row
    return width, height, bytes(pixels)


def unfilter(kind, row, above):
    """Undoes a PNG row filter in place, for four bytes per pixel."""
    for i in range(len(row) if kind else 0):
        left, corner = (row[i - 4], above[i - 4]) if i >= 4 else (0, 0)
        up = above[i]
        if kind == 1:
            guess = left
        elif kind == 2:
            guess = up
        elif kind == 3:
            guess = (left + up) // 2
        else:
            # Paeth: whichever neighbour is nearest to left + up - corner.
            guess = min((left, up, corner), key=lambda near: abs(left + up - corner - near))
        row[i] = (row[i] + guess) & 255


def compare(name, picture, artwork):
    """Fails unless `picture` looks like `artwork`: both (width, height, RGBA bytes)."""
    if picture[:2] != artwork[:2]:
        raise ValueError(f"{name}: size {picture[0]}x{picture[1]}, not {artwork[0]}x{artwork[1]}")
    got, want = picture[2], artwork[2]
    alpha = max(abs(a - b) for a, b in zip(got[3::4], want[3::4]))
    if alpha > ALPHA_TOLERANCE:
        raise ValueError(f"{name}: transparency is off by up to {alpha} of 255")
    # Weighed by alpha, as the colour of a clear pixel shows nowhere.
    total = sum(abs(a * got_alpha - b * want_alpha)
                for channel in range(3)
                for a, got_alpha, b, want_alpha in zip(got[channel::4], got[3::4], want[channel::4], want[3::4]))
    colour = total / 255 / (len(want) // 4 * 3)
    if colour > COLOUR_TOLERANCE:
        raise ValueError(f"{name}: colour is off by {colour:.1f} of 255 on average")


def check_icns(icns, artwork):
    """Fails unless `icns` has every standard and Retina picture and each decodes to its artwork."""
    # Looked for by itself, as some readers forgive it: NSImage opens such a file without a flaw,
    # while the icon macOS draws for the app is noise.
    chunks = entries(icns.read_bytes())
    wrong = [tag for tag, body in chunks if tag in RUN_LENGTH_ENCODED and body.startswith(PNG)]
    if wrong:
        raise ValueError(f"{icns.name}: macOS shows the PNG data in {', '.join(wrong)} as coloured noise")
    if not any(tag == "ic10" for tag, _ in chunks):
        raise ValueError(f"{icns.name}: missing icon_512x512@2x (ic10)")
    with tempfile.TemporaryDirectory(prefix="Nightjar icon ") as folder:
        iconset = Path(folder) / "Nightjar.iconset"
        subprocess.run(["iconutil", "--convert", "iconset", "--output", str(iconset), str(icns)], check=True)
        found = {path.stem for path in iconset.glob("*.png")}
        if found != PICTURES.keys():
            raise ValueError(f"{icns.name}: missing {sorted(PICTURES.keys() - found)}, "
                             f"unexpected {sorted(found - PICTURES.keys())}")
        originals = {size: read_png(artwork / f"{size}.png") for size in set(PICTURES.values())}
        for name, size in PICTURES.items():
            if originals[size][:2] != (size, size):
                raise ValueError(f"{size}.png must be {size}x{size}")
            compare(f"{icns.name} {name}", read_png(iconset / f"{name}.png"), originals[size])
