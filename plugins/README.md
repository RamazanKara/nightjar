# Make a Nightjar plugin

A plugin is one small text file. You choose colors and arrange parts that Nightjar already knows how to draw. You can make and submit one in a browser. Nightjar ships reviewed plugins with the app and uses them offline.

## Start with an example

1. Sign in to GitHub and choose **Fork** on [Rubylight](https://github.com/RamazanKara/Rubylight). This gives you a copy where you can edit files. In your copy, open the branch menu and create a branch for your look.
2. Open [Showcase](showcase/plugin.json) in another tab and copy the raw text. In your branch, open `client/plugins`, choose **Add file** then **Create new file**. Enter `my-look/plugin.json` to create the folder and file together. Replace `my-look` with your own short id. To work on your computer instead, choose **Code** then **Download ZIP** and unpack it to get the whole folder.
3. Paste the text. Keep the quotes around words, put a comma between entries and leave the last entry without a comma. Change `id` to the folder name and give the look your own name, author, summary and description. Remove Showcase’s `texts` section and its preceding comma until you have translations for your own words. Try changing one color or one row first.
4. Save with **Commit changes**. On your fork choose **Contribute** then **Open pull request**. Check that the destination is Rubylight’s main branch and that only your plugin folder changed. Give the request a title and briefly explain who would enjoy the look. GitHub has [instructions for opening a pull request from a fork](https://docs.github.com/en/pull-requests/how-tos/create-pull-requests/creating-a-pull-request-from-a-fork).
5. The **Nightjar plugin submission** check runs automatically once GitHub allows the workflow to run. The first run without previews reports the missing `shots` folder. Open the workflow run, download the **plugin-renders** artifact and unzip it. Look through the previews and [upload](https://docs.github.com/en/repositories/working-with-files/managing-files/adding-a-file-to-a-repository) its `shots` folder into your plugin folder on the same branch. Commit again to rerun the check. Repeat this step after any change to the text file.

Use one folder per pull request. To update an existing plugin, edit its file in place, raise `version` and refresh the pictures. **Never change a plugin’s id or rename its folder after the first merge.** Nightjar uses that id to remember a player’s choice.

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
| `text`, `quiet`, `accent` | Main text needs 7:1 contrast and secondary text 4.5:1. The highlight needs 3:1 against page and cards. The check lists colors that would need a correction. |
| `shape` | Set corner radii for `control` and `cover` from 0 to 26, and for `surface` from 0 to 32. Controls also accept `round`. Set `line` from 0 to 2 for the border. |
| `space` | Choose `compact`, `regular` or `roomy` spacing. Buttons keep their minimum size. |
| `type` | For `titles` and `text` choose `figtree`, `system`, `serif`, `rounded`, `mono` or `pixel`. Nightjar uses the system face for languages a font cannot display. |
| `background.kind` | Use `plain` for one color, `glow` for a soft gradient or `floor` for a lit grid. |
| `to`, `toNight`, `ink` | End the gradient at `to` by day and `toNight` by night. A missing end uses the page color. Grid lines use `ink` at fixed opacity. All three are background colors and must keep the text readable. |
| `focus` | Set the outline `ring` to `text` or `accent`. Set `grow` from 1 to 1.06 for up to 6% enlargement on focus. |
| `motion`, `sounds` | Choose `regular`, `calm`, `quick` or `none` for motion, and `facet`, `glass`, `wood` or `arcade` for sounds. |
| `home.stage`, `game.stage` | Use `side` for words over a picture, `center` for a large central Play button, `beside` for art next to text or `line` for a compact heading. |
| `picture`, `at`, `panel` | Choose `wide`, `cover` or `square` art. Place it at the `start` or `end` of the row. Set `panel` to `true` for a separate panel. |
| `facts`, `bar` | Show facts as a `line`, `chips`, `tiles` or a `table`, or choose `none`. The navigation bar stays `visible` except on TV, where it can be `hidden` until the player presses Up. |
| `home.about`, `home.rows` | Set `about` to `true` for a description. Order rows using `recent` for recent games, `favourites` for saved favourites, `stores` for store groups, `yours` for current games, `all` for all games or `library` for the library view. Empty favourites stay hidden. |
| `home.library`, `covers`, `names` | Show games in `rows`, a `grid` or a `list`. Choose `poster`, `wide` or `square` covers and put names `under` or `over` the art. |
| `game.blocks` | Order `stream` for streaming controls, `about` for the description, `ratings` for scores, `time` for how long it takes to finish and `alike` for similar games already in the library. |
| `phone`, `tablet`, `desktop`, `tv` | Replace only the fields that differ on that device. See `home.tv.bar` in Showcase. You can also put a device at the top level, as in `"tv": {"space": "roomy"}`. |
| `texts` | Translate the summary, description and palette names by id under a language such as `texts.de`. Missing words appear in English. |

Other language keys are `es`, `fr`, `it`, `ja`, `ko`, `pl`, `pt_br`, `ru`, `tr`, `uk`, `vi`, `zh_hans` and `zh_hant`. Player choices for the library, contrast, OLED, motion and sound take priority. Older readers ignore unknown fields. The submission check is stricter so a typo cannot ship by accident.

## Optional local check

Only the local check needs Python 3, the packages listed below and the [Rust toolchain](https://rustup.rs/). In a terminal at the repository root, run these commands with your id. To try the look while editing, start the desktop app with `nightjar --plugin client/plugins/my-look`.

```sh
python3 -m pip install -r tools/requirements-plugin.txt
python3 client/scripts/plugin.py shots my-look
python3 client/scripts/plugin.py check my-look
```

`shots` automatically uses Nightjar’s [invented games](../app/src/debug/java/com/limelight/demo/DemoConsole.java) and [demo covers](../scripts/demo/) to keep real game titles and logos out of pull requests. The check renders Home and the game page in four layouts, by day and night, in English, German at 130% and Japanese. The generator fits each of the 16 English WebP previews within 640 pixels and 15 KiB. The submission check compares them with fresh pictures and rejects any file above 40 KiB. Keep `plugin.sha256` with them in `shots`.

Maintainers can use `shots own` for Nightjar’s built-in look or `shots --all` then `check --all` for a batch. To reuse a local build from this same revision, set `NIGHTJAR_PLUGIN_RENDERER` to the absolute path of the desktop UI test binary and `NIGHTJAR_PLUGIN_CHECKER` to the absolute path of the policy’s `plugin_check` example. CI always builds from source.

[RamazanKara’s Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) and Nightjar are GPL-3.0-only. The five included recipes are CC0-1.0.
