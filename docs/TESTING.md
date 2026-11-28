# Testing

## Unit

`cargo test --workspace` covers protocol framing round-trips, rejection cases and deterministic fuzz.

## Host loop without a tablet

```sh
scripts/make-test-clip.sh                       # tests/media/ball-1920x1080p60.h264
cargo run -p bridge-cli -- stream --listen 127.0.0.1:7878 \
    --file tests/media/ball-1920x1080p60.h264 --metrics /tmp/m.jsonl &
cargo run -p bridge-cli -- dev-client --connect 127.0.0.1:7878 --seconds 30
```

`dev-client` checks these invariants:
- The first frame is a keyframe.
- The KEYFRAME flag matches the bitstream.
- No sequence gaps.
- Video never arrives before VideoConfig.

It also exercises KeyframeRequest and Ping/Pong.

**Result (2026-11-28, loopback, 30 s, 1080p60 file source):** 1801 frames at 60.0 fps, 31 keyframes (30 from the GOP plus 1 requested), 0 gaps, 0 drops, max queue depth 1, capture→rx p50 0.39 ms / p95 0.68 ms.

## Compositor matrix

| Compositor | Version | Distro | GPU | Output creation | Native settings | Capture | Extend | Clone | Disconnect cleanup |
|---|---|---|---|---|---|---|---|---|---|
| COSMIC | cosmic-comp 1.0 | Pop!_OS 24.04 | Intel RPL UHD + RTX 4050 | ✅ vkms (S1) | ⏳ | TBD (S2) | auto | ⏳ | ✅ (re-add needs delay) |

## Android device matrix

| Device | Type | API | Panel | H.264 HW decode | Low-latency | USB tethering | AOA |
|---|---|---|---|---|---|---|---|
| TBD | Tablet | TBD | TBD | TBD (S5) | TBD | TBD (S4) | M4 |
| (none yet) | Phone | | | | | | |

## Performance (M1)

- 30-minute stream at 720p60 and 1080p60.
- Metrics go to JSONL under `tests/performance/results/`.
- **Glass-to-glass:** run the test source with a clock overlay, photograph the host screen and the tablet together, and subtract the two times.
