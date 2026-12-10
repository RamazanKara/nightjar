#!/usr/bin/env bash
# Starts Nightjar under Xvfb and checks that the launcher window comes up and stays up, not SDL's
# error box (SDL fails to start without its X11 and ALSA libraries, which `--version` never
# loads). The release workflow runs it in clean containers that hold only the package and its
# hard dependencies; the window's class must be the desktop entry's StartupWMClass.
#
#   check-start.sh <command that starts nightjar>...
#
# Needs Xvfb, xwininfo and xprop.
set -euo pipefail
[[ $# -gt 0 ]] || { echo "usage: check-start.sh <command>..." >&2; exit 64; }
export NIGHTJAR_CONFIG_DIR=${NIGHTJAR_CONFIG_DIR:-$(mktemp -d)}
export DISPLAY=:7
Xvfb "$DISPLAY" -screen 0 1920x1080x24 -nolisten tcp >/dev/null 2>&1 &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null || true' EXIT
for _ in $(seq 50); do xwininfo -root >/dev/null 2>&1 && break; sleep 0.1; done
out=$NIGHTJAR_CONFIG_DIR/start.log
log=$NIGHTJAR_CONFIG_DIR/logs/nightjar.log
"$@" >"$out" 2>&1 &
app=$!
sleep 10
fail() {
	echo "error: $1" >&2
	tail -n 20 "$out" "$log" >&2 2>/dev/null || true
	exit 1
}
kill -0 "$app" 2>/dev/null || fail "nightjar exited within 10 s"
if grep -qi 'could not start' "$out" "$log" 2>/dev/null; then fail "SDL did not start"; fi
window=$(xwininfo -root -tree | grep '"Nightjar"' | grep -oE '0x[0-9a-f]+' | head -n1 || true)
[[ -n $window ]] || fail "no Nightjar window"
height=$(xwininfo -id "$window" | sed -n 's/.*Height: *//p')
class=$(xprop -id "$window" WM_CLASS)
[[ $height -ge 300 ]] || fail "the window is $height pixels high: an error box, not the launcher"
[[ $class == *'"io.github.ramazankara.nightjar"'* ]] || fail "the window's class is not the desktop entry's StartupWMClass: $class"
echo "started: window $window, $height pixels high, $class"
kill "$app"
wait "$app" 2>/dev/null || true

# Opt-in headless Wayland start (NIGHTJAR_CHECK_WAYLAND=1): the Xvfb pass above never loads
# SDL's Wayland backend, so a package missing libwayland-client/libxkbcommon/libdecor passed
# it while failing every real Wayland session. Needs weston with its headless backend; this
# is deliberately not part of the default check (CI images may lack weston) — run it where
# weston exists. Failure text names the missing piece instead of a bare exit.
if [[ ${NIGHTJAR_CHECK_WAYLAND:-0} == 1 ]]; then
	command -v weston >/dev/null || { echo "error: NIGHTJAR_CHECK_WAYLAND=1 needs weston (headless backend) to run the Wayland start check" >&2; exit 1; }
	export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-$(mktemp -d)}
	export WAYLAND_DISPLAY=nightjar-check
	weston --backend=headless-backend.so --socket="$WAYLAND_DISPLAY" >/dev/null 2>&1 &
	weston_pid=$!
	trap 'kill "$weston_pid" "$xvfb" 2>/dev/null || true' EXIT
	for _ in $(seq 50); do [[ -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]] && break; sleep 0.1; done
	[[ -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]] || { echo "error: weston headless did not create $WAYLAND_DISPLAY (backend or socket missing)" >&2; exit 1; }
	"$@" >"$out.wayland" 2>&1 &
	app=$!
	sleep 10
	kill -0 "$app" 2>/dev/null || { echo "error: nightjar exited within 10 s on headless Wayland (see $out.wayland; likely a missing Wayland runtime library — LINUX-RUNTIME.txt lists them)" >&2; tail -n 20 "$out.wayland" >&2 2>/dev/null || true; exit 1; }
	if grep -qi 'could not start' "$out.wayland" "$log" 2>/dev/null; then echo "error: SDL did not start on headless Wayland (see $out.wayland)" >&2; exit 1; fi
	echo "started on headless Wayland"
	kill "$app"
	wait "$app" 2>/dev/null || true
	kill "$weston_pid" 2>/dev/null || true
fi
