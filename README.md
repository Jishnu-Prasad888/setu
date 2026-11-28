# Setu

Setu turns an Android phone or tablet into an additional display for a Linux desktop.

> **The compositor owns the display. The bridge owns the connection. Android owns the rendering.**

The Linux desktop's own display settings handle Extend, Mirror, placement, resolution and the primary display. Setu creates the virtual output through a compositor- or driver-specific adapter, captures it, encodes it as H.264, sends it over USB (primary) or Wi-Fi (secondary), and decodes it on Android with MediaCodec.

## Use it

**On the computer**, run:

```sh
setu
```

The first time, COSMIC asks which screen to share; Setu remembers the choice. Then it waits for the tablet.

**On the tablet:**
1. Connect it to the computer with a USB cable.
2. Turn on **USB tethering**. The app's *Open tethering settings* button goes there.
3. Open Setu. It finds the computer and shows its screen by itself.

You never type an address: the computer announces itself on the USB link. Unplugging, replugging or restarting `setu` reconnects automatically. *Disconnect* (tap the picture) pauses it until you tap *Connect*.

For now the tablet **mirrors** your screen. Extending onto it as a separate monitor works with the experimental virtual output (`scripts/setu-vkms.sh`, root required), which is kept out of the default flow until it can be set up without manual steps.

## Status

| Area | State |
|---|---|
| USB tethering, auto-discovery, auto-reconnect | Working (Samsung SM-X610) |
| Screen capture (ScreenCast portal → PipeWire) | Working; screen choice remembered |
| H.264 encode (VA-API / NVENC / openh264, picked at runtime) | Working; 1080p60 at ~3.5 ms encode |
| Android decode (MediaCodec → SurfaceView) | Working; 30-min 1080p60 soak with 0 drops ([results](tests/performance/results/)) |
| Extend via virtual output (vkms) | Experimental, manual; see [S1](docs/spikes/S1-vkms-cosmic.md) |
| Pairing / authentication | Not yet: listens on the USB link only ([SECURITY](docs/SECURITY.md)) |

Known issues and deferred work: [docs/FOLLOWUPS.md](docs/FOLLOWUPS.md).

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
cargo build -p bridge-cli --features gstreamer  # + screen capture and live sources
                                                # (needs libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev)
```

Android, with JDK 17 and `ANDROID_HOME` / `android/local.properties` pointing at the SDK:

```sh
cd android && ./gradlew :app:testDebugUnitTest :app:assembleDebug
```

## Developer options

```sh
setu doctor                              # what's detected on this machine
setu --source test                       # moving test pattern with a clock (latency checks)
setu --choose-again                      # pick a different screen
setu --listen <ip>:7878                  # fixed address, e.g. Wi-Fi; enter it in the app under "Connect by address"
setu --metrics m.jsonl --duration-secs 1800   # soak test
```

## Docs

- [Architecture](docs/ARCHITECTURE.md)
- [Protocol](docs/PROTOCOL.md)
- [Video pipeline](docs/VIDEO_PIPELINE.md)
- [Security](docs/SECURITY.md)
- [Testing](docs/TESTING.md)
- [ADRs](docs/ADR/)
