# S5: Android toolchain and tablet decoder

**Status: toolchain installed (2026-11-28):** `~/Android/Sdk` has cmdline-tools, platform-tools r37.0.3, platform 35 and build-tools 35.0.0. JDK 21. Decoder check waiting on the tablet.

## Toolchain plan

Everything is per-user; there are no system changes.

- Android command-line tools in `~/Android/Sdk`.
- `sdkmanager "platform-tools" "platforms;android-35" "build-tools;35.0.0"`.
- The project uses a Gradle wrapper (`android/gradlew`), so no system Gradle is needed.
- Java: check that the installed JDK is 17+ (`java -version`).

## Decoder check

The M1 app's Diagnostics screen dumps `MediaCodecList` for `video/avc`: names, hardware or software, profiles and levels, max size, `FEATURE_LowLatency`, and supported frame rates at 1080p.

## Results

| Field | Value |
|---|---|
| Tablet model / API | Samsung SM-X610, API 36 |
| Native resolution / refresh | 2560×1600 @ 90 Hz, 340 dpi |
| HW H.264 decoder | `c2.exynos.h264.decoder` (hw, max 8192×8192); software `c2.android.avc.decoder`, `OMX.google.h264.decoder` |
| Low-latency feature | yes (Exynos only) |
| Max size @60 | 1080p60 verified on device |

### Finding: the decoder holds frames unless the SPS forbids reordering

With `vaapih264enc` output (High profile, POC type 0, VUI without `bitstream_restriction`), the Exynos decoder measured **85 ms p50** queue-in → output, even with `KEY_LOW_LATENCY`. It assumes the level's full DPB (4 frames at 1080p/L4.2) may be needed for reordering. `openh264enc` output, which declares `max_num_reorder_frames=0`, measured **19 ms**.

Fix: the host rewrites every SPS to declare `max_num_reorder_frames=0, max_dec_frame_buffering=max(num_ref,1)` (`bridge_encoder::sps`; true because B-frames are always off). With it, `vaapih264enc` → **18.7 ms p50, ~40 ms p95**, 0 dropped. Decoded pixels are unchanged (ffmpeg framemd5 identical). The remaining ~19 ms (≈1 frame) is still to be investigated in M1 tuning.

Startup drops (14–17 frames before the SurfaceView existed) are gone: the client pre-rolls from the newest IDR and feeds those frames when the decoder starts.
