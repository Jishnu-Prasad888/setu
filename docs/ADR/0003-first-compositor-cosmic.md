# ADR 0003: First compositor target: COSMIC

- Status: Accepted
- Date: 2026-11-28

## Context
The spec says to pick the first compositor from the machine available for development. That machine runs Pop!_OS 24.04 with COSMIC (cosmic-comp 1.0, smithay-based, Wayland), on Intel RPL UHD + NVIDIA RTX 4050 hybrid graphics. COSMIC was not in the original support matrix.

## Options considered
1. COSMIC (the daily session): no setup cost, but the virtual-output path is undocumented.
2. Sway in a separate session: `swaymsg create_output` is a known path, but requires switching sessions.
3. KDE Plasma in a separate session: has KWin virtual outputs, but is a heavy install.

## Decision
COSMIC. Sway is the documented fallback if spike S1 fails.

## Consequences
cosmic-comp has no public virtual-output protocol as far as we know, so output creation goes through the kernel (ADR 0004).

## Validation
Spike S1.
