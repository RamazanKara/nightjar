"""The raw screens behind the README's pictures: the app's own, drawn by its tests, and the game behind them.

`readme_pictures.py` asks for a screen by its group and name. A group that is not there yet is drawn first and kept in
`out/demo/readme`, so a second run only puts pictures together. README_RAW names another folder.

    plain, pages, over    scenes of the desktop app, which also runs on iPhone, iPad, Apple TV and LG (`scene_screenshots`):
                          whole pages, films of settings in use, and the Control Center
    sides, wheel, parts   the menu at a phone's edges and over split screen, the quick wheel, the readings and the Stream Doctor
    work, agent           the pages of Work, and the bar of an AI agent
    touch                 Android's on-screen controls and the page that scans a PC's code (Robolectric)
    folds                 Android on a foldable: needs a running emulator, its serial in README_EMULATOR
    game                  the website's own racing game (`www/` of a Rubylight checkout), filmed in Chrome

What lies over a game is drawn over black and over white: the difference is how much of it is see-through.
"""
import io
import os
import re
import shutil
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from pathlib import Path

import numpy as np
from PIL import Image

CLIENT = Path(__file__).resolve().parents[2]
RUBYLIGHT = CLIENT.parent
RAW = Path(os.environ.get('README_RAW', CLIENT / 'out/demo/readme')).resolve()
UI = CLIENT / 'protocol/desktop-ui'
WIDE_ART = CLIENT / 'app/src/debug/assets/demo/wide'
# Frames a second, and for the controller's page, where its buttons are in use for so many frames.
RATE = 30
CALM, IN_USE = 20, 60

CONTROLLER = ('setting deadzone 5; setting stick_outer_deadzone 4; setting trigger_deadzone 6; go settings; press Controller')


def smoothness(stops, y):
    """Each of these stops of the slider in turn, and back to the first."""
    return '; '.join(['go settings; press Quick settings; press Stream smoothness: Show details', f'click {stops[0]} {y}; wait 30',
                      *(f'click {x} {y}; wait {36 if x != stops[0] else 12}' for x in (*stops[1:], stops[0]))])


LOOKS = ('own', 'showcase', 'panorama', 'almanac', 'high-score', 'ledger')

PLAIN = [
    'home-tv 960x540@2 night tv input=remote | go home',
    'home-phone 412x892@3 night touch safe=44,24 input=none | go home',
    'home-phone-side 852x393@2 night touch input=none | go home',
    'away-phone 412x892@3 night touch safe=44,24 input=none idle away | go pcs',
    'first-phone 412x780@3 night touch safe=44,24 input=none | go first-run',
    'start-phone 412x780@3 night touch safe=44,24 input=none idle | go home',
    *(f'look-{look} 960x600@2 night input=keyboard{"" if look == "own" else " plugin=" + look} | go home; wait 20'
      for look in LOOKS),
]

PAGES = [
    *(f'controller-{look} 1024x900@2 {look} pad=playstation input=pad film={CALM} | {CONTROLLER}; play {IN_USE}'
      for look in ('night', 'day')),
    # On a phone the left trigger comes up where the page was pressed, so the pointer moves beside the title.
    *(f'controller-small-{look} 390x1000@2 {look} touch pad=playstation film={CALM} | {CONTROLLER}; pointer 300 95; play {IN_USE}'
      for look in ('night', 'day')),
    *(f'smoothness-{look} 1024x1100@2 {look} input=keyboard film={RATE} | ' + smoothness((420, 552, 684, 816), 683)
      for look in ('night', 'day')),
    # On a phone a row with Reset moves the page as soon as the slider leaves Auto, so the film stays on the other three.
    *(f'smoothness-small-{look} 390x1500@2 {look} touch film={RATE} | ' + smoothness((175, 237, 314), 789) for look in ('night', 'day')),
]

OVER = [
    f'tv-menu 960x540@2 night tv input=remote film={RATE} | go stream-menu; wait 14',
    f'phone-menu 412x892@3 night touch safe=44,24 input=none film={RATE} | go stream-menu; wait 14',
    'deck-menu 960x600@2 night input=pad | go stream-menu',
    f'center-row 960x540@2 night tv input=pad film={RATE} | go stream-menu; wait 30; key ArrowRight; wait 16',
    f'center-tune 960x540@2 night tv input=pad film={RATE} | go stream-menu-quality; wait 14; '
    + '; '.join(['key ArrowRight; wait 4'] * 4) + '; wait 20',
    f'center-small-row 412x540@2 night touch input=none film={RATE} | go stream-menu; wait 30',
    f'center-small-tune 412x540@2 night touch input=none film={RATE} | go stream-menu-quality; wait 14; '
    + '; '.join(['key ArrowRight; wait 4'] * 4) + '; wait 20',
]


def run(command, log, **extra):
    """A command whose words go to a file. A failure names it."""
    log.parent.mkdir(parents=True, exist_ok=True)
    with open(log, 'w', encoding='utf-8') as words:
        done = subprocess.run(command, stdout=words, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, **extra)
    if done.returncode:
        raise SystemExit(f'{" ".join(map(str, command[:6]))} ... ended with {done.returncode}: {log}')


@lru_cache(None)
def ui_tests():
    """The desktop UI's test program, built when it has to be."""
    log = RAW / 'build.log'
    tool = RUBYLIGHT / 'tools/dev.py'
    cargo = ['python3', str(tool), 'cargo', '--client', '--'] if tool.is_file() else ['cargo']
    run([*cargo, 'test', '--locked', '-p', 'nightjar-desktop-ui', '--lib', '--no-run'], log,
        cwd=RUBYLIGHT if tool.is_file() else CLIENT / 'protocol')
    return re.findall(r'Executable .*\((.+)\)', log.read_text(encoding='utf-8'))[-1]


def draw(folder, test, **environment):
    """One of the desktop UI's screenshot tests, into a folder of its own."""
    folder.mkdir(parents=True, exist_ok=True)
    run([ui_tests(), test, '--ignored'], folder / 'run.log', cwd=UI,
        env={**os.environ, 'NIGHTJAR_SHOTS': str(folder), **{f'NIGHTJAR_SHOTS_{k.upper()}': str(v) for k, v in environment.items()}})


def draw_scenes(folder, scenes, **environment):
    """A list of scenes, drawn four at a time."""
    def part(n):
        own = folder / f'part{n}'
        own.mkdir(parents=True, exist_ok=True)
        (own / 'scenes.txt').write_text('\n'.join(scenes[n::4]) + '\n', encoding='utf-8')
        draw(own, 'scene_shots::scene_screenshots', **environment)
        for picture in own.glob('*.png'):
            picture.rename(folder / picture.name)

    ui_tests()
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(part, range(4)))


def flat(colour):
    """A small picture of one colour, to stand behind a menu."""
    path = RAW / f'{colour}.png'
    RAW.mkdir(parents=True, exist_ok=True)
    Image.new('RGB', (16, 9), colour).save(path)
    return path


def group_plain():
    draw_scenes(RAW / 'plain', PLAIN)


def group_pages():
    draw_scenes(RAW / 'pages', PAGES)


def group_over():
    for colour in ('black', 'white'):
        draw_scenes(RAW / 'over' / colour, OVER, behind=flat(colour))


def group_sides():
    for colour in ('black', 'white'):
        for only in ('phone-side-en-row', 'sides-tv'):
            draw(RAW / 'sides' / colour, 'control_center_screenshots', behind=flat(colour), only=only)


def group_wheel():
    draw(RAW / 'wheel', 'radial_wheel_screenshots', behind=WIDE_ART / '4.jpg')


def group_parts():
    draw(RAW / 'parts', 'hud_overlay_screenshots', scale=3)
    draw(RAW / 'parts', 'doctor_card_screenshots', scale=3)


def group_work():
    draw(RAW / 'work', 'work_screenshots')


def group_agent():
    draw(RAW / 'agent', 'mcp_takeover_screenshots')


def group_touch():
    folder = RAW / 'touch'
    folder.mkdir(parents=True, exist_ok=True)
    (folder / 'scenes.txt').write_text(
        '#overlay touch phoneland,foldopen dark en 1 black,white\npair-scan phoneshort open=preferences.QrScanActivity camera=true\n', encoding='utf-8')
    lock = RUBYLIGHT / 'tools/build_lock.py'
    first = ['python3', str(lock), '--lane', 'gradle', '--timeout', '7000', '--label', 'README pictures', '--'] if lock.is_file() else []
    run([*first, 'bash', str(CLIENT / 'gradlew'), '-p', str(CLIENT), '--no-daemon', '--max-workers=4', ':app:testDebugUnitTest',
         '--tests', '*.demo.DesignShotsTest', '--tests', '*.ui.OverlayShotsTest'], folder / 'run.log',
        env={**os.environ, 'NIGHTJAR_PREVIEW_OUTPUT': str(folder), 'RUBYLIGHT_GRADLEW_LOCKED': '1'})


# A foldable's screens in pixels at 420 dpi, and where its hinge is.
HINGE = 'fold-[984,0,984,2184]'
FOLD_SCREENS = {'cover': ('1080x2520', None), 'half': ('1968x2184', f'{HINGE}-half-opened'), 'open': ('1968x2184', f'{HINGE}-flat')}
FOLD_LOOKS = ('own', 'panorama')


def mended(data):
    """A screenshot without the dark line that graphics drawn by the processor leave across a picture."""
    image = np.asarray(Image.open(io.BytesIO(data)).convert('RGB')).copy()
    light = image.astype(int).sum(2)
    for y in np.where((light[1:-1] < np.minimum(light[:-2], light[2:]) - 12).mean(1) > .4)[0] + 1:
        image[y] = (image[y - 1].astype(int) + image[y + 1]) // 2
    return Image.fromarray(image)


def group_folds():
    serial = os.environ.get('README_EMULATOR')
    if not serial:
        raise SystemExit('The foldable needs an Android emulator with the debug app on it: name its serial in README_EMULATOR.')
    folder = RAW / 'folds'
    folder.mkdir(parents=True, exist_ok=True)

    def adb(*words):
        return subprocess.run(['adb', '-s', serial, *words], capture_output=True, stdin=subprocess.DEVNULL, check=True, timeout=60).stdout

    say = 'am broadcast -a com.android.systemui.demo -e command'
    adb('shell', '; '.join(['settings put global sysui_demo_allowed 1', *(f'{say} {words}' for words in (
        'enter', 'clock -e hhmm 1030', 'battery -e level 100 -e plugged false', 'network -e wifi show -e level 4 -e fully true',
        'network -e mobile hide', 'notifications -e visible false'))]))
    try:
        for state, (size, hinge) in FOLD_SCREENS.items():
            adb('shell', f'wm size {size}; wm density 420; ' + (
                f'settings put global display_features "{hinge}"' if hinge else 'settings delete global display_features'))
            time.sleep(4)
            for look in FOLD_LOOKS:
                adb('shell', 'am start -W -f 0x10008000 -n com.butterpollo.client.debug/com.limelight.demo.DemoLauncherActivity '
                    f'--es state home --es plugin {look} --es look dark --es host native --es view default')
                time.sleep(4)
                mended(adb('exec-out', 'screencap -p')).save(folder / f'{state}-{look}.png')
    finally:
        adb('shell', f'settings delete global display_features; wm size reset; wm density reset; {say} exit')


def group_game():
    www = RUBYLIGHT / 'www'
    if not (www / 'node_modules').is_dir():
        raise SystemExit(f'The racing game is the website\'s own: run "npm ci" in {www} first.')
    run(['node', str(Path(__file__).with_name('readme_game.mjs')), str(www), str(RAW / 'game'), str(RATE)], RAW / 'game.log')


def need(group):
    """Draws a group unless it is there."""
    done = RAW / group / '.done'
    if not done.is_file():
        print(f'drawing {group}', flush=True)
        shutil.rmtree(RAW / group, ignore_errors=True)
        globals()[f'group_{group}']()
        done.write_text('', encoding='utf-8')


@lru_cache(64)
def screen(group, name):
    """A finished screen."""
    need(group)
    return Image.open(RAW / group / f'{name}.png').convert('RGB')


def frames(group, name):
    """The frames of a film, in order."""
    need(group)
    return sorted((RAW / group).glob(f'{name}-[0-9][0-9][0-9][0-9].png'))


@lru_cache(64)
def over(name, group='over', dark='black/{}', light='white/{}'):
    """What the app lays over a game, with its transparency."""
    need(group)
    low, high = (np.asarray(Image.open(RAW / group / f'{side.format(name)}.png').convert('RGB'), dtype=np.float32)
                 for side in (dark, light))
    # The two grounds themselves, from a corner nothing is drawn in.
    under, above = low[0, -1], high[0, -1]
    alpha = np.clip(1 - (high - low).sum(2) / (above - under).sum(), 0, 1)[..., None]
    colour = np.where(alpha > 0, (low - (1 - alpha) * under) / np.maximum(alpha, 1e-3), 0)
    return Image.fromarray(np.dstack([colour.clip(0, 255), alpha * 255]).round().astype(np.uint8), 'RGBA')
