#!/usr/bin/env bash
# Select or create an iOS or tvOS Simulator and start it for the smoke test.
# Appends SIM_UDID=<udid> to $GITHUB_ENV; invokes xcrun simctl boot on the chosen device.
set -euo pipefail

udid=$(python3 - "${1:-iphonesimulator}" <<'PY'
import json, subprocess, sys
sdk = sys.argv[1]
platform, device, model = {
    "iphonesimulator": ("iOS", "iPhone", "iPhone-16"),
    "appletvsimulator": ("tvOS", "Apple TV", "Apple-TV-4K-3rd-generation-4K"),
}[sdk]
sdk_ver = subprocess.check_output(
    ["xcrun", "--sdk", sdk, "--show-sdk-version"], text=True
).strip()
sdk_tag = f"{platform}-{sdk_ver.replace('.', '-')}"
data = json.loads(subprocess.check_output(
    ["xcrun", "simctl", "list", "devices", "available", "--json"], text=True
))

def pick_device(runtimes):
    for rt in runtimes:
        devs = [
            d for d in data["devices"].get(rt, [])
            if d.get("isAvailable") and device in d.get("name", "")
        ]
        # Prefer lighter non-Pro devices for faster CI Simulator boot.
        devs.sort(key=lambda d: (
            "Pro" in d["name"] or "Max" in d["name"] or "Plus" in d["name"],
            d["name"],
        ))
        if devs:
            sys.stderr.write(f"Selected simulator: {devs[0]['name']} ({rt})\n")
            return devs[0]["udid"]
    return None

available = [rt for rt in data["devices"] if platform in rt]
matched = [rt for rt in available if sdk_tag in rt]
older_first = sorted(rt for rt in available if rt not in matched)
udid = pick_device(matched + older_first)
if udid:
    print(udid)
    sys.exit(0)

runtimes = json.loads(subprocess.check_output(
    ["xcrun", "simctl", "list", "runtimes", "available", "--json"], text=True
))["runtimes"]
matching = [
    r for r in runtimes
    if r.get("platform") == platform or platform in r.get("name", "")
]
matching.sort(key=lambda r: (r.get("version") != sdk_ver, r.get("version", "")))
if not matching:
    raise SystemExit(f"No available {platform} Simulator runtime found")
runtime = matching[0]["identifier"]
sys.stderr.write(f"Creating simulator on {runtime}\n")
udid = subprocess.check_output([
    "xcrun", "simctl", "create", f"Nightjar-CI-{device}",
    f"com.apple.CoreSimulator.SimDeviceType.{model}", runtime,
], text=True).strip()
print(udid)
PY
)
echo "SIM_UDID=$udid" >> "$GITHUB_ENV"
echo "$(date -u +%H:%M:%S) Booting Simulator UDID: $udid"
xcrun simctl boot "$udid" || true
