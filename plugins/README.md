# Make a Nightjar plugin

A plugin is a small JSON file. Nightjar draws the pages and plays the sounds. Reviewed plugins ship with the apps and work offline. The pictures here are previews of those pages. They never become artwork in the theme.

1. Copy the [Showcase recipe](showcase/plugin.json) into a new folder under `client/plugins`. Use the same id for that folder and the file's `id`. Pick an original name without brands or game titles. Add your author name and use `CC0-1.0` only for work you can dedicate to everyone.
2. Follow [format 1, parts 1](schema.json). Change one thing at a time. Start the desktop app with `nightjar --plugin client/plugins/my-look` to try your changes locally.
3. In a Python environment with Pillow and jsonschema installed, run the commands below from the repository root with the usual Nightjar Rust toolchain. The first draws the pictures. Run it again after every edit, including translation changes. The second checks the submitted files and renders the test cases again.
4. Open one pull request adding only the new folder. Reviewers see the English, large German and Japanese renders as check artifacts. They check the name, authorship, readability, and the look on each form.

```sh
python3 -m pip install -r tools/requirements-plugin.txt
python3 client/scripts/plugin.py shots my-look
python3 client/scripts/plugin.py check my-look
```

`shots` automatically uses Nightjar’s [invented games](../app/src/debug/java/com/limelight/demo/DemoConsole.java) and [demo covers](../scripts/demo/) to keep real game titles and logos out of pull requests.

## Write the file

Keep `plugin.json` within 16,384 UTF-8 bytes. Ids start with a lowercase ASCII letter and contain up to 32 lowercase letters, digits and hyphens. `own` and `nightjar` are reserved. Start `version` at 1. Set `needs` only when your plugin depends on a specific version of the parts list. Older clients ignore unknown fields and keep their own part for a name they don't know. The submission check is stricter so a typo cannot ship by accident.

Use plain words. Names fit in 32 characters, authors and idea credits in 48, summaries in 100, descriptions in 420 and color names in 24. Use `texts.de`, for example, to supply `summary`, `description` and a `palettes` object mapping palette ids to translated names. The other language keys are `es`, `fr`, `it`, `ja`, `ko`, `pl`, `pt_br`, `ru`, `tr`, `uk`, `vi`, `zh_hans` and `zh_hant`. Missing words appear in English. Leave out links, paths, commands, markup, fonts and other files.

Give each of the one to six palettes a unique id, a name and a night set. A day set is optional. Use six-digit hex colors. Keep all four backgrounds dark enough for white at 10:1 at night, light enough for black at 13.5:1 by day. Text needs 7:1 and quiet text 4.5:1 against all four. The accent needs 3:1 against the canvas and surface. The check lists any colors Nightjar would have to move. Fix those in the recipe.

Use `phone`, `tablet`, `desktop` or `tv` on a group to replace individual fields, as in Showcase's `home.tv.bar`. You can also put a form at the top level, for example `"tv": {"space": "roomy"}`. A player's own View, contrast, motion and sound choices take priority.

The renderer checks all four forms, day and night, Home and the game page, with English, German at 130% and Japanese in the system face. It packs 16 English WebP previews under `shots/`, up to 40 KiB each, plus `plugin.sha256`. Keep the generated files together. For maintainers, `shots own` generates Nightjar's built-in previews.

[RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly Butterpollo) and Nightjar are GPL-3.0-only. The five included recipes are CC0-1.0.

For a local batch, use `shots --all` then `check --all`. To reuse a build from this same revision, set `NIGHTJAR_PLUGIN_RENDERER` to the absolute path of the desktop UI test binary and `NIGHTJAR_PLUGIN_CHECKER` to the absolute path of the policy's `plugin_check` example. CI always builds from source.
