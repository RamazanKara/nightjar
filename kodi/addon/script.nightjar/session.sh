#!/bin/sh
# Runs as ExecStartPre (`begin`) and ExecStopPost (`end`) for the nightjar-kodi unit.
# Saves kernel video/display sysfs values before starting Nightjar and restores them
# afterwards (even if the client crashes), then restarts eventlircd and Kodi.
#
# Optional flags (for local host tests without touching /run or /sys):
#   --saved <path>        Override snapshot file (default /run/nightjar-kodi.saved)
#   --sysfs-root <path>   Prefix for /sys paths (default empty)
#   --no-systemctl        Skip pidof/systemctl calls
set -eu

saved=/run/nightjar-kodi.saved
sysfs_root=
use_systemctl=1
mode=

while [ $# -gt 0 ]; do
    case "$1" in
        --saved)
            saved=$2
            shift 2
            ;;
        --sysfs-root)
            sysfs_root=$2
            shift 2
            ;;
        --no-systemctl)
            use_systemctl=0
            shift
            ;;
        begin|end)
            mode=$1
            shift
            ;;
        *)
            echo "session.sh: unknown argument '$1'" >&2
            exit 2
            ;;
    esac
done

case "$mode" in
begin)
    if [ "$use_systemctl" -eq 1 ]; then
        tries=0
        while pidof kodi.bin >/dev/null 2>&1; do
            tries=$((tries + 1))
            if [ "$tries" -ge 100 ]; then
                systemctl kill --signal=KILL kodi.service
                break
            fi
            sleep 0.1
        done
        systemctl stop kodi.service
    fi

    : >"$saved"
    for rel in \
        /sys/class/tsync/enable \
        /sys/class/video/freerun_mode \
        /sys/class/video/screen_mode \
        /sys/class/video/axis \
        /sys/class/video/disable_video \
        /sys/class/display/mode \
        /sys/class/amhdmitx/amhdmitx0/attr; do
        file="${sysfs_root}${rel}"
        if [ -e "$file" ]; then
            val=$(sed 's/:.*//;q' "$file")
            printf '%s\t%s\n' "$file" "$val" >>"$saved"
        fi
    done
    ;;
end)
    if [ -e "$saved" ]; then
        while IFS='	' read -r file value; do
            [ -n "$file" ] && [ -e "$file" ] || continue
            current=$(sed 's/:.*//;q' "$file" 2>/dev/null || true)
            if [ "$current" != "$value" ]; then
                printf '%s' "$value" >"$file" 2>/dev/null || true
            fi
        done <"$saved"
        rm -f "$saved"
    fi
    if [ "$use_systemctl" -eq 1 ]; then
        systemctl start --no-block eventlircd.service kodi.service
    fi
    ;;
*)
    echo "usage: session.sh [--saved PATH] [--sysfs-root DIR] [--no-systemctl] begin|end" >&2
    exit 2
    ;;
esac
