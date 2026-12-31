#!/usr/bin/env python3
"""Draws every icon of Nightjar from one file, the folded bird in the app's own header (site/assets/nightjar.svg).

    python scripts/make_icons.py [--check]

Android: the adaptive icon's bird, its one-colour version for themed icons, the round icon of older launchers and the
TV banner. Google Play: the icon and the TV banner. Windows: nightjar.ico and the installer's side panel. Linux and
Flatpak: icons/<size>.png, which Decky and the Steam shortcut use too. macOS: icons/macos, which package-macos.py packs
into Nightjar.icns. iPhone, iPad and Apple TV: icons/ios. webOS: icon, large icon and splash, and in root/ the icons of
Nightjar Root, which stand beside the other app's in the TV's list. site/assets: the launcher icon the Flatpak
repository shows.

The results are committed: run it after the bird or the ground's colour has changed. --check compares the drawings
Android reads as XML and writes nothing. Needs Pillow.
"""
import argparse
import io
import json
import math
import re
import sys
from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

from gen_design_tokens import mark_faces

ROOT = Path(__file__).resolve().parent.parent
RES = ROOT / 'app/src/main/res'
PLAY = ROOT / 'fastlane/metadata/android/en-US/images'
DESKTOP = ROOT / 'protocol/desktop/packaging/icons'
WEBOS = ROOT / 'protocol/webos/package'
SITE = ROOT / 'site/assets'
FONT = ROOT / 'protocol/desktop/assets/Figtree-600.ttf'
TOKENS = json.loads((ROOT / 'design/tokens.json').read_text(encoding='utf-8'))
# The app's own canvas, which the website's home screen icons stand on as well.
GROUND = TOKENS['color.canvas']
INK = TOKENS['color.label']

PNG_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
ICO_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
MACOS_SIZES = (16, 32, 64, 128, 256, 512, 1024)
IOS_SIZES = (120, 152, 167, 180, 1024)
MIPMAPS = {'mdpi': 48, 'hdpi': 72, 'xhdpi': 96, 'xxhdpi': 144, 'xxxhdpi': 192}

FACES = [(fill, [tuple(map(int, pair)) for pair in re.findall(r'(\d+) (\d+)', shape)]) for fill, shape in mark_faces()]
OUTLINE = FACES[0][1]
# The drawing is 62 units wide and centred on its 64-unit square. In a round mask it turns around a point nearer to
# its body, or the long wing would push the body off the middle.
WIDTH, MIDDLE, PIVOT = 62, (32, 32), (29, 31)
REACH = max(math.dist(PIVOT, point) for point in OUTLINE)
# Android shows a circle of 72 of the 108 units at least and promises the inner 66. The wing tips stay inside those.
ADAPTIVE = 31.5 / REACH


# ------------------------------------------------------------------------------------------------------------ drawing

def draw(size, shapes):
    """The shapes on a clear canvas: `shapes(pen, scale)` draws at `scale` times the size, for smooth edges."""
    width, height = size
    scale = 8 if height <= 256 else 4
    canvas = Image.new('RGBA', (width * scale, height * scale), (0, 0, 0, 0))
    shapes(ImageDraw.Draw(canvas), scale)
    # Averaged with the colour weighted by its alpha, so that no edge turns dark.
    return canvas.convert('RGBa').resize(size, Image.Resampling.BOX).convert('RGBA')


def bird(pen, at, unit, middle=MIDDLE):
    """The bird with `middle` of its drawing at `at`, one of its units `unit` pixels long."""
    for fill, points in FACES:
        pen.polygon([(at[0] + (x - middle[0]) * unit, at[1] + (y - middle[1]) * unit) for x, y in points], fill=fill)


def share(size):
    """How much of a square the bird's width takes: more where there are few pixels to show it with."""
    return 0.88 if size <= 24 else 0.82 if size <= 32 else 0.74


def root_badge(pen, side):
    """A `#`, the sign of a shell that runs as root, on a dot in the lower right corner."""
    centre, radius = side * 0.79, side * 0.17
    pen.ellipse([centre - radius * 1.2] * 2 + [centre + radius * 1.2] * 2, fill=GROUND)
    pen.ellipse([centre - radius] * 2 + [centre + radius] * 2, fill=INK)
    reach, apart, thick = radius * 0.58, radius * 0.24, radius * 0.1
    for bar in (-apart, apart):
        pen.rectangle((centre + bar - thick, centre - reach, centre + bar + thick, centre + reach), fill=GROUND)
        pen.rectangle((centre - reach, centre + bar - thick, centre + reach, centre + bar + thick), fill=GROUND)


def tile(size, corner=0.2, root=False):
    """The bird on a filled square whose corners are rounded by `corner` of the side."""
    def shapes(pen, scale):
        side = size * scale
        if corner:
            pen.rounded_rectangle((0, 0, side - 1, side - 1), radius=side * corner, fill=GROUND)
        else:
            pen.rectangle((0, 0, side, side), fill=GROUND)
        bird(pen, (side / 2, side / 2), side * share(size) / WIDTH)
        if root:
            root_badge(pen, side)
    return draw((size, size), shapes)


def round_icon(size):
    """What launchers without adaptive icons show: a circle of 100 of the 108 units."""
    def shapes(pen, scale):
        side = size * scale
        edge = side * 4 / 108
        pen.ellipse((edge, edge, side - edge - 1, side - edge - 1), fill=GROUND)
        bird(pen, (side / 2, side / 2), side * 50 / 108 * 0.875 / REACH, PIVOT)
    return draw((size, size), shapes)


def on_ground(size, width):
    """The bird alone in the middle of a picture."""
    def shapes(pen, scale):
        pen.rectangle((0, 0, size[0] * scale, size[1] * scale), fill=GROUND)
        bird(pen, (size[0] * scale / 2, size[1] * scale / 2), width * scale / WIDTH)
    return draw(size, shapes)


def banner(size):
    """The bird and the name side by side, together in the middle: a TV launcher's tile."""
    def shapes(pen, scale):
        width, height = size[0] * scale, size[1] * scale
        pen.rectangle((0, 0, width, height), fill=GROUND)
        font = ImageFont.truetype(str(FONT), round(height * 0.27))
        left, top, right, bottom = pen.textbbox((0, 0), 'Nightjar', font=font, anchor='ls')
        mark, gap = height * 0.38, height * 0.09
        start = (width - mark - gap - (right - left)) / 2
        bird(pen, (start + mark / 2, height / 2), mark / WIDTH)
        # The capital's middle, not the middle of its tails, stands on the bird's.
        capital = pen.textbbox((0, 0), 'N', font=font, anchor='ls')[1]
        pen.text((start + mark + gap - left, height / 2 - capital / 2), 'Nightjar', font=font, fill=INK, anchor='ls')
    return draw(size, shapes)


# -------------------------------------------------------------------------------------------------------------- macOS

@lru_cache
def squircle(size, exponent=5.0):
    """The Mac's rounded square, a superellipse."""
    def shapes(pen, scale):
        half = size * scale / 2
        points = []
        for step in range(1440):
            turn = math.tau * step / 1440
            x, y = math.cos(turn), math.sin(turn)
            points.append((half + half * math.copysign(abs(x) ** (2 / exponent), x),
                           half + half * math.copysign(abs(y) ** (2 / exponent), y)))
        pen.polygon(points, fill='#FFF')
    return draw((size, size), shapes).getchannel('A')


def macos_icon(size):
    """Apple's icon grid: a body of 824 on a canvas of 1024 with a soft shadow."""
    side, body, pad = 1024, 824, 100
    canvas = Image.new('RGBA', (side, side), (0, 0, 0, 0))
    mask = squircle(body)
    shadow = Image.new('L', (side, side), 0)
    shadow.paste(mask, (pad, pad + 12))
    canvas.putalpha(shadow.filter(ImageFilter.GaussianBlur(14)).point(lambda alpha: round(alpha * 0.30)))

    def shapes(pen, scale):
        pen.rectangle((0, 0, body * scale, body * scale), fill=GROUND)
        bird(pen, (body * scale / 2, body * scale / 2), body * scale * share(size) / WIDTH)
    icon = draw((body, body), shapes)
    # A light line of one pixel inside the edge keeps the dark icon apart from a dark Dock.
    inner = Image.new('L', (body, body), 0)
    inner.paste(squircle(body - 2), (1, 1))
    rim = Image.new('RGBA', (body, body), '#FFF')
    rim.putalpha(ImageChops.subtract(mask, inner).point(lambda alpha: alpha * 28 // 255))
    icon.alpha_composite(rim)
    icon.putalpha(mask)
    canvas.alpha_composite(icon, (pad, pad))
    return canvas if size == side else canvas.resize((size, size), Image.Resampling.LANCZOS)


# ------------------------------------------------------------------------------------------------------------ Android

def number(value):
    return f'{value:.4f}'.rstrip('0').rstrip('.')


def vector(paths):
    return '\n'.join([
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"',
        '    android:width="108dp" android:height="108dp"',
        '    android:viewportWidth="108" android:viewportHeight="108">',
        '    <!-- Generated from site/assets/nightjar.svg by scripts/make_icons.py. -->',
        *paths, '</vector>', ''])


def group(unit, paths):
    """The bird's 64 units in the middle of the icon's 108."""
    x, y = (number(54 - middle * unit) for middle in PIVOT)
    return [f'    <group android:scaleX="{number(unit)}" android:scaleY="{number(unit)}" '
            f'android:translateX="{x}" android:translateY="{y}">', *paths, '    </group>']


def outline(points):
    return 'M' + ' '.join(f'{x} {y}' for x, y in points) + 'Z'


def coloured_faces():
    return [f'        <path android:fillColor="{fill}" android:pathData="{outline(points)}" />' for fill, points in FACES]


def light(fill):
    red, green, blue = bytes.fromhex(fill[1:])
    return (0.299 * red + 0.587 * green + 0.114 * blue) / 255


def inside(point, triangle):
    turns = [(b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0])
             for a, b in zip(triangle, triangle[1:] + triangle[:1])]
    return all(turn >= 0 for turn in turns) or all(turn <= 0 for turn in turns)


def without_later(index):
    """A face without the part a later one covers: that one shares an edge with it and has its tip inside it."""
    points = list(FACES[index][1])
    for _, later in FACES[index + 1:]:
        shared = [point for point in later if point in points]
        tips = [point for point in later if point not in points]
        if len(shared) == 2 and len(tips) == 1 and inside(tips[0], FACES[index][1]):
            at = sorted(points.index(point) for point in shared)
            points.insert(at[1] if at[1] - at[0] == 1 else at[1] + 1, tips[0])
    return points


def one_colour_faces():
    """Themed icons keep only how solid a pixel is. The whole bird is a tone, the lighter faces add to it: the folds
    stay, without gaps between them."""
    tones = [light(fill) for fill, _ in FACES[1:]]
    low, high = min(tones), max(tones)
    base = 0.62
    paths = [f'        <path android:fillColor="#FFFFFF" android:fillAlpha="{base}" '
             f'android:pathData="{outline(OUTLINE)}" />']
    for index, tone in enumerate(tones, 1):
        solid = base + (1 - base) * (tone - low) / (high - low)
        added = (solid - base) / (1 - base)
        if added >= 0.02:
            paths.append(f'        <path android:fillColor="#FFFFFF" android:fillAlpha="{number(round(added, 2))}" '
                         f'android:pathData="{outline(without_later(index))}" />')
    return paths


def android_drawings():
    circle = (f'    <path android:fillColor="{GROUND}" '
              'android:pathData="M54,4 A50,50 0 1,1 54,104 A50,50 0 1,1 54,4 Z" />')
    return {
        RES / 'drawable/ic_nightjar_foreground.xml': vector(group(ADAPTIVE, coloured_faces())),
        RES / 'drawable/ic_nightjar_monochrome.xml': vector(group(ADAPTIVE, one_colour_faces())),
        RES / 'mipmap-anydpi/ic_launcher.xml': vector([circle, *group(50 * 0.875 / REACH, coloured_faces())]),
    }


# ------------------------------------------------------------------------------------------------------------- output

def pictures():
    """Every picture and the file it goes to. Those that must not have see-through parts come without alpha."""
    for name, size in MIPMAPS.items():
        yield RES / f'mipmap-{name}/ic_launcher.png', round_icon(size)
    yield RES / 'drawable-xhdpi/atv_banner.png', banner((320, 180)).convert('RGB')
    yield PLAY / 'icon.png', tile(512, corner=0).convert('RGB')
    yield PLAY / 'tvBanner.png', banner((1280, 720)).convert('RGB')
    for size in PNG_SIZES:
        yield DESKTOP / f'{size}.png', tile(size)
    # Twice Inno Setup's side panel of 164 x 314, which stays sharp at 200 %.
    yield DESKTOP / 'wizard.png', on_ground((328, 628), 208).convert('RGB')
    for size in MACOS_SIZES:
        yield DESKTOP / f'macos/{size}.png', macos_icon(size)
    for size in IOS_SIZES:
        yield DESKTOP / f'ios/{size}.png', tile(size, corner=0).convert('RGB')
    yield WEBOS / 'icon.png', tile(80)
    yield WEBOS / 'icon_large.png', tile(130)
    yield WEBOS / 'root/icon.png', tile(80, root=True)
    yield WEBOS / 'root/icon_large.png', tile(130, root=True)
    yield WEBOS / 'splash.png', on_ground((1920, 1080), 300).convert('RGB')
    yield SITE / 'launcher.png', tile(192)


def windows_icon():
    """Each size drawn for itself: Windows takes the nearest one and must not have to shrink it."""
    images = [tile(size) for size in reversed(ICO_SIZES)]
    data = io.BytesIO()
    images[0].save(data, 'ICO', sizes=[image.size for image in images], append_images=images[1:])
    return data.getvalue()


def main():
    options = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    options.add_argument('--check', action='store_true', help='only compare the drawings Android reads as XML')
    drawings = android_drawings()
    if options.parse_args().check:
        stale = [path for path, text in drawings.items() if path.read_text(encoding='utf-8') != text]
        for path in stale:
            print(f'{path.relative_to(ROOT)} is out of date: run scripts/make_icons.py', file=sys.stderr)
        return 1 if stale else 0
    for path, text in drawings.items():
        path.write_text(text, encoding='utf-8', newline='\n')
    for path, picture in pictures():
        picture.save(path, optimize=True)
        print(f'{path.relative_to(ROOT)}  {picture.width}x{picture.height}  {path.stat().st_size / 1000:.1f} KB')
    (DESKTOP / 'nightjar.ico').write_bytes(windows_icon())
    return 0


if __name__ == '__main__':
    sys.exit(main())
