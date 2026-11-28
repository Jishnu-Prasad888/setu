# ADR 0004: Virtual output via vkms (configfs)

- Status: Accepted for prototype (S1 core path validated 2026-11-28; Settings/Mirror checks pending)
- Date: 2026-11-28

## Context
COSMIC exposes no public API for creating outputs. A kernel virtual DRM device shows up to any KMS compositor as a new GPU with a connector, so it is a hot-plugged monitor. The host kernel (7.2) ships `vkms` in-tree and signed, with configfs support (`create_default_dev` parameter present).

## Options considered
1. **vkms + configfs.** In-tree, no DKMS, Secure Boot safe, and devices can be created and removed at runtime. Unknowns: does cosmic-comp hot-pick a new DRM device? Can we set custom modes? What does a software-only GPU cost in performance?
2. **EVDI.** Built for this (DisplayLink), but out-of-tree DKMS, MOK enrollment under Secure Boot, and a risk to system stability. **Not used without explicit owner approval.**
3. **cosmic-comp patch/protocol.** The cleanest long-term option, but requires upstream work.
4. **Existing-output fallback (spec §5.4).**

## Decision (proposed)
Option 1 for the prototype. Device creation and removal is a small privileged helper; the daemon itself stays unprivileged.

## Consequences
- The compositor composites the vkms output and copies the frames across GPUs.
- Capture is separate (ADR 0005).
- The approach is portable to other KMS compositors (wlroots, KWin, Mutter) in principle.

## Validation
S1 checklist in `docs/spikes/S1-vkms-cosmic.md`.
