#!/usr/bin/env bash
# Shared by the macOS and iOS checks and the Nightjar release jobs.
set -euo pipefail

# Use installed tools when present. Upgrading CMake from source alone took 23 minutes on Intel.
HOMEBREW_NO_INSTALL_UPGRADE=1 brew install cmake ninja pkg-config "$@"

# Homebrew's Meson builds a second Python on Intel runners and fails to
# link it over the image's Python. Expose only Meson to subsequent steps.
venv=$(mktemp -d "$RUNNER_TEMP/nightjar-meson.XXXXXX")
python3 -m venv "$venv"
cat > "$venv/requirements.txt" <<'REQUIREMENTS'
meson==1.12.1 --hash=sha256:930bc7542cbd9f57009e182fd014eba48cf1a0180a7b9006d2d32d8f168d8b02
REQUIREMENTS
"$venv/bin/python" -m pip install --disable-pip-version-check --only-binary=:all: --require-hashes -r "$venv/requirements.txt"
mkdir "$venv/tools"
ln -s "$venv/bin/meson" "$venv/tools/meson"
"$venv/tools/meson" --version
echo "$venv/tools" >> "$GITHUB_PATH"
