#!/usr/bin/env bash
# Create or remove the Setu virtual monitor (vkms over configfs).
#
#   sudo scripts/setu-vkms.sh up       # or: pkexec "$PWD/scripts/setu-vkms.sh" up
#   sudo scripts/setu-vkms.sh down
#   sudo scripts/setu-vkms.sh replug   # off, wait, on: if COSMIC missed the hotplug
#   scripts/setu-vkms.sh status        # no root needed
#   ... hold                            # used by `setu start`, see hold() below
#
# Safety (docs/spikes/ROLLBACK.md):
#  - Uses only the in-tree, signed vkms module and configfs under /sys.
#  - Writes nothing to /etc, initramfs, bootloader or udev; a reboot always
#    restores the original state.
#  - `down` unloads vkms only if this script loaded it and no other vkms
#    device remains (marker in /run, which is tmpfs).
#
# The compositor then owns the output: set its mode, position and
# Extend/Mirror in COSMIC Settings → Displays (ADR 0001). The output only
# offers standard 60 Hz modes (S1); pick the one matching the stream size.
set -euo pipefail

DEV=setu0
ROOT=/sys/kernel/config/vkms
V=$ROOT/$DEV
MARK=/run/setu-vkms-loaded-by-setu

need_root() {
    [[ $EUID -eq 0 ]] || { echo "run as root: sudo $0 $1   (or pkexec \"$(realpath "$0")\" $1)" >&2; exit 1; }
}

status() {
    if ! grep -q '^vkms ' /proc/modules; then
        echo "vkms: not loaded"
        return
    fi
    echo "vkms: loaded$([[ -e $MARK ]] && echo ' (by setu)')"
    if [[ -d $V ]]; then
        echo "device $DEV: enabled=$(cat "$V/enabled")"
    else
        echo "device $DEV: absent"
    fi
}

up() {
    need_root up
    if [[ -d $V ]]; then
        echo "$DEV already exists"; return 0
    fi
    if ! grep -q '^vkms ' /proc/modules; then
        modprobe vkms create_default_dev=0
        touch "$MARK"
        # cosmic-comp rejects a DRM device that appears while it is still
        # processing the module's own udev events ("Error while handling
        # udev event", seen 2026-11-28). Let udev settle first.
        udevadm settle --timeout=10 || true
        sleep 3
    fi
    [[ -d $ROOT ]] || { echo "this kernel's vkms has no configfs support ($ROOT missing)" >&2; exit 1; }
    mkdir "$V"
    mkdir "$V/planes/plane0" "$V/crtcs/crtc0" "$V/encoders/encoder0" "$V/connectors/connector0"
    echo 1 > "$V/planes/plane0/type" # primary
    ln -s "$V/crtcs/crtc0" "$V/planes/plane0/possible_crtcs/"
    ln -s "$V/crtcs/crtc0" "$V/encoders/encoder0/possible_crtcs/"
    ln -s "$V/encoders/encoder0" "$V/connectors/connector0/possible_encoders/"
    echo 1 > "$V/enabled"
    udevadm settle --timeout=10 || true
    echo "virtual output created."
    echo "Check: run 'cosmic-randr list' as your user; it should list Virtual-1."
    echo "If it doesn't, run: sudo $0 replug"
    echo "Then set it to the stream size (e.g. 1920x1080) in COSMIC Settings → Displays."
}

replug() {
    need_root replug
    [[ -d $V ]] || { echo "$DEV does not exist; run '$0 up' first" >&2; exit 1; }
    echo 0 > "$V/enabled"
    sleep 3 # re-enabling sooner makes cosmic-comp skip the output (S1)
    echo 1 > "$V/enabled"
    udevadm settle --timeout=10 || true
    echo "re-plugged; check 'cosmic-randr list' for Virtual-1"
}

down() {
    need_root down
    if [[ -d $V ]]; then
        echo 0 > "$V/enabled"
        sleep 1 # let the compositor drop the output before tearing down
        find "$V" -type l -delete
        rmdir "$V"/planes/* "$V"/crtcs/* "$V"/encoders/* "$V"/connectors/*
        rmdir "$V"
        echo "virtual output removed"
    fi
    if [[ -e $MARK ]] && grep -q '^vkms ' /proc/modules && [[ -z $(ls -A "$ROOT" 2>/dev/null) ]]; then
        sleep 2
        rmmod vkms && rm -f "$MARK" && echo "vkms unloaded"
    fi
}

# `setu start` runs this once (one password prompt) and keeps our stdin open.
# Lines on stdin are requests; EOF means setu has exited for any reason
# (Ctrl+C, `setu stop`, crash), and the display is removed. Ctrl+C in the
# terminal is ignored here so cleanup can't be skipped.
hold() {
    need_root hold
    trap '' INT HUP
    up >/dev/null
    echo READY
    while IFS= read -r req; do
        case $req in
            replug) replug >/dev/null ;;
        esac
        echo DONE
    done
    down >/dev/null
}

case ${1:-status} in
    up) up ;;
    down) down ;;
    replug) replug ;;
    hold) hold ;;
    status) status ;;
    *) echo "usage: $0 up|down|replug|status|hold" >&2; exit 2 ;;
esac
