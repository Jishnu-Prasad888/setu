# Security

## M1 known gaps (explicit, not accidental)

- No pairing, authentication or encryption on the M1 TCP stream.
- Mitigation: the listener binds only to an explicit address (the USB-tethering interface). It never binds to `0.0.0.0` by default.

## Rules that already apply

- Every length and dimension is validated. The payload cap is 8 MiB and the header parser rejects malformed frames.
- Every queue is bounded.
- A USB connection is not proof of trust; pairing arrives before the Wi-Fi milestone.
- The daemon never runs as root. Privileged steps (creating the vkms device) are small, separate and documented.
- ADB is never required at runtime.

## Host-system safety for spikes

See `docs/spikes/ROLLBACK.md`. Only in-tree, signed kernel modules are used, and nothing is persisted across reboot.
