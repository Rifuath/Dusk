#!/bin/sh
# Dusk GPU helper, v1. Runs as root through sudo (see /etc/sudoers.d/dusk-gpu).
#
#   gpu off       turn the NVIDIA card off for good (finishes when you log out, if it's in use)
#   gpu on        bring it back
#   gpu finish    (internal) wait for the driver to be free, then take the card off the bus
#
# Off: the driver is blocked, a udev rule takes the card off the PCI bus at every boot, and its
# PCIe slot may power down. The Intel GPU keeps driving the screen either way.
# Prints one line saying what happened; errors go to stderr.

set -u
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH
umask 022

MODPROBE=/etc/modprobe.d/dusk-nvidia-off.conf
UDEV=/etc/udev/rules.d/00-dusk-nvidia-off.rules
UNIT=dusk-gpu-off
MODULES="nvidia_drm nvidia_modeset nvidia_uvm nvidia"
LOG=/run/dusk-gpu.log

die() {
    echo "$*" >&2
    exit 1
}

# NVIDIA PCI functions (the GPU, and its audio/USB parts)
nv_devs() {
    for d in /sys/bus/pci/devices/*; do
        [ "$(cat "$d/vendor")" = 0x10de ] && echo "$d"
    done
}

# the NVIDIA GPU itself (VGA or 3D controller)
nv_gpu() {
    for d in $(nv_devs); do
        case "$(cat "$d/class")" in 0x0300* | 0x0302*) echo "$d" && return ;; esac
    done
}

# another GPU (Intel/AMD) to drive the screen
other_gpu() {
    for d in /sys/bus/pci/devices/*; do
        [ "$(cat "$d/vendor")" != 0x10de ] && case "$(cat "$d/class")" in 0x0300*) return 0 ;; esac
    done
    return 1
}

# the PCIe port the card hangs off, e.g. 0000:00:01.0 ("" if none)
port_of() {
    p=$(basename "$(dirname "$(readlink -f "$1")")")
    echo "$p" | grep -Eqx '[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]' && echo "$p"
}

# take the card off the bus now, if the driver lets go
remove_now() {
    modprobe -r $MODULES 2>/dev/null || return 1
    for d in $(nv_devs); do echo 1 >"$d/remove"; done
    [ -n "$1" ] && echo auto >"/sys/bus/pci/devices/$1/power/control"
    return 0
}

initramfs() {
    # the boot image carries modprobe.d, and may load the driver early
    command -v mkinitcpio >/dev/null || return 0
    mkinitcpio -P >$LOG 2>&1 || die "Rebuilding the boot image failed (see $LOG)"
}

off() {
    gpu=$(nv_gpu)
    if [ -z "$gpu" ]; then
        [ -f $UDEV ] && { echo "The NVIDIA card is already off"; exit 0; }
        die "No NVIDIA card found"
    fi
    other_gpu || die "The NVIDIA card is the only GPU: turning it off would leave no screen"
    port=$(port_of "$gpu")
    mkdir -p /etc/modprobe.d /etc/udev/rules.d
    {
        echo "# dusk: the NVIDIA GPU is turned off (quick settings or \`dusk gpu on\` undoes this)"
        for m in $MODULES nouveau; do echo "blacklist $m"; done
        for m in $MODULES nouveau; do echo "install $m /bin/false"; done
    } >$MODPROBE
    {
        echo "# dusk: the NVIDIA GPU is turned off: take it off the PCI bus as it appears"
        echo 'ACTION=="add", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{remove}="1"'
        [ -n "$port" ] && echo "ACTION==\"add\", SUBSYSTEM==\"pci\", KERNEL==\"$port\", ATTR{power/control}=\"auto\""
    } >$UDEV
    udevadm control --reload
    initramfs
    if remove_now "$port"; then
        echo "The NVIDIA card is off"
        return
    fi
    # the X server holds the driver: finish once you log out
    systemctl stop $UNIT.service 2>/dev/null
    systemd-run --quiet --collect --unit=$UNIT /usr/local/lib/dusk/gpu finish ||
        die "Couldn't start the job that finishes after you log out; reboot instead"
    echo "Log out to finish turning the NVIDIA card off"
}

finish() {
    gpu=$(nv_gpu)
    [ -n "$gpu" ] || exit 0
    port=$(port_of "$gpu")
    # gave up if it's been turned back on meanwhile
    while [ -f $UDEV ]; do
        remove_now "$port" && exit 0
        sleep 1
    done
}

on() {
    systemctl stop $UNIT.service 2>/dev/null
    if [ ! -f $UDEV ] && [ ! -f $MODPROBE ]; then
        [ -n "$(nv_gpu)" ] || die "No NVIDIA card found"
        echo "The NVIDIA card is already on"
        return
    fi
    rm -f $UDEV $MODPROBE
    udevadm control --reload
    initramfs
    echo 1 >/sys/bus/pci/rescan
    udevadm settle --timeout=5 2>/dev/null
    modprobe nvidia_drm 2>/dev/null
    [ -n "$(nv_gpu)" ] || die "The card didn't come back: reboot to finish"
    echo "The NVIDIA card is on: log out and back in to use it (prime-run)"
}

case "${1:-}" in
off) off ;;
on) on ;;
finish) finish ;;
*) die "usage: gpu off | on" ;;
esac
