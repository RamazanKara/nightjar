#!/usr/bin/env bash
# Wait for the booted iOS Simulator, install and launch Nightjar.app, verify liveness and that iOS can start its
# widget, and capture a screenshot.
# Expects SIM_UDID, SIM_TRIPLE, and RUNNER_TEMP; runs from the protocol working directory.
set -euo pipefail

udid="$SIM_UDID"
echo "$(date -u +%H:%M:%S) Waiting for Simulator boot ($udid)..."
xcrun simctl bootstatus "$udid" -b
echo "$(date -u +%H:%M:%S) Installing Nightjar.app..."
since=$(date '+%Y-%m-%d %H:%M:%S')
app_path="target/$SIM_TRIPLE/debug/Nightjar.app"
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  app_path="$CARGO_TARGET_DIR/$SIM_TRIPLE/debug/Nightjar.app"
fi
# iOS keeps what it knows of an app it already has and may not start its widget again.
xcrun simctl uninstall "$udid" io.github.ramazankara.nightjar.ios || true
xcrun simctl install "$udid" "$app_path"
if [[ ${RUBYLIGHT_NETWORK_SDKS:-0} == 1 ]]; then
  app=$(xcrun simctl get_app_container "$udid" io.github.ramazankara.nightjar.ios app)
  xcrun simctl spawn "$udid" "$app/nightjar" --check-private-networks
fi
echo "$(date -u +%H:%M:%S) Launching io.github.ramazankara.nightjar.ios..."
xcrun simctl launch "$udid" io.github.ramazankara.nightjar.ios >"$RUNNER_TEMP/launch.txt" </dev/null
launch_out=$(cat "$RUNNER_TEMP/launch.txt")
echo "$(date -u +%H:%M:%S) $launch_out"
pid=$(echo "$launch_out" | awk -F': ' '{print $2}' | tr -d '[:space:]')
sleep 6
alive=1
if [ -n "$pid" ] && ! ps -p "$pid" >/dev/null 2>&1; then
  alive=0
fi
data_dir=$(xcrun simctl get_app_container "$udid" io.github.ramazankara.nightjar.ios data || true)
if [ -n "$data_dir" ]; then
  find "$data_dir" -maxdepth 4 -name 'nightjar*.log' -exec sh -c 'echo "=== $1 ==="; tail -n 80 "$1"' _ {} \;
fi
if [ "$alive" -ne 1 ]; then
  echo "::error::Nightjar simulator process $pid exited prematurely"
  xcrun simctl spawn "$udid" log show --last 2m --predicate 'process == "nightjar"' --style compact 2>/dev/null | tail -n 80 || true
  for f in ~/Library/Logs/DiagnosticReports/*nightjar* ~/Library/Logs/DiagnosticReports/*Nightjar*; do
    [ -f "$f" ] && { echo "=== $f ==="; head -n 120 "$f"; }
  done
  xcrun simctl shutdown "$udid" || true
  exit 1
fi
# iOS asks a new app's extension for its widgets once the app has been opened. chronod logs each one it gets, and
# nothing when the extension crashes at launch, which a build, its signature and an install do not show.
echo "$(date -u +%H:%M:%S) Waiting for iOS to load the widget..."
widget=io.github.ramazankara.nightjar.ios.widget
found=0
for _ in $(seq 30); do
  answers=$(xcrun simctl spawn "$udid" log show --start "$since" --style compact --predicate \
    "process == \"chronod\" AND eventMessage CONTAINS \"$widget] Found:\" AND eventMessage CONTAINS \"NightjarQuickPlay\"" \
    2>/dev/null || true)
  if [[ $answers == *NightjarQuickPlay* ]]; then
    found=1
    break
  fi
  sleep 3
done
if [ "$found" -ne 1 ]; then
  echo "::error::iOS could not load the Nightjar widget"
  xcrun simctl spawn "$udid" log show --start "$since" --style compact --predicate \
    "process == \"NightjarWidget\" OR (process == \"chronod\" AND eventMessage CONTAINS \"$widget\")" 2>/dev/null | tail -n 80 || true
  for f in ~/Library/Logs/DiagnosticReports/NightjarWidget*; do
    [ -f "$f" ] && [ "$(stat -f %m "$f")" -ge "$(date -j -f '%Y-%m-%d %H:%M:%S' "$since" +%s)" ] &&
      { echo "=== $f ==="; head -n 120 "$f"; break; }
  done
  xcrun simctl shutdown "$udid" || true
  exit 1
fi
echo "$(date -u +%H:%M:%S) iOS loaded the widget"
mkdir -p "$RUNNER_TEMP/ios-artifacts"
echo "$(date -u +%H:%M:%S) Capturing Simulator screenshot..."
xcrun simctl io "$udid" screenshot --display=internal "$RUNNER_TEMP/ios-artifacts/ios-simulator-launch.png" 2>/dev/null \
  || xcrun simctl io "$udid" screenshot --display=1 "$RUNNER_TEMP/ios-artifacts/ios-simulator-launch.png" 2>/dev/null \
  || xcrun simctl io "$udid" screenshot "$RUNNER_TEMP/ios-artifacts/ios-simulator-launch.png"
xcrun simctl terminate "$udid" io.github.ramazankara.nightjar.ios || true
xcrun simctl shutdown "$udid" || true
