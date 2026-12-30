#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 RamazanKara
"""Rebuild the four sets of seven committed interface sounds, byte for byte.

Each set is synthesized from the recipe below: decaying sine partials ("note") and short
band-passed noise ("touch"), with no samples and no library beyond numpy. The noise is
xorshift32 with fixed seeds. Run from anywhere:

    python3 design.py
"""

import wave
from pathlib import Path

import numpy as np

RATE = 48_000
OUT = Path(__file__).parent
EVENTS = ["focus", "confirm", "back", "toggle", "snap", "reject", "launch"]

# The loudest 125 ms, K-weighted (LUFS), matched per event before the file is saved.
LEVEL = {"focus": -41.0, "snap": -42.0, "toggle": -35.0, "back": -35.0, "confirm": -33.0, "reject": -33.5, "launch": -29.0}

# Facet's notes in D: A steps up to D for confirm, down to A for back, and reject uses F and E.
D4, E4, F4, A4, D5, A5, D6, E6, FS6 = (
    440 * 2 ** (n / 12) for n in (-7, -5, -4, 0, 5, 12, 17, 19, 21))

# Partials: (ratio to the note, level, share of the note's decay time).
GLASS = [(1, 0.75, 1.0), (1.004, 0.30, 1.15), (2.76, 0.20, 0.45), (5.40, 0.03, 0.2)]
PURE = [(1, 1.0, 1.0), (2, 0.08, 0.7)]


def note(at, freq, gain, attack, decay, partials):
    """Times in ms. The attack is a raised cosine, the decay exponential."""
    return ("note", at, freq, gain, attack, decay, partials)


def touch(at, start, end, gain, attack, decay, seed, q=0.8):
    """Noise through a band-pass that glides from `start` to `end` Hz."""
    return ("touch", at, start, end, gain, attack, decay, seed, q)


RECIPE = {
    "focus": [note(0, A5, 1, 3, 11, GLASS), touch(0, 2000, 1500, 0.14, 2, 4, 21)],
    "confirm": [note(0, A5, 0.60, 3, 50, GLASS), note(64, D6, 0.85, 4, 85, GLASS), note(64, D5, 0.40, 6, 70, PURE)],
    "back": [note(0, D6, 0.65, 3, 36, GLASS), note(64, A5, 0.85, 4, 66, GLASS), note(64, A4, 0.35, 6, 55, PURE)],
    "toggle": [note(0, D6, 0.30, 2, 9, GLASS), note(26, E6 / 2, 0.9, 3, 42, GLASS), note(26, E6, 0.35, 3, 24, PURE)],
    "snap": [note(0, D6, 1, 2, 8, GLASS)],
    "reject": [note(0, F4, 1, 4, 30, GLASS), note(0, F4 * 2, 0.45, 4, 22, PURE),
               note(96, E4, 0.85, 4, 42, GLASS), note(96, E4 * 2, 0.38, 4, 30, PURE)],
    "launch": [note(0, D5, 0.70, 5, 150, GLASS), note(70, A5, 0.60, 5, 140, GLASS), note(140, E6, 0.42, 6, 130, GLASS),
               note(210, FS6, 0.34, 7, 135, GLASS), note(0, D4, 0.40, 14, 190, PURE)],
}
LONGEST = 0.68  # seconds, launch included


def envelope(count, attack, decay):
    t = np.arange(count) / RATE * 1000
    rise = np.where(t < attack, 0.5 - 0.5 * np.cos(np.pi * np.minimum(t / attack, 1)), 1.0)
    return rise * np.exp(-np.maximum(t - attack, 0) / decay)


def xorshift(count, seed):
    state, out = (seed * 2654435761) & 0xFFFFFFFF, np.empty(count)
    for i in range(count):
        state ^= (state << 13) & 0xFFFFFFFF
        state ^= state >> 17
        state ^= (state << 5) & 0xFFFFFFFF
        out[i] = state / 2**31 - 1
    return out


def render_touch(count, start, end, attack, decay, seed, q):
    """A state-variable band-pass, then two one-pole low-passes that take the hiss off the top."""
    noise, out = xorshift(count, seed), np.empty(count)
    glide = 1 - np.exp(-np.arange(count) / RATE * 1000 / (attack + decay))
    low = band = first = second = 0.0
    soft = 1 - np.exp(-2 * np.pi * 2600 / RATE)
    for i in range(count):
        g = np.tan(np.pi * start * (end / start) ** glide[i] / RATE)
        high = (noise[i] - (1 / q + g) * band - low) / (1 + g * (g + 1 / q))
        v = g * high + band
        band = g * high + v
        w = g * v + low
        low = g * v + w
        first += soft * (v - first)
        second += soft * (first - second)
        out[i] = second
    out *= envelope(count, attack, decay)
    return out / np.abs(out).max()


def render(parts):
    count = int(LONGEST * RATE)
    out = np.zeros(count)
    for kind, at, *p in parts:
        begin = int(at * RATE / 1000)
        if kind == "note":
            freq, gain, attack, decay, partials = p
            t = np.arange(count - begin) / RATE
            for ratio, level, share in partials:
                out[begin:] += gain * level * np.sin(2 * np.pi * freq * ratio * t) * envelope(count - begin, attack, decay * share)
        else:
            start, end, gain, attack, decay, seed, q = p
            out[begin:] += gain * render_touch(count - begin, start, end, attack, decay, seed, q)
    # Ends where it is 60 dB under its peak, or fades out at the longest length.
    loud = np.nonzero(np.abs(out) > np.abs(out).max() / 1000)[0][-1] + 1
    out = out[: max(loud, int(0.03 * RATE))].copy()
    fade = len(out) // 3
    out[-fade:] *= 0.5 + 0.5 * np.cos(np.linspace(0, np.pi, fade))
    return out


def filtered(signal, response):
    size = 1 << int(np.ceil(np.log2(len(signal) + RATE // 2)))
    freqs = np.fft.rfftfreq(size, 1 / RATE)
    return np.fft.irfft(np.fft.rfft(signal, size) * response(freqs), size)[: len(signal) + RATE // 4]


def k_weight(freqs):
    """ITU-R BS.1770 at 48 kHz."""
    z = np.exp(-2j * np.pi * freqs / RATE)
    shelf = (1.53512485958697 - 2.69169618940638 * z + 1.19839281085285 * z**2) / (1 - 1.69065929318241 * z + 0.73248077421585 * z**2)
    return shelf * (1 - 2 * z + z**2) / (1 - 1.99004745483398 * z + 0.99007225036621 * z**2)


def loudness(signal, window=0.125):
    """The loudest `window` seconds in LUFS."""
    n = int(window * RATE)
    power = np.r_[0, np.cumsum(np.r_[np.zeros(n), filtered(signal, k_weight), np.zeros(n)] ** 2)]
    return -0.691 + 10 * np.log10(max((power[n:] - power[:-n]).max() / n, 1e-12))


def save(path, signal):
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes((np.clip(signal, -1, 1) * 32767).round().astype("<i2").tobytes())


# The same action keeps its contour in each set. Inharmonic overtones for glass,
# a hollow knock for wood and a band-limited pulse for arcade.
TIMBRES = {
    "glass": (1.25, 1.0, [(1, 1, 1), (2.34, .18, .38), (3.17, .08, .22), (1.007, .30, .85)]),
    "wood": (.63, .42, [(1, 1, 1), (1.47, .30, .44), (2.72, .18, .27), (4.11, .13, .13)]),
    "arcade": (1, .30, [(1, 1, 1), (3, .26, .8), (5, .15, .55), (7, .07, .35)]),
}


def voiced(event, voice):
    if not voice:
        return RECIPE[event]
    pitch, length, partials = TIMBRES[voice]
    parts = []
    for kind, at, *args in RECIPE[event]:
        if kind != "note":
            continue
        freq, gain, attack, decay, _ = args
        at = round(at * (.65 if voice == "arcade" else 1))
        parts.append(note(at, freq * pitch, gain, max(1, attack * length), decay * length, partials))
        if voice == "wood":
            parts.append(touch(at, 1600, 620, gain * .35, 1, 4, 101 + at))
    return parts


def main():
    for voice in ["", *TIMBRES]:
        for event in EVENTS:
            signal = render(voiced(event, voice))
            prefix = voice + "_" if voice else ""
            save(OUT / f"{prefix}{event}.wav", signal * 10 ** ((LEVEL[event] - loudness(signal)) / 20))


if __name__ == "__main__":
    main()
