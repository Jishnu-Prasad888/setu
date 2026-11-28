# Architecture

## Layers

**A. Linux integration (compositor adapters, `compositor-*`)**
- Detects the session and compositor.
- Creates and removes the virtual output through a supported mechanism.
- Advertises modes and hands a capture source to the core.

**B. Common bridge (`bridge-*`, Rust)**
- Session lifecycle, capture orchestration and encoder selection.
- Packetization and pacing, transports, the control protocol and metrics.

**C. Android client (`android/`, Kotlin)**
- Connection, negotiation, MediaCodec decode, SurfaceView rendering and input events.

## Ownership

| Concern | Owner |
|---|---|
| Extend / mirror, placement, mode, primary | Compositor and its native settings |
| Output creation and registration | Adapter (supported compositor or driver mechanism) |
| Frame capture | Compositor capture API / PipeWire |
| Encode, transport, session | Bridge core |
| Decode, render | Android |

## Key separations

- **Output creation ≠ capture.** PipeWire ScreenCast captures frames; it does not create monitors (ADR 0004, 0005).
- **Transport-agnostic engine.** The streaming engine sees only the `Transport` trait. Tethering and Wi-Fi share a TCP implementation; AOA (M4) is a separate implementation.
- **Capability negotiation.** Each adapter reports what it can do. Nothing is assumed to be uniform across compositors.

## First target

COSMIC on Wayland, using a vkms virtual DRM connector that cosmic-comp should treat as a hot-plugged monitor (ADR 0003/0004). The adapter traits in `compositor-api` stay unfinalized until spike S1 shows what that path supports.
