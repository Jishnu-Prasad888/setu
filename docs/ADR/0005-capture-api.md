# ADR 0005: Capture via ScreenCast portal → PipeWire

- Status: Proposed — pending spike S2
- Date: 2026-11-28

## Context
Capture must be independent of output creation. COSMIC ships `xdg-desktop-portal-cosmic`, which provides ScreenCast streams with per-monitor selection.

## Options considered
1. ScreenCast portal (`ashpd`) → PipeWire node → `pipewiresrc`.
2. Direct `ext-image-copy-capture-v1` via `wayland-client`. Avoids the portal dialog, but is compositor-protocol-dependent.
3. vkms writeback connector. Driver-level, but awkward.

## Decision (proposed)
Option 1 first. Option 2 is evaluated if the portal permission flow or performance turns out to be unacceptable.

## Consequences
Needs `gstreamer1.0-pipewire` (missing on the dev host). A user consent dialog appears at least once per session unless restore tokens work.

## Validation
S2: capture the vkms monitor alone, record FPS and buffer type (DMA-BUF/SHM), and verify the clone-mode content.
