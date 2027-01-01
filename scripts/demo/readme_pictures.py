#!/usr/bin/env python3
"""Builds the pictures and films of Nightjar's README from the app's own screens, all of them in one run.

    python3 scripts/demo/readme_pictures.py                 all of them
    python3 scripts/demo/readme_pictures.py play looks      only these
    python3 scripts/demo/readme_pictures.py --list          their names

The screens come from `readme_screens.py`, which draws what is not in `out/demo/readme` yet. Delete a folder there to have
its screens drawn again after the app has changed. PICTURES_OUT names another folder to write to, for a trial.

A picture for a computer's page is 1676 px wide, twice the page's 838, one for a phone's 760 px (`-small`). Every row fills
that width, with equal gaps and one height. A film is an animated WebP with a still beside it for people who switched motion
off. Needs Pillow and NumPy; `docs/demo/README.md` says what the screens need.
"""
import math
import os
import sys
from functools import lru_cache
from pathlib import Path

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

from pictures import FONT, ROOT, colour, rounded
from readme_screens import CALM, IN_USE, RATE, WIDE_ART, frames, over, screen

OUT = Path(os.environ.get('PICTURES_OUT', ROOT / 'docs/assets/readme')).resolve()
CODE = Path(__file__).with_name('assets') / 'pair-code.webp'
WIDE, SMALL = 1676, 760
EDGE = {'night': '#3A3843', 'day': '#CFCCD4'}
LOOK_NAMES = {'own': 'Nightjar', 'showcase': 'Showcase', 'panorama': 'Panorama', 'almanac': 'Almanac', 'high-score': 'High Score',
              'ledger': 'Ledger'}


# --- drawing -----------------------------------------------------------------------------------------------------------

def sized(image, size):
    return image if image.size == tuple(size) else image.resize(tuple(size), Image.LANCZOS)


def fill(image, size, middle=0.5):
    """A game as it fills a screen of this size: cut at the sides around `middle`, or at the top and bottom."""
    scale = max(size[0] / image.width, size[1] / image.height)
    wide, high = size[0] / scale, size[1] / scale
    left = min(max(image.width * middle - wide / 2, 0), image.width - wide)
    top = (image.height - high) / 2
    return image.resize(tuple(size), Image.LANCZOS, box=(left, top, left + wide, top + high))


def with_menu(game, menu, size):
    """A game with what the app lays over it."""
    picture = fill(game, size).convert('RGBA')
    if menu:
        picture.alpha_composite(sized(menu, size))
    return picture


def upright(game, menu, size):
    """A game on an upright phone: as wide as the screen, in the middle of its height."""
    picture = Image.new('RGBA', size, '#000000')
    high = round(size[0] * 9 / 16)
    picture.paste(sized(game, (size[0], high)), (0, (size[1] - high) // 2))
    if menu:
        picture.alpha_composite(sized(menu, size))
    return picture


def readings(game, size, scale):
    """A game with the readings in its corner, at so many pixels to one of the app's units."""
    picture = fill(game, size).convert('RGBA')
    box = over('hud-lines', group='parts', dark='{}-dark', light='{}-bright')
    box = sized(box, (round(640 * scale), round(240 * scale)))
    picture.alpha_composite(box.crop((0, 0, min(box.width, size[0]), min(box.height, size[1]))))
    return picture


def board(width, height):
    return Image.new('RGBA', (width, height), (0, 0, 0, 0))


def stacked(gap, *pictures):
    canvas, top = board(pictures[0].width, sum(p.height for p in pictures) + gap * (len(pictures) - 1)), 0
    for picture in pictures:
        canvas.alpha_composite(picture, (0, top))
        top += picture.height + gap
    return canvas


def put(canvas, picture, box, radius):
    """A screen with round corners. `box` is where it stands."""
    size = (box[2] - box[0], box[3] - box[1])
    canvas.paste(sized(picture, size).convert('RGB'), box[:2], rounded(size, radius))


def card(picture, radius, line=EDGE['night']):
    """A cut from a page, with round corners and a thin line around it."""
    size = picture.size
    done = board(*size)
    done.paste(line, (0, 0), rounded(size, radius))
    done.paste(picture.convert('RGB').crop((2, 2, size[0] - 2, size[1] - 2)), (2, 2), rounded((size[0] - 4, size[1] - 4), radius - 2))
    return done


def clipping(image, box, margin):
    """Part of a page from edge to edge, with as much ground above and below as it has at its sides."""
    image = image.convert('RGB').crop(box)
    done = Image.new('RGB', (image.width, image.height + 2 * margin), image.getpixel((margin // 2, 0)))
    done.paste(image, (0, margin))
    return done


def write(canvas, at, words, size, ink, anchor='mm'):
    ImageDraw.Draw(canvas).text(at, words, font=ImageFont.truetype(str(FONT), size), fill=ink, anchor=anchor)


def pill(canvas, middle, top, words, size):
    """A few words on a dark ground of their own, which reads on a light and on a dark page."""
    font = ImageFont.truetype(str(FONT), size)
    wide, high = round(font.getlength(words)) + size * 2, size * 2
    canvas.alpha_composite(card(Image.new('RGB', (wide, high), colour('color.surface')), high // 2), (round(middle - wide / 2), top))
    write(canvas, (middle, top + high / 2), words, size, colour('color.label'))


def clock(image, scale):
    """An upright phone's own line at the top: the time and a full battery."""
    image = image.copy()
    pen = ImageDraw.Draw(image)
    middle, right = 23 * scale, image.width - 30 * scale
    write(image, (30 * scale, middle), '10:30', round(15 * scale), colour('color.label'), 'lm')
    pen.rounded_rectangle([right - 25 * scale, middle - 6 * scale, right - 2 * scale, middle + 6 * scale], 3.5 * scale,
                          outline=colour('color.labelSecondary'), width=round(1.2 * scale))
    pen.rounded_rectangle([right - 23 * scale, middle - 4 * scale, right - 4 * scale, middle + 4 * scale], 2 * scale, fill=colour('color.label'))
    pen.rounded_rectangle([right - 1 * scale, middle - 2 * scale, right + 1 * scale, middle + 2 * scale], scale, fill=colour('color.labelSecondary'))
    return image


# --- devices -----------------------------------------------------------------------------------------------------------

@lru_cache(None)
def smooth(size, draw):
    """Shapes at four times their size, scaled down: `draw` gets the pen and the scale."""
    large = Image.new('RGBA', (size[0] * 4, size[1] * 4), (0, 0, 0, 0))
    draw(ImageDraw.Draw(large), 4)
    return large.resize(size, Image.LANCZOS)


def body(canvas, box, radius, inside='#08070B'):
    """The case of a device: black, with a thin line around it, which shows on a dark page too."""
    size = (box[2] - box[0], box[3] - box[1])
    canvas.paste(EDGE['night'], box[:2], rounded(size, radius))
    canvas.paste(inside, (box[0] + 2, box[1] + 2), rounded((size[0] - 4, size[1] - 4), radius - 2))


class Device:
    """A screen of this shape (width by height) in an even frame."""
    foot = lip = 0

    def __init__(self, shape, bezel=10, radius=14):
        self.shape, self.bezel, self.radius = shape, bezel, radius

    def width(self):
        """Its width as a share of its height, and what comes on top."""
        return self.shape, 2 * self.bezel + 2 * self.lip - self.shape * (2 * self.bezel + self.foot)

    def draw(self, canvas, box):
        """Draws it and says where its screen is, and how round that screen's corners are."""
        left, top, right, bottom = box[0] + self.lip, box[1], box[2] - self.lip, box[3] - self.foot
        body(canvas, (left, top, right, bottom), self.radius)
        return (left + self.bezel, top + self.bezel, right - self.bezel, bottom - self.bezel), max(self.radius - self.bezel, 3)


class Television(Device):
    def __init__(self, bezel=10, foot=16):
        super().__init__(16 / 9, bezel)
        self.foot = foot

    def draw(self, canvas, box):
        wide = round(self.foot * 4.5)
        for left in (box[0] + (box[2] - box[0]) // 7, box[2] - (box[2] - box[0]) // 7 - wide):
            body(canvas, (left, box[3] - self.foot * 2, left + wide, box[3]), 4)
        return super().draw(canvas, box)


class Laptop(Device):
    def __init__(self, bezel=10, foot=16, lip=26):
        super().__init__(1.6, bezel)
        self.foot, self.lip = foot, lip

    def draw(self, canvas, box):
        place = super().draw(canvas, box)
        body(canvas, (box[0], box[3] - self.foot - 2, box[2], box[3]), self.foot // 2, '#1A181F')
        middle, wide = (box[0] + box[2]) // 2, (box[2] - box[0]) // 14
        canvas.paste(EDGE['night'], (middle - wide, box[3] - self.foot, middle + wide, box[3] - self.foot + 4))
        return place


class Handheld(Device):
    """A screen between two grips with sticks, pad and buttons."""
    grip, frame = .36, .1

    def __init__(self):
        super().__init__(1.6)

    def width(self):
        return self.shape * (1 - 2 * self.frame) + 2 * self.grip, 0

    def draw(self, canvas, box):
        size = (box[2] - box[0], box[3] - box[1])
        body(canvas, box, round(size[1] * .17), '#1A181F')
        canvas.alpha_composite(smooth(size, self.controls), box[:2])
        high = size[1] * (1 - 2 * self.frame)
        left, top = box[0] + (size[0] - high * self.shape) / 2, box[1] + size[1] * self.frame
        return tuple(round(n) for n in (left, top, left + high * self.shape, top + high)), 8

    @staticmethod
    def controls(pen, k):
        wide, high = pen.im.size
        dot, side = high / 100, high * Handheld.grip * .48

        def round_at(x, y, r, fill_, line=None):
            pen.ellipse([x - r, y - r, x + r, y + r], fill=fill_, outline=line, width=round(dot * .7))

        for x in (side, wide - side):
            round_at(x, high * .29, dot * 10.5, '#08070B', '#4A4753')
            round_at(x, high * .29, dot * 6.2, '#37343F')
        x, y, arm, half = side, high * .63, dot * 10, dot * 3.3
        pen.rounded_rectangle([x - arm, y - half, x + arm, y + half], dot, fill='#4A4753')
        pen.rounded_rectangle([x - half, y - arm, x + half, y + arm], dot, fill='#4A4753')
        for dx, dy in ((0, -1), (1, 0), (0, 1), (-1, 0)):
            round_at(wide - side + dx * dot * 7.6, y + dy * dot * 7.6, dot * 3.7, '#4A4753')


PHONE, TALL_PHONE, SIDEWAYS = 412 / 780, 412 / 892, 852 / 393
FOLD = 1968 / 2184


def lineup(width, gap, *devices):
    """Devices side by side at one height, filling the width. Returns them drawn, and where each has its screen."""
    widths = [device.width() for device in devices]
    high = round((width - gap * (len(devices) - 1) - sum(more for _, more in widths)) / sum(share for share, _ in widths))
    canvas, places, left = board(width, high), [], 0
    for n, (device, (share, more)) in enumerate(zip(devices, widths)):
        right = width if n == len(devices) - 1 else left + round(share * high + more)
        places.append(device.draw(canvas, (left, 0, right, high)))
        left = right + gap
    return canvas, places


def shown(row, *pictures):
    """A line-up with a picture on each screen: an image, or a function that draws one of the screen's size."""
    canvas, places = row
    canvas = canvas.copy()
    for picture, (box, radius) in zip(pictures, places):
        put(canvas, picture((box[2] - box[0], box[3] - box[1])) if callable(picture) else picture, box, radius)
    return canvas


# --- saving ------------------------------------------------------------------------------------------------------------

def note(path, image, more=''):
    print(f'{path.name:34} {image.width}x{image.height}{more}  {path.stat().st_size / 1000:.0f} KB', flush=True)


def still(name, image, quality=84):
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f'{name}.webp'
    image.save(path, 'WEBP', quality=quality, method=6)
    note(path, image)


def film(name, pictures, quality=70, moving=False, rate=RATE):
    """A film without an end, and its first frame as a still. Frames that don't change are one longer frame. One whose whole
    picture is `moving` has each frame for itself: parts of a frame laid over the last leave traces of it. Without a quality
    it is exact, which for a page of settings is as small, and a pale grey doesn't stay behind."""
    OUT.mkdir(parents=True, exist_ok=True)
    kept, held = [], []
    for picture in pictures:
        if kept and (picture is kept[-1] or ImageChops.difference(picture, kept[-1]).getbbox(alpha_only=False) is None):
            held[-1] += 1
        else:
            kept.append(picture)
            held.append(1)
    # Whole milliseconds that add up to the film's own length.
    ends = [round(sum(held[:n + 1]) * 1000 / rate) for n in range(len(held))]
    times = [end - start for start, end in zip([0, *ends], ends)]
    path = OUT / f'{name}.webp'
    how = {'quality': quality, 'alpha_quality': 60} if quality else {'lossless': True, 'quality': 60}
    kept[0].save(path, 'WEBP', save_all=True, append_images=kept[1:], duration=times, loop=0, method=4,
                 kmin=0, kmax=1 if moving else 10_000, minimize_size=False, **how)
    note(path, kept[0], f'  {len(kept)} frames, {ends[-1] / 1000:.1f} s')
    # Who wants no motion gets the dark still on a light page too: GitHub can't tell both at once (docs/demo/README.md).
    if not name.endswith('-light'):
        still(f'{name}-still', kept[0], 76)


# --- the pictures ------------------------------------------------------------------------------------------------------

def art(number):
    return Image.open(WIDE_ART / f'{number}.jpg').convert('RGB')


def racing():
    return screen('game', 'still')


def play():
    """The first film: the menu stands open, closes, Home with Resume, the game again, and the menu opens."""
    game = [Image.open(path).convert('RGB') for path in frames('game', 'film')]
    tv_menu = [None] + [over(f'tv-menu-{n:04}') for n in range(1, 7)]
    phone_menu = [None] + [over(f'phone-menu-{n:04}') for n in range(1, 7)]
    sides = over('phone-side-en-row', group='sides')
    home_tv, home_phone, home_side = (screen('plain', f'home-{name}') for name in ('tv', 'phone', 'phone-side'))
    home_phone = clock(home_phone, 3)
    # Frames of: the menu on its way in, the game before it, the menu, the game after it, Home.
    opening, before, standing, after, home = 6, 8, 34, 17, 42

    def cut(name, lay, quality):
        shots = []
        # The game runs on through the whole film, and from its end into its start. It is a little softer while it moves.
        for count, at, menu in ((standing, before + opening, opening), (after, before + opening + standing, 0), (home, None, 0),
                                (before, 0, 0), (opening, before, None)):
            shots += [lay(None if at is None else game[at + k].filter(ImageFilter.GaussianBlur(.7 if shots or k else 0)),
                          k + 1 if menu is None else menu) for k in range(count)]
        film(name, shots, quality, moving=True)

    pair = lineup(1120, 26, Device(16 / 9, 7), Device(TALL_PHONE, 7, 34))
    cut('play', lambda picture, menu: shown(
        pair, lambda size: with_menu(picture, tv_menu[menu], size) if picture else home_tv,
        lambda size: upright(picture, phone_menu[menu], size) if picture else home_phone), 46)
    tv, phone = lineup(460, 0, Device(16 / 9, 5, 12)), lineup(460, 0, Device(SIDEWAYS, 5, 26))
    cut('play-small', lambda picture, menu: stacked(
        14, shown(tv, lambda size: with_menu(picture, tv_menu[menu], size) if picture else home_tv),
        shown(phone, lambda size: with_menu(picture, sides if menu > 2 else None, size) if picture else home_side)), 42)


def every_screen():
    """One game on a TV, a computer, a handheld, an opened foldable and a phone, each with its own way to play it."""
    def touch(name):
        return over(f'touch-{name}-dark-en-1', group='touch', dark='{}-black', light='{}-white')

    game = racing()
    tv, computer = game, lambda size: readings(game, size, size[0] / 760)
    deck, fold = (lambda size: with_menu(game, over('deck-menu'), size)), (lambda size: with_menu(game, touch('foldopen'), size))
    still('every-screen', stacked(
        44, shown(lineup(WIDE, 44, Television(), Laptop()), tv, computer),
        shown(lineup(WIDE, 44, Handheld(), Device(FOLD, 10, 22), Device(SIDEWAYS, 10, 34)), deck, fold,
              lambda size: with_menu(game, over('phone-side-en-row', group='sides'), size))))
    still('every-screen-small', stacked(
        24, shown(lineup(SMALL, 24, Television(8, 12)), tv),
        shown(lineup(SMALL, 24, Laptop(8, 12, 16), Device(TALL_PHONE, 8, 30)), computer, lambda size: upright(game, over('phone-menu-0006'), size)),
        shown(lineup(SMALL, 24, Handheld(), Device(FOLD, 8, 20)), deck, fold)))


class Foldable:
    """A foldable of this look in a cell, closed (0), opened (180) or on its way, seen a little from the front."""
    SHARP, ROOM, BEZEL, ROUND = 2, 10, 6, 24
    STILL = (0, 116, 180)

    def __init__(self, look, width):
        k = self.SHARP
        self.size = width, round(width * 1.106) + 2 * self.ROOM
        self.cell = (self.size[0] * k, self.size[1] * k)
        self.wide, self.high = self.cell[0] // 2, self.cell[1] - 2 * self.ROOM * k
        # So far from the eye that a side which points at it still fits.
        self.far = self.wide * self.cell[1] / (self.cell[1] - self.high)
        whole = (0, 0, 2 * self.wide, self.high)

        def halves(state):
            canvas = board(*whole[2:])
            put(canvas, screen('folds', f'{state}-{look}'), *Device(FOLD, self.BEZEL * k, self.ROUND * k).draw(canvas, whole))
            return canvas.crop((0, 0, self.wide, self.high)), canvas.crop((self.wide, 0, 2 * self.wide, self.high))

        self.inside = {'half': halves('half'), 'open': halves('open')}
        # The cover: round on its outer side, straight along the hinge.
        canvas = board(2 * self.wide, self.high)
        box, radius = Device(1, self.BEZEL * k, self.ROUND * k).draw(canvas, whole)
        canvas = canvas.crop((self.wide, 0, 2 * self.wide, self.high))
        canvas.paste(EDGE['night'], (0, self.ROUND, 2 * k, self.high - self.ROUND))
        high = box[3] - box[1]
        side = (self.wide - round(high * 1080 / 2520)) // 2
        put(canvas, screen('folds', f'cover-{look}'), (side, box[1], self.wide - side, box[3]), radius)
        self.cover = canvas

    def turned(self, panel, turn, hinge, at_right):
        """A panel turned about its hinge, in the cell: 0 lies to the right of it, 180 to the left."""
        wide, high = self.cell
        near = [1, self.far / (self.far - self.wide * math.sin(math.radians(turn)))]
        ends = [wide / 2 + (hinge - wide / 2) * near[0], wide / 2 + (hinge - wide / 2 + self.wide * math.cos(math.radians(turn))) * near[1]]
        if at_right:
            near, ends = near[::-1], ends[::-1]
        if ends[1] - ends[0] < 3:
            return None
        edges = [(ends[side], high / 2 + half * self.high / 2 * near[side]) for side, half in ((0, -1), (1, -1), (1, 1), (0, 1))]
        source = [(0, 0), (self.wide, 0), (self.wide, self.high), (0, self.high)]
        rows = []
        for (x, y), (u, v) in zip(edges, source):
            rows += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        plane = np.linalg.solve(np.array(rows, float), np.array(source, float).ravel())
        light = Image.new('RGB', panel.size, (round(255 * (.5 + .5 * abs(math.cos(math.radians(turn))))),) * 3)
        lit = ImageChops.multiply(panel.convert('RGB'), light)
        lit.putalpha(panel.getchannel('A'))
        return lit.transform(self.cell, Image.Transform.PERSPECTIVE, plane, Image.Resampling.BICUBIC)

    @lru_cache(None)
    def at(self, turn, state):
        """Opened this far, with what the app shows in that state."""
        def ease(x):
            x = min(max(x, 0), 1)
            return x * x * (3 - 2 * x)

        # While it opens, the device moves to the middle and turns, so that both sides face the player alike.
        hinge = self.wide / 2 * (1 + ease(turn / 90))
        yaw = (180 - turn) / 2 * ease(turn / 90)
        left, right = self.inside[state]
        picture = board(*self.cell)
        front = turn + yaw
        for side in (self.turned(right, yaw, hinge, False) if turn else None,
                     self.turned(self.cover, front, hinge, False) if front < 90 else self.turned(left, front, hinge, True)):
            if side:
                picture.alpha_composite(side)
        picture = picture.resize(self.size, Image.LANCZOS)
        return picture if turn in self.STILL else picture.filter(ImageFilter.GaussianBlur(1))


def fold():
    """Foldables open, close to the cover, open halfway like a book, and open again."""
    def steps(start, end, count):
        return [start + (end - start) * (.5 - .5 * math.cos(math.pi * (n + 1) / (count + 1))) for n in range(count)]

    closed, half, flat = Foldable.STILL
    way = [(flat, 'open')] * 46 + [(turn, 'open') for turn in steps(flat, closed, 10)] + [(closed, 'open')] * 26 \
        + [(turn, 'half') for turn in steps(closed, half, 8)] + [(half, 'half')] * 40 + [(turn, 'half') for turn in steps(half, flat, 6)]

    def cut(name, width, cell, looks, quality):
        devices = [Foldable(look, cell) for look in looks]
        gap = (width - cell * len(devices)) // max(len(devices) - 1, 1)
        shots, last = [], None
        for state in way:
            if state != last:
                picture = board(width, devices[0].size[1])
                for n, device in enumerate(devices):
                    picture.alpha_composite(device.at(*state), (n * (cell + gap), 0))
                last = state
            shots.append(picture)
        film(name, shots, quality, moving=True)

    cut('fold', 1120, 547, ('own', 'panorama'), 56)
    cut('fold-small', 560, 560, ('own',), 50)


def center():
    """The Control Center opens over a game, and the picture gets more bitrate."""
    def cut(name, width, shape, places, key, quality):
        row = lineup(width, 0, Device(shape, 7, 16))
        box = row[1][0][0]
        size = (box[2] - box[0], box[3] - box[1])
        game = art(9)
        ground = with_menu(game, None, size) if shape > 1 else Image.new('RGBA', size, '#000000')
        if shape < 1:
            ground.paste(sized(game, (size[0], round(size[0] * 9 / 16))), (0, 0))

        @lru_cache(None)
        def at(part, n):
            picture = ground.copy()
            if part:
                picture.alpha_composite(sized(over(f'{places}-{part}-{n:04}'), size))
            return shown(row, picture)

        opened = [('row', n) for n in range(1, 7)] + [('row', 6)] * 18 + [('row', n) for n in range(40, 47) if key] + [('row', 46 if key else 6)] * 8
        louder = [('tune', 20)] * 14 + [('tune', n) for first in (24, 34, 44, 54) for n in (first, *[first + 1] * 5)] + [('tune', 60)] * 24
        way = opened[6:] + louder + [(None, 0)] * 18 + opened[:6]
        film(name, [at(*step) for step in way], quality)

    cut('center', 1240, 16 / 9, 'center', True, 74)
    cut('center-small', 600, 412 / 540, 'center-small', False, 72)


def looks():
    """Nightjar's own look and the five that come with it, each with its name."""
    def grid(name, width, columns, gap, label, size):
        wide = (width - gap * (columns - 1)) // columns
        high = round(wide * .625)
        rows = []
        for first in range(0, len(LOOK_NAMES), columns):
            line = board(width, high + label)
            for n, look in enumerate(list(LOOK_NAMES)[first:first + columns]):
                cell = Image.new('RGB', (wide, high + label), colour('color.surface'))
                cell.paste(sized(screen('plain', f'look-{look}'), (wide, high)))
                write(cell, (wide / 2, high + label / 2), LOOK_NAMES[look], size, colour('color.label'))
                line.alpha_composite(card(cell, 18), (n * (wide + gap), 0))
            rows.append(line)
        still(name, stacked(gap, *rows))

    grid('looks', WIDE, 3, 31, 66, 28)
    grid('looks-small', SMALL, 2, 20, 60, 30)


def scanning():
    """The page that scans a PC's code, with the PC's own Devices page in front of its camera."""
    page = screen('touch', 'pair-scan').copy()
    # A phone has its own line at the top, so the page begins below it and the camera's picture is that much lower.
    line, left, top, right, bottom = 56, 32, 128, 792, 1398
    ground = page.getpixel((0, 0))
    page.paste(page.crop((0, 0, page.width, 1200)), (0, line))
    page.paste(ground, (0, 0, page.width, line))
    top, middle, size = top + line, (412, 763 + line), (right - left, bottom - top - line)
    # The code's own middle stands in the middle of the page's frame, a little turned.
    code = np.asarray(Image.open(CODE).convert('RGB'))
    room = 500
    code = np.pad(code, ((room, room), (room, room), (0, 0)), mode='edge')
    near, turn, at = 1.08, math.radians(2.2), (299 + room, 465 + room)
    cos, sin = math.cos(turn) / near, math.sin(turn) / near
    x, y = left - middle[0], top - middle[1]
    seen = Image.fromarray(code).transform(size, Image.Transform.AFFINE, (cos, sin, at[0] + x * cos + y * sin, -sin, cos, at[1] - x * sin + y * cos),
                                           Image.Resampling.BICUBIC)
    seen = ImageChops.multiply(seen, Image.new('RGB', size, (220,) * 3))
    page.paste(ImageChops.lighter(seen, page.crop((left, top, right, bottom))), (left, top), rounded(size, 34))
    return clock(page, 2)


def start():
    """Three steps: open the app, scan the PC's code, play. On a phone, the part of each page that counts."""
    steps = (('Open Nightjar', clock(screen('plain', 'first-phone'), 3), 311, 568), ('Scan the code on your PC', scanning(), 261.5, 557),
             ('Play', clock(screen('plain', 'start-phone'), 3), 154, 450))
    row = lineup(WIDE, 72, *(Device(PHONE, 9, 46) for _ in steps))
    words, cards = board(WIDE, 62), []
    for (name, page, top, bottom), (box, _) in zip(steps, row[1]):
        pill(words, (box[0] + box[2]) / 2, 0, name, 30)
        scale, high = page.width / 412, 296
        part = clipping(page, (0, round(top * scale), page.width, round(bottom * scale)), round((high - bottom + top) / 2 * scale))
        cards.append(card(sized(part, (SMALL, round(SMALL * high / 412))), 36))
    still('start', stacked(24, words, shown(row, *(step[1] for step in steps))))
    still('start-small', stacked(20, *cards))


def fast():
    """The readings over a game, and the Stream Doctor's card with what it found and the step that helps."""
    doctor = screen('parts', 'doctor-network-collapsed-en')
    high = 760
    found = sized(doctor.crop((0, 0, 900, 1290)), (round(high * 900 / 1290), high))
    picture = board(WIDE, high)
    wide = WIDE - 40 - found.width
    picture.alpha_composite(card(readings(racing(), (wide, high), 2.5), 24))
    picture.alpha_composite(card(found, 24), (WIDE - found.width, 0))
    still('readings', picture)
    advice = clipping(doctor, (0, 77, 900, 872), 66)
    still('readings-small', stacked(24, card(readings(racing(), (SMALL, 480), 2.4), 24),
                                    card(sized(advice, (SMALL, round(SMALL * advice.height / 900))), 24)))


def settings(name, look, box, first, rate=RATE):
    """A cut from the films of the settings, on a card: the day look for a light page."""
    film(name + ('-light' if look == 'day' else ''),
         [card(clipping(Image.open(path), box, 36), 28, EDGE[look]) for path in frames('pages', f'{name}-{look}')[first:]], None, rate=rate)


def controller():
    """The controller's page while its buttons, sticks and triggers are in use."""
    for look in EDGE:
        for name, box in (('controller', (672, 340, 1968, 934)), ('controller-small', (32, 295, 748, 926))):
            settings(name, look, box, -IN_USE, CALM)


def smoothness():
    """A setting's picture follows its slider, which the first frames move to its first stop."""
    for look in EDGE:
        for name, box in (('smoothness', (672, 1271, 1968, 1980)), ('smoothness-small', (32, 1483, 748, 2428))):
            settings(name, look, box, 46)


def touch():
    """On-screen controls over a game on a phone held sideways."""
    controls = over('touch-phoneland-dark-en-1', group='touch', dark='{}-black', light='{}-white')
    still('touch', shown(lineup(WIDE, 0, Device(1830 / 824, 14, 76)), lambda size: with_menu(art(3), controls, size)))


def wheel():
    """The quick wheel over a game, one place after the other."""
    places = ('control_center', 'controller_mouse', 'virtual_keyboard', 'stats_overlay', 'screenshot', 'save_clip', 'mic_mute', 'disconnect')
    for name, width, (wide, high) in (('wheel', 1120, (1440, 810)), ('wheel-small', 600, (960, 860))):
        box = (960 - wide // 2, 540 - high // 2, 960 + wide // 2, 540 + high // 2)
        pictures = [card(sized(screen('wheel', f'radial-wheel-{place}').crop(box), (width, round(width * high / wide))), 24) for place in places]
        film(name, [picture for picture in pictures for _ in range(14)], 74)


def together():
    """Two games side by side on a TV, and a PC far away on a phone."""
    half = (960, 1080)
    games = Image.new('RGB', (1920, 1080))
    games.paste(fill(racing(), half, .42))
    games.paste(fill(art(4), half, .68), (960, 0))
    both = with_menu(games, over('sides-tv', group='sides'), (1920, 1080))
    away = clock(screen('plain', 'away-phone'), 3)
    still('together', shown(lineup(WIDE, 44, Device(16 / 9, 10), Device(TALL_PHONE, 10, 44)), both, away))
    still('together-small', stacked(24, shown(lineup(SMALL, 24, Television(8, 12)), both),
                                    card(sized(clipping(away, (0, 132, 1236, 1341), 48), (SMALL, round(SMALL * 1305 / 1236))), 28)))


def work():
    """Work, a second desktop beside the person at the PC, and the bar that shows what an AI agent does."""
    agent = screen('agent', 'narrow-mcp-active-dark')
    wide = (WIDE - 40) // 2
    high = round(wide * agent.height / agent.width)
    page = screen('work', 'state-active').crop((0, 132, 984, 964))
    page = clipping(page, (0, 0, *page.size), round((984 * high / wide - page.height) / 2))
    picture = board(WIDE, high)
    picture.alpha_composite(card(sized(page, (wide, high)), 24))
    picture.alpha_composite(card(sized(agent, (wide, high)), 24), (WIDE - wide, 0))
    still('work', picture)
    page = clipping(screen('work', 'phone-overview'), (0, 150, 786, 1300), 32)
    still('work-small', stacked(24, *(card(sized(part, (SMALL, round(SMALL * part.height / part.width))), 28) for part in (page, agent))))


def buttons():
    """The downloads, one for each kind of device."""
    def arrow(pen, k):
        pen.line([20 * k, 3 * k, 20 * k, 27 * k], fill='#FFFFFF', width=6 * k)
        pen.line([9 * k, 17 * k, 20 * k, 28 * k, 31 * k, 17 * k], fill='#FFFFFF', width=6 * k, joint='curve')
        pen.rounded_rectangle([3 * k, 35 * k, 37 * k, 41 * k], 3 * k, fill='#FFFFFF')

    sign, gap, size = smooth((40, 44), arrow), 15, 40
    font = ImageFont.truetype(str(FONT), size)
    for name, words in (('android', 'Android'), ('iphone', 'iPhone & iPad'), ('tv', 'TV'), ('computer', 'Windows & Mac'), ('linux', 'Linux'),
                        ('steam-deck', 'Steam Deck')):
        face = card(Image.new('RGB', (402, 132), colour('color.moon')), 30, colour('color.moon'))
        left = round((402 - sign.width - gap - font.getlength(words)) / 2)
        face.alpha_composite(sign, (left, 43))
        write(face, (left + sign.width + gap, 66), words, size, '#FFFFFF', 'lm')
        still(f'get-{name}', face, 90)


PICTURES = {'buttons': buttons, 'play': play, 'every-screen': every_screen, 'fold': fold, 'center': center, 'looks': looks, 'start': start,
            'readings': fast, 'controller': controller, 'touch': touch, 'wheel': wheel, 'smoothness': smoothness, 'together': together,
            'work': work}


def main():
    names = [name for name in sys.argv[1:] if not name.startswith('--')]
    if '--list' in sys.argv:
        print('\n'.join(PICTURES))
        return
    unknown = [name for name in names if name not in PICTURES]
    if unknown:
        sys.exit(f'No picture is called {", ".join(unknown)}. --list names them.')
    for name in names or PICTURES:
        PICTURES[name]()


if __name__ == '__main__':
    main()
