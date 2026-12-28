# Setu

Setu turns an Android phone or tablet into an additional display for a Linux desktop.

> **The compositor owns the display. The bridge owns the connection. Android owns the rendering.**

The Linux desktop's own display settings handle Extend, Mirror, placement, resolution and the primary display. Setu creates the virtual output through a compositor- or driver-specific adapter, captures it, encodes it as H.264, sends it over USB (primary) or Wi-Fi (secondary), and decodes it on Android with MediaCodec.

## Install

Download both files from the [latest release](https://github.com/Jishnu-Prasad888/setu/releases/latest).

### On the computer

Requirements:
- Linux on x86_64, with the **COSMIC** desktop on Wayland (tested on Pop!_OS 24.04, cosmic-comp 1.0).
- A kernel whose `vkms` module supports configfs. This is needed only for `setu start`; `setu doctor` checks it.
- GStreamer 1.24 or newer with PipeWire support:

```sh
sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
                 gstreamer1.0-pipewire gstreamer1.0-vaapi
```

Then install the binary:

```sh
tar xzf setu-v0.1.6-linux-x86_64.tar.gz
install -Dm755 setu-v0.1.6-linux-x86_64/setu ~/.local/bin/setu
install -Dm755 setu-v0.1.6-linux-x86_64/setu-tray ~/.local/bin/setu-tray   # optional: panel icon
setu doctor        # checks desktop, screen sharing, encoders, USB tethering
```

`setu` picks the best H.264 encoder it finds at startup: Intel/AMD VA-API, NVIDIA NVENC or software openh264.

### On the tablet

- Android 10 or newer with a hardware H.264 decoder (tested on a Samsung Galaxy Tab, SM-X610).
- Copy `setu-v0.1.6.apk` to the tablet and open it, allowing "install unknown apps" for your file manager when asked. Or run `adb install setu-v0.1.6.apk`.
- The APK is a debug-signed development build. Uninstall it before installing a build signed with a different key.

## Use it

```sh
setu start     # add the tablet as a second screen and stream it
setu stop      # remove it again (Ctrl+C in the `setu start` terminal does the same)
```

`setu start` walks you through it:
1. It creates the tablet screen (asks for your password once: adding a screen needs admin rights) and places it to the right of your screens; use `--side left`, `above` or `below` for another side, or [line it up](#line-up-the-screens) with where the tablet really is. The screen is 1920×1080 at 150% scale; `--size WxH` and `--scale` change that, and `--fit` instead switches to the mode that best matches each connecting device's shape and resolution (up to about 1920×1200 for smooth 60 fps).
2. It asks you to pick **Virtual-1** in COSMIC's screen-share window. The choice is remembered, and picking a different screen asks again.
3. It tells you what to do on the tablet: connect the USB cable, turn on USB tethering, open the Setu app. The computer finds the device on the USB link and connects to it, with no address to type. This works whether or not the device is also on Wi-Fi.

`setu stop` (or Ctrl+C) removes the tablet screen and puts your laptop screen back at 0,0, without asking for the password again. If `setu` is killed or crashes, the tablet screen is removed anyway. Nothing is installed or changed permanently; a reboot also removes the tablet screen.

## Line up the screens

If the mouse jumps up or down when it crosses to the tablet, tell Setu where the tablet really is. While the tablet shows its picture, choose **Line up screens…** in the tray, or run:

```sh
setu align
```

One green line runs over both screens and follows the mouse on either of them. If its two halves don't meet:

1. Hold the mouse button and move until they do. Only the line on the screen under the mouse moves. You can also drag the line on the tablet with a finger.
2. Let go. The line now carries straight over; move the mouse to the tablet and back to see it.

If the tablet is on another side, press that arrow key first. Press Enter when done.

`setu start` puts the tablet there from now on, and `setu start --side right` goes back to the plain placement. The window needs `python3-gi` and GTK 3.

The crossing is exact at the line. Away from it, it drifts if things look bigger on one screen than on the other; `setu start --scale` changes the size on the tablet.

## Sound on the tablet

```sh
setu start --audio
```

The tablet plays what the computer plays, along with the computer's own speakers. In the tray it is **Play sound on the tablet too** (off by default). The app on the tablet must be new enough to play it, and the computer needs `parec`, `pactl` (package `pulseaudio-utils`) and `pw-loopback` (PipeWire).

To set how loud the tablet plays from the computer, use **Tablet volume…** in the tray (a slider; needs `python3-gi` and GTK 3) or `setu audio-volume 60`. It sets the tablet's media volume, and changes made with the tablet's buttons show up there too. It applies while the tablet is connected; the tablet has its own steps (usually 15), so it lands on the nearest one. On the tablet, use its volume buttons or the **Volume** slider in the app: open the controls (tap the picture, or the handle on the right edge when touch is on).

> **Tablet much quieter than the computer?** Turn up the volume inside the app that is playing (Spotify, the browser tab, …). The tablet gets the sound as apps produce it: the computer's output volume, including a boost above 100%, only makes the computer's own speakers louder. So a player left at 30% sounds faint on the tablet even with **Tablet volume** at 100%. With the player turned up, set the two loudness levels separately: the computer with its volume keys, the tablet with **Tablet volume**. Lower the tablet first, or it may suddenly be loud.

The two are rarely in step, which sounds like an echo. Adjust it while it plays, with **Sound sync** in the tray or:

```sh
setu audio-sync 100    # computer speakers 100 ms later (tablet was behind)
setu audio-sync -150   # tablet 150 ms later (computer was behind, e.g. Bluetooth)
setu audio-sync 0
```

To delay the computer's speakers, Setu adds a temporary output called **Setu (synced speakers)** and makes it the default while the tablet is connected; it disappears with Setu and your own output takes over again. Sound then reaches the speakers late, so video watched on the computer is out of step by the same amount.

## Touch

The tablet works as a touchscreen for the screen it shows: tap, drag, and multi-finger gestures that apps support. The first time, COSMIC asks you to allow remote control and choose the screen; pick **Virtual-1**. It needs the app and `setu` from the same version.

While touch is on, the app's controls open from the small handle on the right edge (or with Back), where you can also switch touch off. `setu start --no-touch` disables it on the computer. Touch is off with `--listen` unless you add `--allow-remote-touch` (there is no authentication yet, see [docs/SECURITY.md](docs/SECURITY.md)).

## Tray icon

`setu-tray` puts Setu in the top panel (any desktop with a status-notifier tray, including COSMIC). Click or right-click the icon for **Start**, **Stop** and **Stats** (capture/send fps, bitrate, encode time, queue, and what the tablet receives, decodes and drops). Start and Stop run `setu start` and `setu stop`, and the admin password is asked for in a graphical prompt. Quitting the tray leaves a running Setu alone.

Untick **Use tablet touchscreen** to start Setu without touch input (the same as `setu start --no-touch`). The choice is remembered and applies from the next **Start** in the tray; `setu start` in a terminal is not affected.

Running it once also adds **Setu** to the app launcher (press the Super/Windows key and type "setu"). Opening it from there starts the tray if needed and shows a notification saying that Setu lives in the top bar. Only one tray runs at a time.

The first time it runs, the tray adds itself to your login items (`~/.config/autostart/setu-tray.desktop`). Untick **Start tray at login** in its menu to remove that; it stays off afterwards.

```sh
cargo build --release -p setu-tray
install -Dm755 target/release/setu-tray ~/.local/bin/setu-tray
setu-tray &
```

The tray reads `$XDG_RUNTIME_DIR/setu/status.json`, which `setu` rewrites every second while it runs. Output of the commands it starts goes to `~/.local/state/setu/tray.log`. The release tarball includes both programs.

## Tethering by itself

With USB debugging on, the tray can switch USB tethering on for you. The first time a tablet with the Setu app is plugged in, a window asks whether to do that for it; **Yes** or **No** is remembered for that tablet. In the menu, **Turn on tethering when a tablet is plugged in** switches the whole thing off, and **Forget tablets** makes it ask again.

To set up: on the tablet, enable **Developer options** (Settings → About tablet → Software information → tap **Build number** seven times), turn on **USB debugging** there, plug it in and allow this computer in the prompt. The computer needs `adb` (package `adb`, or the Android SDK's platform-tools).

USB debugging gives an approved computer wide control over the tablet, not only over tethering. Approve only your own computer.

If you turn tethering off on the tablet, it stays off until you unplug it.

## Troubleshooting

| Symptom | Fix |
|---|---|
| App stays on *Found … — waiting for it to connect* | Make sure `setu start` (or `setu`) is running on the computer, then check its output. If the app also shows *A VPN is on*, turn the VPN off or exclude Setu from it. |
| App keeps *Looking for your computer…* | Check that USB tethering is on and `setu start` is running; `setu doctor` lists the tethering link. |
| `setu start is already running` | Use that terminal, or run `setu stop`. |
| `port 7878 is already in use` | Another setu is running: `pgrep -a setu`, then `setu stop`. |
| No screen-share window and no picture | Run `setu start --choose-again` to pick Virtual-1 again. |
| Internet stops working when the tablet is plugged in | While it runs, setu keeps your internet on Wi-Fi or Ethernet and uses the USB link only for the tablet; it changes nothing permanently. Without setu running, USB tethering can still take over the internet; turn tethering off when you're not using Setu. On systems without NetworkManager, give the USB link a higher route metric than your Wi-Fi. |

To mirror instead of extend, run `setu` with no command and pick your laptop screen.

## Status

| Area | State |
|---|---|
| USB tethering, auto-discovery, auto-reconnect | Working (Samsung SM-X610) |
| Screen capture (ScreenCast portal → PipeWire) | Working; screen choice remembered |
| H.264 encode (VA-API / NVENC / openh264, picked at runtime) | Working; 1080p60 at ~3.5 ms encode |
| Android decode (MediaCodec → SurfaceView) | Working; 30-min 1080p60 soak with 0 drops ([results](tests/performance/results/)) |
| Extend via virtual output (vkms) | `setu start` / `setu stop` on COSMIC; see [S1](docs/spikes/S1-vkms-cosmic.md). Limited to ~20–30 fps: COSMIC draws the virtual screen in software ([details](docs/FOLLOWUPS.md)). Mirror mode (`setu`) runs at ~45 fps. |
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

## Build from source

Computer (Rust stable, plus `libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev`):

```sh
cargo test --workspace
cargo build --release -p bridge-cli --features gstreamer
install -Dm755 target/release/setu ~/.local/bin/setu      # repeat after every rebuild
```

Without `--features gstreamer` you get a file-replay-only build, with no screen capture.

Tablet app (JDK 17 and the Android SDK, platform 35):

```sh
export ANDROID_HOME=~/Android/Sdk        # or put sdk.dir=... in android/local.properties
cd android && ./gradlew :app:testDebugUnitTest :app:assembleDebug
# → android/app/build/outputs/apk/debug/app-debug.apk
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
