# S1: vkms virtual output on COSMIC

**Status: core path validated on 2026-11-28.** cosmic-comp 1.0 hot-plugs a vkms configfs device as `Virtual-1`. Mode change, unplug and replug all work without a compositor restart. Checks that need someone watching the screen (Settings UI, dragging a window, Mirror) are still open.

## Known facts

- `vkms` is in-tree and signed on 7.2.15-76070215-generic (`CONFIG_DRM_VKMS=m`).
- Module params: `enable_cursor`, `enable_writeback`, `enable_overlay`, `enable_plane_pipeline`, `create_default_dev`. That last one means configfs device creation is available.

## Procedure

Verify the configfs layout against `Documentation/gpu/vkms.rst` for this kernel before running.

```sh
sudo modprobe vkms create_default_dev=0
ls /sys/kernel/config/vkms                 # expect the directory to exist
V=/sys/kernel/config/vkms/setu0
sudo mkdir $V
sudo mkdir $V/planes/plane0 $V/crtcs/crtc0 $V/encoders/encoder0 $V/connectors/connector0
sudo sh -c "echo 1 > $V/planes/plane0/type"   # 1 = primary
sudo ln -s $V/crtcs/crtc0 $V/planes/plane0/possible_crtcs/
sudo ln -s $V/crtcs/crtc0 $V/encoders/encoder0/possible_crtcs/
sudo ln -s $V/encoders/encoder0 $V/connectors/connector0/possible_encoders/
cat $V/connectors/connector0/status       # 1 = connected (default); no mode/EDID attribute on 7.2
sudo sh -c "echo 1 > $V/enabled"
ls /dev/dri/; cosmic-randr list
```

## Checklist

| # | Question | Result |
|---|---|---|
| 1 | New `/dev/dri/cardN` appears | ✅ `card2` (dmesg: "Initialized vkms 1.0.0 for setu0 on minor 2") |
| 2 | cosmic-comp picks up the new device without restarting | ✅ immediately, same pid |
| 3 | Output listed by `cosmic-randr list` | ✅ `Virtual-1`, enabled automatically |
| 4 | Output visible in COSMIC Settings → Displays | ⏳ needs a visual check (it's in wlr-output-management, which Settings uses) |
| 5 | Extend works and a window can be dragged onto it | ⏳ extended automatically; window drag not yet checked. The output is invisible until capture works |
| 6 | Mirror is selectable in Settings | ⏳ |
| 7 | Modes offered (record them); 1280×720@60 and 1920×1080@60 present? | ✅ standard no-EDID list, 640×480 up to 4096×2160@60, including 720p60, 1080p60 and 2560×1600@60. Default 1024×768. `cosmic-randr mode Virtual-1 1920 1080 --refresh 60` works |
| 8 | Custom/native tablet mode possible (EDID or configfs attribute)? | ❌ not on this kernel: the connector has only `status` and `possible_encoders`. Only 60 Hz modes. Non-standard tablet resolutions need EDID support (newer vkms) or scaling on Android |
| 9 | Disable via `enabled=0` → output disappears cleanly | ✅ eDP-1 returns to 0,0 |
| 10 | Re-enable works without a compositor restart | ⚠️ **only after a delay**. Re-enabling at once failed ("Failed to initialize output, skipping"; cosmic-comp was still closing the old fd with EAGAIN). It worked after about 3 s. The adapter must wait for the output-removed event before re-adding |
| 11 | No compositor errors in `journalctl --user -b \| grep -i cosmic-comp` | ⚠️ harmless warnings: `failed to get EDID`, `failed to create signaled syncobj`, `AB30/AR30 NoSupportedPlaneFormat`, `Unable to become drm master` |

## Other observations

- **COSMIC auto-places the new output at 0,0** and shifts eDP-1 right (to x=1024, later x=1920). This is the compositor's own policy, which matches ADR 0001. The catch is that until capture runs, the cursor can wander onto an invisible screen, so the adapter should only create the output once a client is streaming.
- **cosmic-comp persists the output config** for `Virtual-1` in `~/.local/state/cosmic-comp/outputs.ron`. The 1080p mode was restored on replug. This is compositor-owned state, not ours.
- **Privileges:** creating, enabling and removing the device needs root (configfs files are root-owned). This becomes a narrow privileged helper (polkit or a systemd unit) and the daemon stays unprivileged.
- **Teardown order:** `enabled=0`, wait, delete the symlinks, `rmdir` the children and then the device, then `rmmod vkms`. This left the system fully restored, with the same cosmic-comp pid.
- **Gotcha:** `echo 1 | sudo -S tee …` with a piped password writes the password into the file. Use `sudo sh -c 'echo 1 > …'`.

## Failure options (kept for reference)

1. Sway session fallback (ADR 0003).
2. Ask COSMIC upstream about virtual outputs, or prototype a cosmic-comp patch.
3. EVDI (DKMS), **only with explicit owner approval**.
