# Nightjar design

One design for phones, handhelds, TVs and desktops, and the same family as Rubylight's console: an ink-violet neutral ramp, Figtree, and one ruby. [Tokens](tokens.json) are the only source of the numbers. After changing one, run this from `client/`:

```sh
python3 scripts/gen_design_tokens.py
python3 scripts/gen_design_tokens.py --check
python3 -m unittest scripts/test_gen_design_tokens.py
```

The generator writes Android resources and desktop Rust constants. Android looks up some resource names at runtime, so keep public names stable, including `glass.*` and `day.glass.*`. Token names keep older words: `color.moon` is the ruby, `color.night` and `sky.*` the canvas.

## Principles

1. **The game's own art is the interface.** No drawings of monitors, no filler illustrations, no empty frames. A page without art shows its data.
2. **One ruby per screen**: the primary action, plus whatever is on or live (a switch, a slider's fill, an active tile). On Android's PCs page each PC that is up has its action in ruby. Selected tabs, categories and rows are neutral: `tint.selected.fill` with full ink. Links and icons are neutral too.
3. **Space before lines, lines before boxes.** Text and covers stand on the canvas. A surface holds a group of rows, never another surface. Buttons are filled (`tint.control.fill`) and have no outline.
4. **Every page has the same frame.** Navigation, search and the PC picker never move, change shape or disappear between pages.
5. **Text reads over the worst cover.** 4.5:1 comes from the scrim, not from the art: check a white cover at night and a black one by day.
6. **A stream costs nothing extra.** With the Control Center closed there is no blur, no added window and no added layer.
7. **Plain words.** The control says what happens. No instruction sentences where the control already says it.

## Palette

| Role | Night | Day | OLED | High contrast |
|---|---|---|---|---|
| Canvas (`color.canvas`) | `#0B0A0E`, TV `#08070B` | `#F5F4F7` | `#000000` | `#000000` |
| Surface (`color.surface`) | `#131217` | `#FFFFFF` | `#131217`, as at night | black, 2 dp rim |
| Control (`tint.control.fill`) | `#25232A` | `#E8E6EC` | night's | black with a rim |
| Selected (`tint.selected.fill`) | `#302E36` | `#E1DFE6` | night's | rim and weight |
| Hairline (`tint.separator`) | `#25232A` | `#E3E2E7` | night's | `hc.color.rim` |
| Text (`color.label`, `labelSecondary`, `offline`) | `#F6F5F8`, `#CAC7CF`, `#A4A1AB` | `#18161D`, `#45424B`, `#64616C` | night's | white |
| Ruby fill, ruby text (`color.moon`, `moonInk`) | `#CE1E49`, `#FA809A` | `#CE1E49`, `#B61441` | night's | `#FF85A3` |
| Ruby, on (`rubySoft`, `rubyHairline`) | `#3C1820`, `#76283C` | tokens `day.*` | night's | rim |
| Good, warning, danger | `#52DB9C`, `#F1BF4E`, `#FB8763` | `#006940`, `#885500`, `#B5290A` | night's | `hc.color.*` |

Danger leans to orange so it never reads as the brand's ruby. A status is a word with a dot or an icon, never a filled pill. Quit game, Delete, Unpair and End workstation use `color.dangerText` on `color.dangerSoftFill`. Menus belong to the theme they open over (`popover.*`): dark at night, light by day.

## Type, shape, space

- **Figtree** 400, 600 and 700, everywhere the language allows it. The bundled files have Latin-1 only (`input_glyphs::figtree_covers`): en, de, es, fr, it and pt-BR. The other languages use the system face for the whole interface. One screen never mixes the two.
- Sizes are `type.*`. `display` (48) is for the stage on wide screens, `hero` (32) for the stage on a phone, `title` (22) for pages, `section` (18) for shelves and groups. Figures use tabular numbers.
- Corners: controls, covers and tiles 12, surfaces 18, sheets and floating panels 24, a segment inside a control 8. Dots, switches and slider tracks are round.
- Spacing is `space.*`. Groups are 32 apart, a heading stands 12 above its content, cards in a row are 16 apart.
- Depth is a step in the ramp. No glow, no sheen, no gradient borders.

## The frame

**Wide screens (desktop, TV, handheld, tablet).** One bar on top, the same on every page, drawn straight on the canvas or on the stage's art with no background, border or line under it:

- Start: the folded Nightjar and its name, then **Games**, **Work** (only when the selected PC supports it), **PCs**, **Settings**.
- End: Search (a filled field with its shortcut on desktop, an icon button elsewhere), the PC picker (status dot, name, chevron), then Help and Quit on desktop as quiet icon buttons.
- A destination is an icon and a word, 48 high (40 on Android TV, where no finger has to hit it), corner 12. The current one is a neutral fill with full ink. No underline, no ruby.
- The bar is 72 high, 64 on Android TV. Content margins are 40 on desktop, `layout.safeTv` on a TV, 24 on a handheld. The page is centred and at most `layout.stageMaxWidth` wide.

**Phones.** The same four destinations in one bar across the bottom of every top-level page: full width, on the canvas with a hairline on top, an icon over a word. The current one has a neutral pill behind its icon and full ink. At the top of Games and Work: the PC picker at the start, Search at the end. A page below the top level (a game, a settings category) keeps the bar and has a back button at the top start.

One rule for Back everywhere: it closes the top layer and returns focus to what opened it.

## The stage

Games opens on the game to continue. The game page uses the same stage for its own game.

- **Wide art**, when the PC sends it, fills the stage from edge to edge and up behind the bar. It fades into the canvas at the bottom and, on wide screens, at the start side under the words. There is no frame around it and no box beside it.
- **Only a cover**: the cover's own blurred colours (the ambient) fill the stage, and the sharp cover stands at the end side, corner 12, one hairline rim.
- **No art**: the title's own tile takes the cover's place and its hue the ambient's.
- **Words** stand at the start side in one column: one status line ("Running on Studio PC" with a green dot, or the launcher and playtime), the title, one line of facts if there are any, then the actions. The actions sit directly under the title, never across the screen from it.
- **Actions**: one ruby button, Resume or Play, 52 high, and next to it one quiet More button. Favourite, Quit game and the rest are in More. The game page shows Favourite and Options beside Play as well.
- On a wide screen the stage takes a little over half of the window's height, and the first shelf is visible under it without scrolling. On a phone the art takes the upper 45%, the title and buttons overlap its fade, and the first shelf's covers are visible above the bottom bar.
- On a TV the stage follows focus once focus rests, cross-fading over `motion.ambient.ms`.
- Night fades to the night canvas, day to the day canvas with dark ink. The text zone stays inside `ambient.textZoneMaxLuma` at night and `day.ambient.textZoneMinLuma` by day.

**Shelves** stand on the canvas under the stage: a heading with its count in secondary ink beside it, covers 16 apart, each with its name under it (on a TV the stage names the focused one instead). Covers are 2:3 with one hairline rim and no card around them. The running game has a green dot and "Running" under its name. "See all" is a quiet chevron at the heading, not another tile.

**No games yet**: the PC's name, one sentence and the one action that helps (Refresh, or Add games on the PC), at the start side where the title would be. Never an empty page with a line in the middle.

### No-art tile

What an app without a cover shows, on Android (`NoArtTile`) and desktop (`cards.rs`). The console draws the same stone, so one title has one colour in both.

1. `h` is FNV-1a 32-bit over the title's lowercase UTF-8 bytes.
2. Hue: `n = ((h >>> 5) ^ h) % 8`, a gradient from `tile.pair<n>.top` at the top start to `tile.pair<n>.bottom` at the bottom end. White on either end keeps 4.5:1.
3. Facets: four large flat triangles meeting off-centre, two white at 10% and 5%, two black at 8% and 16%, placed by the next bits of `h`. The lower third stays dark enough for the name.
4. The name: white, Figtree 700, bottom start, inset `tile.insetScale`, size `tile.titleScale` of the width, at most three lines, stepping down once to `tile.titleMinScale`. Desktop and Big Picture show their icon as well.

## PCs

One surface per PC, corner 18, in a grid of at least 340 wide. A 56 square at the start holds the running game's cover, or the PC glyph on a control fill. Beside it stand the name and one status line. Under them the one action that fits the state, then settings and More as quiet icon buttons. No dividers.

| State | Line | Action |
|---|---|---|
| Running | green dot, game name | **Resume** (ruby), More |
| Online | green dot, "Online" | Open |
| Offline | grey dot, "Offline" | Wake, when the PC has a saved MAC |
| Not paired | lock, "Not paired" | Pair |

## Settings

- Wide: categories in a 240 column at the start with the search field above them, the chosen category at the end side, at most `layout.settingsMaxWidth` wide. Phone: the category list, then its page.
- A row that does nothing with the other main settings, or on this device, is not in the list. It fades in where it stands once it can act. A value changed by hand keeps its row, with the reason in one line, and search finds the rows that left this way. The rows under a switch that is off (the microphone's, the on-screen controls') come with it. A row leaves only where the pages for a PC, a game or a profile show it when they make it act; one that a running stream can make act stays with its reason. Only what is blocked for the moment (the PC is offline, a stream runs) stays disabled with its reason.
- The page is titled by its category. Beside the title a control names who the settings are for (all PCs and games, or one of them) and changes it.
- Rows stand on one surface per group: name, one line of help in secondary ink when the name is not enough, the control at the end. Rows are `size.rowHeight` or taller, 52 on Android TV, separators start at the text.
- A drop-down shows its value on a control fill, a switch is ruby when on, a slider always shows its value and steps with left and right.
- Preview cards illustrate only what words cannot (frame pacing, HDR, upscaling), drawn as small live vectors.

## Control Center

What opens over a stream: one row along the bottom, and behind its More a dock at the end side on everything wide, a bottom sheet on an upright phone (`control_center::placement`). It floats 12 from the edges with corner 24, opaque `surface.controlCenter.fill`, night in every theme.

The first page is one row at the bottom, and the dock or sheet opens behind its More:

- **Row**: Return to stream (ruby) in the exact middle, quick switches before it, Picture, Clipboard, More and the ways out after it. Icon over a short name, state under it. An upright phone has it in two short rows under the 16:9 picture, a phone on its side as two rails beside it.
- **Line over the row**: a mark, a word, frame rate, delay, codec and battery. The mark changes its shape with its color.
- **Picture** replaces the tiles with one slider, with Undo and Done after it.
- **More** is a grid of the modules, three to a row, each with what it says about the stream now.
- Nothing is painted beside these surfaces: no scrim, no blur of the whole screen. Labels and focus rings stand on the opaque fill, so a white game cannot weaken them.

- **Header**: the game's name and one line of live figures (frame rate, latency, codec) in secondary ink.
- **Modules** (Quick, Picture, Audio, Clips, PC, Controller, Guests, Power) are segments with a neutral selected fill on desktop and the grid behind More on Android. The triggers step through them. A module with nothing offered is not shown.
- **Tiles** make one even grid: two columns, `size.controlCenterCard` high, 8 apart. A tile left alone in its row spans both columns. Icon, short name, state under it. A tile that is on is `card.fillOn` with ruby ink and the word "On".
- **Rows** lead one level down and carry a chevron.
- **Footer**, the same under every module: Return to stream (ruby), then Disconnect (neutral) and Quit game (danger).
- Every action sits in exactly one module, and a PC feature shows only when the PC reports it (`control_center::Gates`, from `HostCapabilities`).
- Closing removes the window at once. The next frame costs what the frame before opening did.

What stays up during play (stats, hints, notices, keyboards) uses `surface.hud.*`: a flat translucent fill, no blur, no shadow.

## Work

Work shares the frame. The PC's name and status, then its sections as neutral segments. State is words with dots, not green pills. Disconnect is neutral, End workstation is danger, and the ruby is the action that continues work (Open, Restore, Save workspace). Workspaces are rows of one surface: the name and what it holds, Restore, then More for Update layout, Rename and Delete.

## First run, pairing, errors

- No PCs: "Looking for PCs on your network" with the scan running, found PCs as they appear, and Add PC. The scan stands still under reduced motion.
- Pairing: the PIN in four large tabular digits, the PC's name, one line saying where to enter it. On a phone a second tab scans the PC's QR code.
- Connecting follows the real stages and always offers Cancel. A failure says what happened, then the most useful action, then the details.

## Focus, hover, hints

- **Focus**: a ring in `focus.ringColor`, `focus.ringWidth` wide with a `focus.gap` gap, the same on every control and at least 3:1 against what it stands on. No halo, no scale.
- **Hover** lifts the fill one step. **Press** scales to `press.scale`.
- **Hints** follow the last input (`nightjar_policy::input_glyphs`): OK and Hold OK on a remote, the pad's own letters or shapes, Enter, F and Esc on a keyboard, none for touch and mouse. They stand in the page's bottom margin or inside the button they name. They never float over content.
- Haptics follow `nightjar_policy::ui_feedback_contract` and are off while a stream is on screen. A switch, a choice in a list and a fold share one touch; pairing and a game start have their own, and a wrong PIN or a failed pairing is felt as a no.

## Interface sounds

[Low and Calm](sounds/) is the default. Plugins can still choose Facet, Glass, Wood or Arcade. [design.py](sounds/design.py) rebuilds those four synthesized sets. Android and the SDL launcher (Windows, Linux, macOS, iOS and tvOS) embed the same 48 kHz mono 16-bit WAVs. LG only plays stream audio.

Sounds play only outside a stream, when the interface-sounds setting is on: `focus` moves focus, `confirm` presses a control, `back` closes a layer, `toggle` flips a switch, `snap` meets a grid line or guide, `reject` refuses an action, and `launch` starts a game. Focus cycles through four recordings in Low and Calm. All sets retain the four playback speeds and levels.

The finished `calm_*.wav` files are the masters. [Credits and original filenames](../app/src/main/assets/NOTICE-SOUNDS.txt). To match the masters, use the following processing order.

1. Decode to mono at 48 kHz. Change pitch by multiplying the sample rate by 2^(semitones/12), then resample to 48 kHz. Remove DC and trim to 0.3 ms before the first sample within 30 dB of peak (26 dB for focus and snap). Keep 8 ms after the last sample within 50 dB of peak, up to the trim limit. Apply a raised cosine fade in over 0.9 ms (0.6 ms for focus and snap) and fade out over the longer of the table value and 25% of the clip (35% for focus and snap).
2. Apply second-order high-pass and fourth-order low-pass Butterworth magnitudes, tilt around 1 kHz and a Gaussian bell in log frequency (width 1/Q octaves). Add reflections with a 28 ms exponential decay, filtered to 120–2400 Hz. For the impulse use NumPy `default_rng(303)`, starting at sample 120, every 17 samples through 67.2 ms. Add 0–11 samples of jitter, choose a random sign and uniform amplitude 0.4–1.0, then apply decay, filter and normalize to unit energy.
3. Trim again at −32 dB (−26 for focus and snap) and −56 dB at the tail. Fade in over 0.5 ms and out over the longest of 10 ms, 60% of the first fade value and 28% of the clip. Normalize the loudest 125 ms K-weighted window and round to signed 16-bit PCM. Focus gets a final 3 dB cut after quantization to keep sustained navigation quieter than Facet. The table gives final levels.

| Cue | Semitones | Trim / fade (ms) | Passband (Hz) | Tilt (dB/octave) | Bell (Hz, dB, Q) | Reflections (dB) | Frames | LUFS |
| --- | ---: | --- | --- | ---: | --- | ---: | ---: | ---: |
| focus 1–4 | −1 | 36/14, 40/16, 40/16, 38/15 | 70–3600 | −0.8 | 320, +1.5, 1 | −22 | 2304 | −42 |
| confirm | −1.5 | 185/45 | 65–4400 | −0.6 | 420, +1.5, 0.9 | −20 | 8253 | −28 |
| back | −2 | 205/50 | 65–3800 | −1.0 | 340, +1.5, 0.9 | −20 | 9438 | −30.5 |
| toggle | −1.5 | 130/30 | 75–4400 | −0.6 | — | −20 | 6777 | −29.5 |
| snap | −1 | 34/12 | 85–3800 | −0.6 | — | −22 | 2304 | −37.5 |
| reject | −2 | 195/50 | 55–2200 | −1.5 | 210, +2.5, 0.9 | −20 | 9173 | −29.5 |
| launch | −2 | 830/190 | 60–4400 | −0.8 | 350, +1.5, 0.8 | −18 | 38804 | −24.5 |

## Motion

Springs with mass 1 (`motion.<name>.stiffness`, `.ratio`) settle within 250 ms and retarget on every input. Only position and alpha animate. Launching waits for no animation. When a settings row comes or goes, the others glide to their places (`RowMotion` on Android). A game's cover glides from its card to its place on the game's page and back (`CoverGlide` on Android); it alone changes its size on the way. On the desktop a page and the Control Center fade in from a few points off their place (`ui/transition.rs`), and the Control Center fades out over the stream, which has its input back before that. High contrast skips that fade, so that the video never shows through a panel. With reduced motion everything is a short fade.

## Speed

| What | Budget |
|---|---|
| Feedback for any input | the next frame |
| Navigation | interruptible, at most `motion.navMaxMs` |
| Covers and ambients | decoded and baked off the main thread, no layout jump |
| Stream with the Control Center closed | no added layer or GPU work |

All surface tiers (`live`, `baked`, `solid`) are flat and opaque with zero blur. `nightjar_policy::glass_probe` still picks the tier; high contrast is always `solid`. On Android Home, dimmed covers and the stage draw without an offscreen layer, and moving focus touches two covers.

## Form factors

| | Frame | Game page | Control Center | Targets |
|---|---|---|---|---|
| Phone | bottom bar, PC picker and Search on top | stage, one column | bottom sheet | 48 |
| Handheld | top bar, compact | stage, two columns | compact dock | 48 |
| TV | top bar, 960 × 540 canvas | stage, two columns | dock | 72 lines of 1080 |
| Desktop | top bar | stage, two columns | dock | 48 |

`nightjar_policy::viewport_scale` turns the window, its density and the chosen interface size into layout numbers, the same on both apps. Stream resolutions are the steps of `nightjar_policy::resolution_scale`.

## Touch controller

The on-screen controller and its editor are on Android only. Every control is a dark disc with a light rim and a white glyph (`PadSkin70`, `pad.skin.*`), ruby while pressed, readable over bright frames at the chosen opacity. In the editor (`PadSnapGrid`, `pad.studio.*`) a control snaps to an 8 dp grid and to guides through the others, and the inspector docks on a surface that can be moved.

## Prototype

The [prototype](prototype/index.html) shows the layouts in a browser with local example data. It makes no host requests and saves nothing. From `client/design/prototype/`, with Node, Chrome and Python with Pillow:

```sh
npm ci
node tokens-css.mjs
node check-tokens.mjs
node shoot.mjs
python3 check-contrast.py
```

Set `CHROMIUM_EXECUTABLE` to use another Chromium. The checks cover text contrast (4.5:1, or 7:1 in high contrast), focus contrast (3:1), minimum targets, motion budgets, missing images and overflow. Keep the sample points in `check-contrast.py` aligned with each layout, run the full matrix before measuring, and look at the images in `shots/`.

- `?theme=day|oled`, `?hc=1`, `?motion=reduce`, `?lang=de|ja`, `?stress=1` and `?input=remote|pad` change the state.
- `shots/`, `tokens.css` and `node_modules/` are generated and ignored.
- `prototype/banner.html` is the README banner. Store and README images come from fixtures. Public text never claims first, only, fastest or most beautiful.

Ending a game is "Quit game" everywhere.
