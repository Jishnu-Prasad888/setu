# ADR 0001: The product is a display bridge

- Status: Accepted
- Date: 2026-11-28

## Context
Existing tools either mirror a screen or bring their own monitor manager. We want the Android device to be a real monitor of the Linux desktop.

## Decision
Setu is a display bridge. The compositor and its native settings own Extend/Mirror, placement, mode and primary-display policy. Setu provides only the output integration, capture, encoding, transport and rendering. It never has its own Extend/Mirror UI.

## Consequences
We depend on what each compositor allows, so some compositors may be unsupported. Behaviour stays consistent with the user's desktop.

## Validation
M2: the output appears in native display settings, and Extend is configured there.
