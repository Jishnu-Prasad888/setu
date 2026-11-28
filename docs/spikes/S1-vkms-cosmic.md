# S1: vkms virtual output on COSMIC

**Status: not run yet.** Read `ROLLBACK.md` and complete the pre-flight first.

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
echo 1 | sudo tee $V/planes/plane0/type    # 1 = primary
sudo ln -s $V/crtcs/crtc0 $V/planes/plane0/possible_crtcs/
sudo ln -s $V/crtcs/crtc0 $V/encoders/encoder0/possible_crtcs/
sudo ln -s $V/encoders/encoder0 $V/connectors/connector0/possible_encoders/
ls $V/connectors/connector0                # look for a status / EDID attribute
echo 1 | sudo tee $V/enabled
ls /dev/dri/; cosmic-randr list
```

## Checklist

| # | Question | Result |
|---|---|---|
| 1 | New `/dev/dri/cardN` appears | |
| 2 | cosmic-comp picks up the new device without restarting | |
| 3 | Output listed by `cosmic-randr list` | |
| 4 | Output visible in COSMIC Settings → Displays | |
| 5 | Extend works and a window can be dragged onto it | |
| 6 | Mirror is selectable in Settings | |
| 7 | Modes offered (record them); 1280×720@60 and 1920×1080@60 present? | |
| 8 | Custom/native tablet mode possible (EDID or configfs attribute)? | |
| 9 | Disable via `enabled=0` → output disappears cleanly | |
| 10 | Re-enable works without a compositor restart | |
| 11 | No compositor errors in `journalctl --user -b \| grep -i cosmic-comp` | |

## Failure options

1. Sway session fallback (ADR 0003).
2. Ask COSMIC upstream about virtual outputs, or prototype a cosmic-comp patch.
3. EVDI (DKMS), **only with explicit owner approval**.
