# Setu

Setu turns an Android phone or tablet into an additional display for a Linux desktop.

> **The compositor owns the display. The bridge owns the connection. Android owns the rendering.**

The Linux desktop's own display settings handle Extend, Mirror, placement, resolution and the primary display. Setu creates the virtual output through a compositor- or driver-specific adapter, captures it, encodes it as H.264, sends it over USB (primary) or Wi-Fi (secondary), and decodes it on Android with MediaCodec.

## Status

**Milestone 0: feasibility.** Nothing here is usable yet.

| Area | State |
|---|---|
| Wire framing (`bridge-protocol`) | Implemented, unit-tested |
| First compositor target | COSMIC (cosmic-comp 1.0), see [ADR 0003](docs/ADR/0003-first-compositor-cosmic.md) |
| Virtual output | vkms over configfs: hot-plug, mode change and removal validated on COSMIC ([S1](docs/spikes/S1-vkms-cosmic.md)) |
| Capture / encode / transport / Android | Spikes in progress, see [docs/spikes](docs/spikes/) |

## Layout

```
crates/bridge-protocol   wire framing (+ control messages in M1), no I/O
crates/bridge-transport  Transport trait + TCP (USB tethering / Wi-Fi)
crates/bridge-capture    capture sources (test pattern, portal/PipeWire)
crates/bridge-encoder    runtime H.264 encoder probing, GStreamer pipelines
crates/bridge-cli        `setu` binary
crates/compositor-api    adapter contract (filled in after spike S1)
android/                 Kotlin client (M1)
docs/                    architecture, protocol, ADRs, spike reports
```

## Build

```sh
cargo test --workspace
```

## Docs

- [Architecture](docs/ARCHITECTURE.md)
- [Protocol](docs/PROTOCOL.md)
- [Video pipeline](docs/VIDEO_PIPELINE.md)
- [Security](docs/SECURITY.md)
- [Testing](docs/TESTING.md)
- [ADRs](docs/ADR/)
