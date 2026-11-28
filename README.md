# Setu

Setu turns an Android phone or tablet into an additional display for a Linux desktop.

> **The compositor owns the display. The bridge owns the connection. Android owns the rendering.**

The Linux desktop's own display settings handle Extend, Mirror, placement, resolution and the primary display. Setu creates the virtual output through a compositor- or driver-specific adapter, captures it, encodes it as H.264, sends it over USB (primary) or Wi-Fi (secondary), and decodes it on Android with MediaCodec.

## Status

**Milestone 1: video transport prototype.** The host↔client loop works over loopback; the tablet run is pending.

| Area | State |
|---|---|
| Wire framing (`bridge-protocol`) | Implemented, unit-tested |
| First compositor target | COSMIC (cosmic-comp 1.0), see [ADR 0003](docs/ADR/0003-first-compositor-cosmic.md) |
| Virtual output | vkms over configfs: hot-plug, mode change and removal validated on COSMIC ([S1](docs/spikes/S1-vkms-cosmic.md)) |
| Control protocol, TCP transport, bounded video queue | Implemented, tested |
| `setu stream` / `doctor` / `dev-client` | Implemented. File source and live test-pattern source (`--features gstreamer`) both pass a 30 s loopback soak at 1080p60 |
| Android client (MediaCodec → SurfaceView) | Builds; unit tests pass; not yet run on a device |
| Portal capture | Not yet (spike S2) |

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
cargo build -p bridge-cli                       # file source only
cargo build -p bridge-cli --features gstreamer  # + live test-pattern source
                                                # (needs libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev)
```

Android, with JDK 17 and `ANDROID_HOME` / `android/local.properties` pointing at the SDK:

```sh
cd android && ./gradlew :app:testDebugUnitTest :app:assembleDebug
```

## Try it

```sh
setu doctor                                      # what's detected on this machine
scripts/make-test-clip.sh                        # tests/media/ball-1920x1080p60.h264
setu stream --listen <host-ip>:7878 --file tests/media/ball-1920x1080p60.h264 --metrics m.jsonl
# Android app: enter <host-ip> and port 7878, then Connect
```

`<host-ip>` is the host's address on the USB-tethering interface (`usb0`/`enx*`; shown by `setu doctor`), or on Wi-Fi as the M1 fallback. M1 has no authentication: listen only on a specific interface.

## Docs

- [Architecture](docs/ARCHITECTURE.md)
- [Protocol](docs/PROTOCOL.md)
- [Video pipeline](docs/VIDEO_PIPELINE.md)
- [Security](docs/SECURITY.md)
- [Testing](docs/TESTING.md)
- [ADRs](docs/ADR/)
