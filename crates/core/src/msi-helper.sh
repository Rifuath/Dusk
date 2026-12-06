#!/bin/sh
# Dusk MSI helper, v1. Runs as root through sudo (see /etc/sudoers.d/dusk-msi).
#
#   msi mode eco|comfort|sport|turbo     performance mode (eco also turns CPU turbo boost off)
#   msi fan auto|silent|basic            fan mode
#   msi boost on|off                     Cooler Boost (fans at full speed)
#   msi limit 50..100                    stop charging the battery at this percent (100 = off)
#   msi reload                           load the msi-ec driver again (after installing it)
#
# Only these words and numbers are accepted; anything else is refused. Needs the msi-ec
# driver (yay -S msi-ec-dkms-git). Prints one line saying what happened; errors go to stderr.

set -u
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH

EC=/sys/devices/platform/msi-ec
NO_TURBO=/sys/devices/system/cpu/intel_pstate/no_turbo

die() {
    echo "$*" >&2
    exit 1
}

need_ec() {
    [ -d "$EC" ] || die "The msi-ec driver isn't loaded"
}

battery() {
    for b in /sys/class/power_supply/BAT*; do
        [ -e "$b/charge_control_end_threshold" ] && { echo "$b"; return; }
    done
}

case "${1:-}" in
    mode)
        need_ec
        case "${2:-}" in
            eco | comfort | sport | turbo) ;;
            *) die "mode is eco, comfort, sport or turbo" ;;
        esac
        grep -qw -- "$2" "$EC/available_shift_modes" || die "This laptop has no $2 mode"
        printf '%s' "$2" > "$EC/shift_mode" || die "Couldn't set the mode"
        # eco runs cool: no turbo boost; the others may boost
        if [ -w "$NO_TURBO" ]; then
            if [ "$2" = eco ]; then echo 1 > "$NO_TURBO"; else echo 0 > "$NO_TURBO"; fi
        fi
        echo "Mode: $2"
        ;;
    fan)
        need_ec
        case "${2:-}" in
            auto | silent | basic) ;;
            *) die "fan is auto, silent or basic" ;;
        esac
        grep -qw -- "$2" "$EC/available_fan_modes" || die "This laptop has no $2 fan mode"
        printf '%s' "$2" > "$EC/fan_mode" || die "Couldn't set the fan mode"
        echo "Fans: $2"
        ;;
    boost)
        need_ec
        case "${2:-}" in
            on | off) ;;
            *) die "boost is on or off" ;;
        esac
        printf '%s' "$2" > "$EC/cooler_boost" || die "Couldn't change Cooler Boost"
        echo "Cooler Boost: $2"
        ;;
    limit)
        case "${2:-}" in
            '' | *[!0-9]*) die "limit is a number, 50 to 100" ;;
        esac
        [ "$2" -ge 50 ] && [ "$2" -le 100 ] || die "limit is 50 to 100"
        b=$(battery)
        [ -n "$b" ] || die "This battery has no charge limit (is msi-ec loaded?)"
        echo "$2" > "$b/charge_control_end_threshold" || die "Couldn't set the charge limit"
        echo "Charge limit: $2%"
        ;;
    reload)
        modprobe -r msi_ec 2>/dev/null
        modprobe msi_ec || die "The msi-ec driver didn't load"
        [ -d "$EC" ] || die "The msi-ec driver loaded but doesn't support this laptop"
        echo "msi-ec loaded"
        ;;
    *)
        die "usage: msi mode|fan|boost|limit|reload VALUE"
        ;;
esac
