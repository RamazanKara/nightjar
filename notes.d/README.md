# Release-note fragments (Nightjar)

Write `client/notes.d/<topic>.md`, one file per topic, instead of editing the release text or the fastlane changelogs, so parallel branches never conflict on them. A fragment has an English section, a list of short, user-facing bullets (no Markdown beyond the bullets, links or `**bold**`; the store changelog gets plain text). Release notes are English only; the app's own translations stay.

```markdown
## en
- The stream menu opens with a long press on the screen.
```

What Android users never see goes under `## desktop` instead of `## en`: it reaches the GitHub release text, not the store changelog and its 500 characters.

A merged pull request from a contributor (anyone but RamazanKara) always gets a fragment, written when the pull request is merged, whose bullet ends with the contributor's credit in bold:

```markdown
## en
- Dual screen shows a second PC screen on the device's other display. Thanks to **Umberto Marotta** (@umbertomarotta, #75).
```

`headline.md` is optional and no fragment: free text that opens the page of Nightjar's next beta, in one bold sentence and a few highlights. It never reaches a full release and goes with the fragments.

At release time, after bumping `versionName` and `versionCode` in `client/app/build.gradle`:

```powershell
python tools\nightjar_notes.py --out <scratch>\whats-new.md
```

writes the "What's new" draft and `client/fastlane/metadata/android/en-US/changelogs/<versionCode>.txt`, adds the version to the list software centers show for the Linux app (`client/protocol/desktop/packaging/linux/io.github.ramazankara.nightjar.metainfo.xml`), then deletes the fragments. Put the finalized 3-tier GitHub release notes under `## New in X.Y.Z` in `client/RELEASE_NOTES.md` (which `client/.github/workflows/release.yml` extracts automatically via `client/scripts/extract_release_notes.py`, falling back to the Play changelog only if absent) — put a `### Thank you!` section right after the summary (contributors, reporters and testers), never name the hardware we tested with, group bullets into **What's new**, **Fixes**, and a collapsed `<details><summary>Under the hood</summary>` block, keep contributor credits visible above the fold, and use full GitHub URLs whenever linking to Rubylight host issues/PRs. A `## de` section left in an older fragment is ignored. It fails, changing nothing, when a fragment has no English bullets, a changelog would exceed Google Play's 500 characters, or the changelog for that versionCode already exists (`--force` replaces it). `--keep` keeps the fragments. When the bullets are too long together for the store, `--changelog-en <file>` takes a hand-written store changelog instead (checked against the same limit). This README stays.
