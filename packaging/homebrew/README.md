# Homebrew Cask for Nightjar

This folder holds the template (`Casks/nightjar.rb.in`) for publishing Nightjar to a self-hosted Homebrew tap (`RamazanKara/homebrew-tap`).

## Generating `Casks/nightjar.rb`

From the `client/` root (or the `RamazanKara/nightjar` repository root):

```sh
python3 scripts/gen_homebrew_cask.py \
  --version 7.4.0 \
  --sha256sums path/to/SHA256SUMS-7.4.0.txt \
  --out path/to/homebrew-tap/Casks/nightjar.rb
```

You can also pass `--universal-dmg` (computes the SHA-256 directly from `nightjar-desktop-<version>-macos-universal.dmg`) or `--sha256-universal`. For older split-archive releases, `--arm64-zip` / `--x86_64-zip` and `--sha256-arm64` / `--sha256-x86_64` remain supported. The release workflow (`release.yml`) automatically generates `Casks/nightjar.rb` from the universal `.dmg`, uploads it as a `homebrew-cask` workflow artifact whenever the universal macOS build succeeds, and pushes it to `RamazanKara/homebrew-tap` on stable releases when the `HOMEBREW_TAP_TOKEN` repository secret (a fine-grained PAT with `Contents: Read and write` on `RamazanKara/homebrew-tap`) is configured.

## Installing from `RamazanKara/homebrew-tap`

macOS users can install and update Nightjar with:

```sh
brew tap ramazankara/tap
brew install --cask --no-quarantine ramazankara/tap/nightjar
brew upgrade --cask --no-quarantine nightjar
```

The cask says `auto_updates true`: Nightjar's own **Update now** replaces the app in place, which
Homebrew then leaves to it. A plain `brew upgrade` skips such a cask; naming it, as above, or
`--greedy` still upgrades it through Homebrew.

`brew uninstall --zap --cask nightjar` also removes Nightjar's USB helper, when one was installed
(the launchd job `io.github.ramazankara.nightjar.usb-helper` and its three files under `/Library`,
see [sharing](../../docs/sharing.md)); Homebrew asks for the password for that. A plain uninstall
or an upgrade leaves the helper and the devices it was allowed.

## Signing and official `homebrew-cask`

Nightjar's macOS release builds currently use an ad-hoc signature and are not notarized with an Apple Developer ID certificate. Because macOS Gatekeeper blocks quarantined unsigned/ad-hoc apps, users installing from a self-hosted tap need `--no-quarantine` (or `xattr -dr com.apple.quarantine /Applications/Nightjar.app`). Official `homebrew-cask` requires Apple Developer ID signing and notarization (at least for Apple Silicon); once Nightjar ships notarized macOS builds, the same cask definition without the quarantine caveat can be submitted upstream.
