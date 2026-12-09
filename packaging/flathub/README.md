# Upstream Flathub Submission Kit (`io.github.ramazankara.nightjar`)

Nightjar already publishes a self-hosted Flatpak OSTree repository on GitHub Pages (`https://ramazankara.github.io/nightjar/flatpak/repo/`) for automatic updates in Steam Deck Discover and `flatpak update`. Submitting to [Flathub](https://flathub.org) is a separate step because Flathub requires open-source (GPL-3.0) apps to be built **offline from source** on Flathub's own build servers rather than repackaging prebuilt GitHub release tarballs.

## Signing the self-hosted Flatpak OSTree repository (GitHub Actions secrets)

SteamOS Discover rejects unsigned `.flatpakref` remotes. To let `.github/workflows/release.yml` sign both the GitHub Pages OSTree repository and `nightjar.flatpakref`/`.flatpakrepo`, configure two repository secrets on `RamazanKara/nightjar`:

- `FLATPAK_GPG_KEY_ID`: full key fingerprint (40 hex characters) of the dedicated signing key.
- `FLATPAK_GPG_KEY_B64`: single-line Base64 encoding of the exported private key (`gpg --export-secret-keys`).

Generate and upload a dedicated passwordless signing key in an isolated temporary keyring (leaving your personal GPG keyring untouched):

```sh
export GNUPGHOME="$(mktemp -d)"
chmod 700 "$GNUPGHOME"

gpg --batch --passphrase '' --quick-generate-key \
  "Nightjar Flatpak Release Signing <flatpak@nightjar.invalid>" rsa4096 sign never

KEY_ID="$(gpg --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')"
echo "FLATPAK_GPG_KEY_ID=$KEY_ID"

# Upload both secrets directly with GitHub CLI (or copy-paste into Settings -> Secrets -> Actions):
gh secret set FLATPAK_GPG_KEY_ID -R RamazanKara/nightjar --body "$KEY_ID"
gpg --export-secret-keys "$KEY_ID" | base64 | tr -d '\n' \
  | gh secret set FLATPAK_GPG_KEY_B64 -R RamazanKara/nightjar

# Optional: back up the exported key offline before removing the temporary keyring.
rm -rf "$GNUPGHOME"
```

When either secret is unset, `.github/workflows/release.yml` emits a `::warning::` annotation and a step-summary notice so unsigned releases never slip through silently.

## What is already ready

- **App ID & reverse-DNS ownership:** `io.github.ramazankara.nightjar` (matches `https://github.com/RamazanKara/nightjar`; verify domain ownership in Flathub's submission flow via the GitHub repo).
- **AppStream metainfo:** `protocol/desktop/packaging/linux/io.github.ramazankara.nightjar.metainfo.xml` already includes `<id>`, `<metadata_license>CC0-1.0</metadata_license>`, `<project_license>GPL-3.0-only</project_license>`, `<developer>`, `<launchable>`, `<url>` entries, `<content_rating type="oars-1.1"/>`, `<recommends>`/`<supports>` input controls, 3 screenshots, and `<releases>`.
- **Desktop entry & icons:** `protocol/desktop/packaging/linux/io.github.ramazankara.nightjar.desktop` and hicolor PNG icons (`256x256`).
- **Architecture manifest:** `flathub.json` restricts Flathub builds to `x86_64` and `aarch64`.

## Steps to open the `flathub/flathub` PR

1. **Fork `flathub/flathub`** and create a branch from `new-pr` named `io.github.ramazankara.nightjar`.
2. **Generate offline Cargo sources** from `protocol/Cargo.lock` using `flatpak-cargo-generator` (from `flatpak/flatpak-builder-tools`):
   ```sh
   python3 flatpak-cargo-generator.py protocol/Cargo.lock -o cargo-sources.json
   ```
3. **Author `io.github.ramazankara.nightjar.yml`** (source-build manifest, not the tarball wrapper in `protocol/desktop/packaging/linux/flatpak/io.github.ramazankara.nightjar.yml.in`):
   - `runtime: org.freedesktop.Platform`, `runtime-version: '25.08'`, `sdk: org.freedesktop.Sdk`
   - `sdk-extensions: [org.freedesktop.Sdk.Extension.rust-stable, org.freedesktop.Sdk.Extension.llvm19]` (or the runtime's matching LLVM extension for `libclang` / `bindgen`)
   - Declare all build-time inputs as explicit manifest `sources:` (no network access is available during Flathub builds):
     - `RamazanKara/nightjar` at the release tag (with `protocol/vendor/sdl3-src/SDL` submodule pinned by commit)
     - `cargo-sources.json` (plus `.cargo/config.toml` pointing at `cargo/vendor`)
     - Pinned `ffmpeg` and `dav1d` source tarballs (versions & SHA-256 from `.github/workflows/release.yml` and `protocol/desktop-media/ffmpeg-deps-linux.sh`)
     - Pinned `PyroWave` + `Rubylight` patch files (commit & patches from `protocol/desktop-media/pyrowave-sdk.pin` and `scripts/build-pyrowave-sdk.sh`)
   - Copy `finish-args` directly from `protocol/desktop/packaging/linux/flatpak/io.github.ramazankara.nightjar.yml.in`.
4. **Add `flathub.json`** from this directory alongside the manifest.
5. **Run Flathub's linter and offline build locally on Linux:**
   ```sh
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest io.github.ramazankara.nightjar.yml
   flatpak-builder --force-clean --sandbox --user --install --install-deps-from=flathub --repo=repo builddir io.github.ramazankara.nightjar.yml
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo repo
   ```
6. **Document sandbox permissions in the PR description:** Flathub reviewers expect brief justification for:
   - `--device=all`: required for gamepads (evdev/hidraw), VA-API/Vulkan GPU decode, and optional USB forwarding.
   - `--filesystem=xdg-download`: saving host file transfers into the user's Downloads folder.
   - `--filesystem=xdg-run/gamescope-0:ro`: Steam Deck Game Mode HDR Vulkan WSI layer socket (same pattern as Flathub's Lutris).
   - `--system-talk-name=org.freedesktop.{login1,NetworkManager,RealtimeKit1}`: power menu, link/Wi-Fi diagnostics, and real-time stream thread priority.
7. **Open the PR against `flathub/flathub` branch `new-pr`** and wait for `flathubbot` build + reviewer approval. Once accepted, Flathub provisions `flathub/io.github.ramazankara.nightjar` where future tags can be updated via PRs or Flathub External Data Checker (`x-checker-data`).
