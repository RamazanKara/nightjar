# Copy one file, change it, open a pull request

A Nightjar plugin is one small text file called `plugin.json`. Nightjar makes all the pictures for you. You choose colors and arrange parts that Nightjar already knows how to draw. You can make and submit one in a browser. Nightjar ships reviewed plugins with the app and uses them offline.

## Start with an example

1. Sign in to GitHub and choose **Fork** on [Rubylight](https://github.com/RamazanKara/Rubylight). This gives you a copy where you can edit files. In your copy, open the branch menu and create a branch for your look.
2. Open [Showcase](showcase/plugin.json) in another tab and copy the raw text. In your branch, open `client/plugins`, choose **Add file** then **Create new file**. Enter `my-look/plugin.json` to create the folder and file together. Replace `my-look` with your own short id. To work on your computer instead, choose **Code** then **Download ZIP** and unpack it to get the whole folder.
3. Paste the text. Keep the quotes around words, put a comma between entries and leave the last entry without a comma. Change `id` to the folder name and give the look your own name, author, summary and description. Remove Showcase’s `idea` entry, which thanks the person behind that look. Also remove its `texts` section and its preceding comma until you have translations for your own words. Try changing one color or one row first.
4. Save with **Commit changes**. On your fork choose **Contribute** then **Open pull request**. Check that the destination is Rubylight’s main branch and that only your `plugin.json` changed. Give the request a title and briefly explain who would enjoy the look. GitHub has [instructions for opening a pull request from a fork](https://docs.github.com/en/pull-requests/how-tos/create-pull-requests/creating-a-pull-request-from-a-fork).
5. Pull requests start no automatic checks on GitHub. Run the [optional local check](#optional-local-check) if you can and share what you tried in the pull request; the maintainer checks and renders your look together with the branch it is merged into.

Submit just one `plugin.json`. Pictures and other files are refused. To update an existing plugin, edit its file in place and raise `version`. **Never change a plugin’s id or rename its folder after the first merge.** Nightjar uses that id to remember a player’s choice.

## What you can change

The [schema](schema.json) gives editors the exact choices and a hint for each field. Keep the file within 16,384 UTF-8 bytes. Leave out links, paths, commands, markup, fonts and other files. Use original names without brands or game titles. Use `CC0-1.0` only for work you can dedicate to everyone.

| Field | What it does |
| --- | --- |
| `format`, `version`, `needs` | Keep format 1. Start the version at 1. Leave out `needs` unless the look requires a particular version of the parts list. |
| `id` | Start with a lowercase English letter. Use up to 32 lowercase letters, digits and hyphens. The names `own` and `nightjar` are reserved. |
| `name`, `author`, `idea` | Give the look a name of up to 32 characters. Your name and an optional credit for someone’s idea can each use 48. Ask before crediting someone. |
| `summary`, `description`, `best` | Write one short line of up to 100 characters and explain the design in up to 420. Pick suitable devices from `phone`, `tablet`, `handheld`, `desktop` and `tv`. |
| `palettes` | Offer one to six color sets. Each gets a unique id and a name of up to 24 characters. The first is selected initially. |
| `night`, `day` | Every palette needs a dark set. A light set is optional. Write colors with six hex digits, like `#CE1E49`. |
| `canvas`, `surface`, `control`, `selected` | These paint the page, cards, buttons and selected items. Keep them dark enough for white at 10:1 at night and light enough for black at 13.5:1 by day. |
| `text`, `quiet`, `accent` | Make the main text easy to read. A contrast of 7:1 means the lighter color must be much brighter than the darker one. Secondary text needs 4.5:1 and highlights need 3:1 against the page and cards. The check suggests replacement colors. |
| `shape` | Set corner radii for `control` and `cover` from 0 to 26, and for `surface` from 0 to 32. Controls also accept `round`. Set `line` from 0 to 2 for the border. |
| `space` | Choose `compact`, `regular` or `roomy` spacing. Buttons keep their minimum size. |
| `type` | For `titles` and `text` choose `figtree`, `system`, `serif`, `rounded`, `mono` or `pixel`. Nightjar uses the system face for languages a font cannot display. |
| `background.kind` | Use `plain` for one color, `glow` for a soft gradient or `floor` for a lit grid. |
| `to`, `toNight`, `ink` | End the gradient at `to` by day and `toNight` by night. A missing end uses the page color. Grid lines use `ink` at a fixed opacity. Nightjar checks text against the color you see through the lines. |
| `focus` | Set the outline `ring` to `text` or `accent`. Set `grow` from 1 to 1.06 for up to 6% enlargement on focus. |
| `motion`, `sounds` | Choose `regular`, `calm`, `quick` or `none` for motion, and `calm` (default), `facet`, `glass`, `wood` or `arcade` for sounds. |
| `home.stage`, `game.stage` | Use `side` for words over a picture, `center` for a large central Play button, `beside` for art next to text or `line` for a compact heading. Home also accepts `foot` for full-page artwork with Play at the lower left. |
| `picture`, `at`, `panel` | Choose `wide`, `cover` or `square` art. Place it at the `start` or `end` of the row. Set `panel` to `true` for a separate panel. |
| `facts`, `bar` | Show facts as a `line`, `chips`, `tiles` or a `table`, or choose `none`. The navigation bar stays `visible` except on TV, where it can be `hidden` until the player presses Up. |
| `home.about`, `home.rows` | Set `about` to `true` for a description. Order rows using `recent` for recent games, `favourites` for saved favourites, `stores` for store groups, `yours` for current games and favourites in one row (on Android without the favourites), `all` for all games (a grid under a `center` stage, except on Android) or `library` for the library view. Empty favourites stay hidden. |
| `home.library`, `covers`, `names` | Show games in `rows`, a `grid` or a `list`. Choose `poster`, `wide` or `square` covers and put names `under` or `over` the art. `wide` is for rows: except on Android a grid then has `poster` covers with the names under them. |
| `game.blocks` | Order `stream` for streaming controls, `about` for the description, `ratings` for scores, `time` for how long it takes to finish and `alike` for similar games already in the library. |
| `phone`, `tablet`, `desktop`, `tv` | Replace only the fields that differ on that device. See `game.tv.bar` in Showcase. You can also put a device at the top level, as in `"tv": {"space": "roomy"}`. |
| `texts` | Translate the summary, description and palette names by id under a language such as `texts.de`. Missing words appear in English. |

Other language keys are `es`, `fr`, `it`, `ja`, `ko`, `pl`, `pt_br`, `ru`, `tr`, `uk`, `vi`, `zh_hans` and `zh_hant`. Player choices for the library, contrast, OLED, motion and sound take priority. Older readers ignore unknown fields. The submission check is stricter so a typo cannot ship by accident.

### One row over artwork

Panorama uses `home.stage` set to `foot`. The artwork follows the cover you stop on. Play starts selected and the TV bar stays visible. The navigation and controls use the text colours. The selected palette colours the shading over the artwork, menus and other pages.

With an ungrouped library in `rows`, this stage replaces the individual `home.rows` with one scrolling row. The switch appears when there are favourites. The grid button opens All games when the row runs past the edge. A short screen keeps the controls close to the covers, and a narrow one gives the switch its own line. Half open, several rows can fit in the games half.

Choose `poster` for tall 2:3 covers throughout Panorama, including All games and Search. The other shapes use square frames in this row. The row omits captions and keeps spoken names and titles on tiles without artwork. Other pages use `names` as usual. Keep `rows` in the file for older readers, which use the `side` stage when they encounter `foot`.

## What Nightjar does for every screen

You choose the parts. Nightjar places them by the width and height the page really has, never by the name of the device. Every look keeps these rules, so you cannot break them and need no extra fields:

- **One edge.** The picture, the title, the rows, their headings and the buttons share one margin on the left and one on the right. The bar uses the same two lines.
- **One grid.** Home, All games and Search use the same columns, except for the smaller covers in the scrolling row on a `foot` stage. A cover keeps its size when a screen gets wider and more columns appear. The first row of games shows whole under the stage wherever there is room for both. A `wide` picture at the end of the line begins where a cover under it does. On a game's page the picture, the third fact box and the second column begin at the same place.
- **Whole covers.** Printed names stay on the cover. In a `square` or `wide` frame a tall cover stands whole in front of a soft copy of itself.
- **Names end at a word.** Under a small cover a name has two lines, under a larger one it has one. All names in a row are equally high, also in German and with letters at 200%.
- **Play first.** Play is on the first screen without scrolling, down to the small outside screen of a flip phone. On narrow pages it is as wide as the page and within reach of a thumb. A `line` stage stands right above the destinations there.
- **One line of facts.** With a `center` stage on both pages and `tiles` a game’s page opens on its art, its name, Play and one line of facts. The rest is one screen lower. On Android the page stays in one piece.
- **Foldables.** Opened, a stage puts its picture next to the words. Half open, the stage has one half and the games have the other. Nothing stands on the fold, and dialogs keep to one half. Folding, turning or splitting the screen keeps the game you were at.
- **One way with the keys.** Up leads from any game to Play and on to the navigation, Down comes back to the same game. Left and Right stay in their row.
- **The game you are at.** On a `center` or `foot` stage the artwork is the ground of the whole page, so it turns to the game the player stops at. The other stages keep the game to continue. Small artwork is never blown up: it fades into its own colours.
- **Clear edges.** Nothing you can press is under the status bar, the taskbar, the navigation buttons or the camera.

A look feels at home everywhere when it has one clear idea and few parts. Check it on `phone` and `tablet` first. Most ideas that need a field for one device get better with one part less.

## Optional local check

Only the local check needs Python 3, the packages listed below and the [Rust toolchain](https://rustup.rs/). In a terminal at the repository root, run these commands with your id. To try the look while editing, start the desktop app with `nightjar --plugin client/plugins/my-look`. Pebble’s file from [v8.3.1](https://github.com/RamazanKara/Rubylight/blob/v8.3.1/client/plugins/pebble/plugin.json) still works as your own look.

```sh
python3 -m pip install -r tools/requirements-plugin.txt
python3 client/scripts/plugin.py check my-look --artifacts previews
```

Open `previews/my-look` to see the 48 pictures. The check renders Home and the game page in four layouts, by day and night, in English, German at 130% and Japanese. It uses Nightjar’s [invented games](../app/src/debug/java/com/limelight/demo/DemoConsole.java) and [demo covers](../scripts/demo/). Keep these pictures out of your pull request.

## For maintainers

After deciding to merge, run `python3 client/scripts/plugin.py shots my-look` and commit the generated `shots` folder separately. It contains 16 English WebPs and a stamp of the recipe with LF line endings. Each picture fits within 640 pixels and 15,300 bytes. The build allows 245 KB per folder and 3 MB for the whole catalog, including up to 1.5 MB for the five original plugins and Nightjar’s own look.

Use `shots own` for Nightjar’s built-in look or `shots --all` for a batch. To reuse a local build from this same revision, set `NIGHTJAR_PLUGIN_RENDERER` to the absolute path of the desktop UI test binary and `NIGHTJAR_PLUGIN_CHECKER` to the absolute path of the policy’s `plugin_check` example. CI always builds from source.

[RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) and Nightjar are GPL-3.0-only. The five included recipes are CC0-1.0.
