# Security

## M1 known gaps (explicit, not accidental)

- No pairing, authentication or encryption on the M1 TCP stream.
- Mitigation: the listener binds only to an explicit address (the USB-tethering interface). It never binds to `0.0.0.0` by default.

## Touch input

Touch lets the connected client act on the desktop, and there is no authentication yet. So:

- It is on only for the automatically found USB-tethering link. With `--listen`, it stays off unless `--allow-remote-touch` is given. `--no-touch` turns it off everywhere.
- The compositor grants it: the RemoteDesktop portal asks the user, and only for a touchscreen (no keyboard or pointer). The choice is remembered in `$XDG_STATE_HOME/setu/remotedesktop-token`; deleting that file makes it ask again.
- Over that link the tablet can do anything a finger on that screen could, including dragging windows onto it from elsewhere.

## Sound
`--audio` (off by default) sends everything the computer plays to the connected client, unencrypted like the video. Over `--listen` that means anyone who can reach the address can hear it, as they can already see the screen.

## Rules that already apply

- Every length and dimension is validated. The payload cap is 8 MiB and the header parser rejects malformed frames.
- Every queue is bounded.
- A USB connection is not proof of trust; pairing arrives before the Wi-Fi milestone.
- The daemon never runs as root. Privileged steps (creating the vkms device) are small, separate and documented.
- ADB is never required at runtime.

## Host-system safety for spikes

See `docs/spikes/ROLLBACK.md`. Only in-tree, signed kernel modules are used, and nothing is persisted across reboot.
