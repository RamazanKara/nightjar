#!/bin/sh
# Runs as ExecStartPre (`begin`) and ExecStopPost (`end`) for the nightjar-kodi unit.
# Saves kernel video/display sysfs values before starting Nightjar and restores them
# afterwards (even if the client crashes or is killed), then always restarts Kodi.
#
# Adapted from Punktfunk (https://git.unom.io/unom/punktfunk),
# packaging/kodi/script.punktfunk/session.sh.
# Copyright (c) 2026 unom - Enrico Bühler (MIT OR Apache-2.0, used under MIT).
# Changed by Rubylight, 2027-01-02: added test flags (--saved, --sysfs-root,
# --no-systemctl), guarded unreadable sysfs nodes, fixed amhdmitx0/attr before
# display/mode restore order, and decoupled eventlircd.service from kodi.service.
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
                systemctl kill --signal=KILL kodi.service 2>/dev/null || true
                break
            fi
            sleep 0.1
        done
        systemctl stop kodi.service 2>/dev/null || true
    fi

    : >"$saved"
    # List amhdmitx0/attr BEFORE display/mode so `end` writes attr first and then
    # re-applies display/mode (Amlogic store_attr requires a mode write to commit).
    for rel in \
        /sys/class/tsync/enable \
        /sys/class/video/freerun_mode \
        /sys/class/video/screen_mode \
        /sys/class/video/axis \
        /sys/class/video/disable_video \
        /sys/class/amhdmitx/amhdmitx0/attr \
        /sys/class/display/mode; do
        file="${sysfs_root}${rel}"
        if [ -e "$file" ]; then
            val=$(sed 's/:.*//;q' "$file" 2>/dev/null || true)
            [ -n "$val" ] && printf '%s\t%s\n' "$file" "$val" >>"$saved"
        fi
    done
    ;;
end)
    if [ -e "$saved" ]; then
        attr_changed=0
        while IFS='	' read -r file value; do
            [ -n "$file" ] && [ -e "$file" ] || continue
            current=$(sed 's/:.*//;q' "$file" 2>/dev/null || true)
            case "$file" in
                */sys/class/amhdmitx/amhdmitx0/attr)
                    if [ "$current" != "$value" ]; then
                        printf '%s' "$value" >"$file" 2>/dev/null || true
                        attr_changed=1
                    fi
                    ;;
                */sys/class/display/mode)
                    if [ "$current" != "$value" ] || [ "$attr_changed" -eq 1 ]; then
                        printf '%s' "$value" >"$file" 2>/dev/null || true
                    fi
                    ;;
                *)
                    if [ "$current" != "$value" ]; then
                        printf '%s' "$value" >"$file" 2>/dev/null || true
                    fi
                    ;;
            esac
        done <"$saved"
        rm -f "$saved"
    fi
    if [ "$use_systemctl" -eq 1 ]; then
        systemctl start --no-block eventlircd.service 2>/dev/null || true
        systemctl start --no-block kodi.service
    fi
    ;;
*)
    echo "usage: session.sh [--saved PATH] [--sysfs-root DIR] [--no-systemctl] begin|end" >&2
    exit 2
    ;;
esac
