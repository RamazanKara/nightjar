#!/usr/bin/env bash
# Try each SDK even if the other fails, keeping the whole job red on any failure.
set -euo pipefail
sdk=$1 deploy=$2 arch=arm64
if [[ $sdk == *simulator ]]; then
    arch=$(uname -m)
    xcrun simctl bootstatus "${SIM_UDID:?}" -b
fi
status=0
for provider in tailscale zerotier; do
    echo "::group::$provider on $sdk"
    out=$(mktemp -d "$RUNNER_TEMP/$provider.XXXXXX")
    if python3 protocol/traverse/apple_networks.py "$out" --sdk "$sdk" --arch "$arch" \
        --deploy "$deploy" --provider "$provider"; then
        du -sk "$out"/Frameworks/* "$out"/Licenses/*
        if [[ $sdk == *simulator ]]; then
            xcrun simctl spawn "$SIM_UDID" "$out/network-smoke" || status=1
        fi
    else
        status=1
    fi
    echo "::endgroup::"
done
exit "$status"
