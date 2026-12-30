#!/usr/bin/env python3
"""Build the four OFL faces from a local google/fonts checkout at the revision below.

Run with Python, fonttools and the path to the checkout's ofl directory. The input
filenames and hashes pin the originals. No fonts are downloaded at build time.
"""
from hashlib import sha256
from pathlib import Path
import sys

from fontTools import subset
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'app/src/main/res/font'
# https://github.com/google/fonts/tree/d50d12f162efc7bde4ce60f64b03949c56c9f317/ofl
FACES = {
    'serif': ('sourceserif4/SourceSerif4[opsz,wght].ttf',
              '97b2d4da6e3cb494b5a1e66ae176914d852ccabef49e0c02c0df25f3e39aca0b'),
    'rounded': ('nunito/Nunito[wght].ttf',
                'bb55a5ca5c2042335b3991af27c4d0705d0ef41cac6164ac737fd8f2a1e85207'),
    'mono': ('jetbrainsmono/JetBrainsMono[wght].ttf',
             '48715a42ec242c21e9f02692891e147d022299a52e48d5e413e1a942193ffeda'),
    'pixel': ('pixelifysans/PixelifySans[wght].ttf',
              '9ba86cd010a4de309d263ceff8e8044092c9db7efda869620cb9ff1c4389e8a5'),
}
CHARS = set(range(32, 127)) | set(range(160, 256)) | set(map(ord, 'ŒœŸẞ–—‘’“”„•… ›‹→−≤▴▾€™'))
# Original small symbols for the faces that lack them. Units are thousandths of an em.
SYMBOLS = {
    0x202F: (200, []),
    0x2192: (750, [(60, 300), (530, 300), (380, 450), (430, 500), (670, 265),
                  (430, 30), (380, 80), (530, 230), (60, 230)]),
    0x25B4: (600, [(80, 120), (300, 450), (520, 120)]),
    0x25BE: (600, [(80, 450), (520, 450), (300, 120)]),
}


def complete(font):
    for char, (width, points) in SYMBOLS.items():
        if char in font.getBestCmap():
            continue
        name = f'uni{char:04X}'
        scale = font['head'].unitsPerEm / 1000
        pen = TTGlyphPen(None)
        for i, (x, y) in enumerate(points):
            draw = pen.lineTo if i else pen.moveTo
            draw((round(x * scale), round(y * scale)))
        if points:
            pen.closePath()
        font['glyf'][name] = pen.glyph()
        font['hmtx'][name] = (round(width * scale), round(points[0][0] * scale) if points else 0)
        for table in font['cmap'].tables:
            if table.isUnicode() and table.format in (4, 12):
                table.cmap[char] = name


def build(path, face, weight):
    font = TTFont(path, recalcTimestamp=False)
    axes = {a.axisTag: a.defaultValue for a in font['fvar'].axes}
    axes['wght'] = {400: 600, 600: 700, 700: 800}[weight] if face == 'rounded' else weight
    instantiateVariableFont(font, axes, inplace=True)
    opts = subset.Options()
    opts.hinting = False
    opts.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    opts.layout_features = ['kern', 'mark', 'mkmk', 'ccmp']
    sub = subset.Subsetter(options=opts)
    sub.populate(unicodes=CHARS)
    sub.subset(font)
    complete(font)
    # Give modified subsets original names, including the face with a reserved name.
    family = 'Nightjar ' + face.title()
    style = {400: 'Regular', 600: 'SemiBold', 700: 'Bold'}[weight]
    name = font['name']
    for key, value in [(1, family), (2, style), (3, f'{family} {style} 1.0'),
                       (4, f'{family} {style}'), (6, family.replace(' ', '') + '-' + style)]:
        name.removeNames(nameID=key)
        name.setName(value, key, 3, 1, 0x409)
    font['OS/2'].usWeightClass = weight
    font.save(OUT / f'plugin_{face}_{weight}.ttf')


def main(ofl):
    for face, (source, digest) in FACES.items():
        path = ofl / source
        if sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f'Unexpected revision of {source}')
        for weight in ([600] if face == 'pixel' else [400, 600, 700]):
            build(path, face, weight)


if __name__ == '__main__':
    main(Path(sys.argv[1]))
