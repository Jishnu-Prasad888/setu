# ADR 0011: Input injection model

- Status: Accepted (touch only)
- Date: 2026-12-12

## Context

The tablet has a touchscreen; its touches should act on the screen it shows.

## Decision

Use the xdg-desktop-portal **RemoteDesktop** interface (touchscreen device only), in one session with the ScreenCast, take its libei connection with `ConnectToEIS`, and send touches to the compositor over that. The compositor advertises a region per monitor (global logical coordinates, tagged with the monitor's name); touches go into the shared monitor's region.

## Alternatives

- **uinput virtual touchscreen.** Needs no dialog and `/dev/uinput` is user-writable on the dev host, but the compositor decides which output a touch device belongs to. Binding it to the virtual output would need a persistent udev rule.
- **The portal's `NotifyTouch*` calls.** Tried first (2026-12-12) and unusable on COSMIC: xdg-desktop-portal-cosmic hands their positions to the compositor as global coordinates, so touches landed on the laptop screen, while xdg-desktop-portal rejects positions outside the shared stream ("Invalid position"), so no value reaches a monitor away from the origin. Worth reporting upstream.

## Consequences

- No root, no udev rules, no kernel modules; the user grants permission in a portal dialog.
- The libei connection runs on its own thread (the `reis` event stream is not `Send`).
- If the portal refuses, Setu still streams, without touch.
- Keyboard and pointer input are not covered.
