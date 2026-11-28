# Testing

## Unit

`cargo test --workspace` covers protocol framing round-trips, rejection cases and deterministic fuzz.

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
