# S5: Android toolchain and tablet decoder

**Status: not run yet.**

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
| Tablet model / API | |
| Native resolution / refresh | |
| HW H.264 decoder | |
| Low-latency feature | |
| Max size @60 | |
