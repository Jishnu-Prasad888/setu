# Follow-ups

Known issues and small improvements deferred from finished milestones. Each item names where it came from; delete it when fixed.

## From M1 (tablet soaks, 2026-11-28)

- [ ] **Log client keyframe requests on the host.** `host.rs` handles `KeyframeRequest` silently, and the `keyframes_forced` metric counts only host-queue drops. The 8-frame client drop in the 720p soak (t=669 s) recovered within the same second, but the host log couldn't show how. Log each request and add a `client_keyframe_requests` counter to the metrics JSONL.
- [ ] **`--duration-secs` should count from the client connecting**, not from host start. The 720p soak ran 27.6 min instead of 30 because the timer started before the tablet connected.
- [ ] **Remaining ~1 frame of decode latency** (Exynos: 19 ms p50 at 1080p, 13 ms at 720p; p95 37–45 ms). Ideas:
  - The decoder may hold the last picture until the next input arrives. Try `KEY_MAX_B_FRAMES`/vendor low-latency keys and `setOnFrameRenderedListener` to measure actual render time.
  - The `MAX_PENDING` input cap may interact with input-buffer availability.
  - Try sending each AU with `BUFFER_FLAG_END_OF_STREAM`-free partial-frame handling (`KEY_LOW_LATENCY` behaviour differs per vendor).
- [ ] **Decoder stall handling.** A single tablet-side decoder stall overflowed the 4-AU input cap and dropped 8 frames. Consider a slightly larger cap, or dropping only up to the next keyframe request instead of clearing everything.
- [ ] **Glass-to-glass latency.** Photograph the host clock overlay next to the tablet and record the result in TESTING.md (not done yet).
- [ ] **iperf3 throughput over USB tethering**, and whether tethering must be re-enabled after each replug (S4 leftovers).
- [ ] **Host test-source jitter.** `videotestsrc` occasionally delivers 53–55 fps in one second and 63–67 fps in the next. It's harmless, but it makes fps dips in the soak data noisy. Consider reporting fps over a sliding window.
- [ ] **adb install needs plugdev/udev access** (`no permissions`). APKs are sideloaded manually for now. Optional: document the udev rule; it is a persistent system change, so the user decides.

## From M2 (extend performance, 2026-11-29)

- [ ] **The virtual display tops out at ~20–30 fps, set by COSMIC, not setu.** cosmic-comp renders the vkms output with Mesa's software renderer (`llvmpipe` threads): vkms has no render node, and handing frames from the iGPU to it fails (`Error importing dmabuf from renderD128 to card2: Failed to import buffer` in the journal). Measured with `examples/capture_bench.rs` and a 60 fps window on Virtual-1, while `setu start` was running:

  | Mode | Capture fps | cosmic-comp CPU |
  |---|---|---|
  | 1920×1200 | 19.3 | 421% |
  | 1680×1050 | 22.0 | 388% |
  | 1280×800 | 30.3 | 315% |

  cosmic-comp still used ~323% CPU with the tablet screen static. Everything after capture keeps up: encode ~3 ms, no drops, tablet decode ~16 ms. The screencast offers only RGBA in system memory for this output, so DMA-BUF capture isn't possible either.

  Options:
  - Report it upstream to cosmic-comp: render outputs on GPU-less DRM devices with the primary GPU and copy, instead of llvmpipe. Also report the vkms PRIME import failure on kernel 7.2.
  - Try EVDI, which accepts PRIME imports. It needs DKMS and Secure Boot MOK enrolment, so the user must approve it.
  - Lower resolution helps only a little.
  - Mirror mode (`setu`, capturing the GPU-driven laptop screen) is not affected: the user saw smooth video at around 45 fps on the same machine and tablet. Use it when motion matters until extend is fixed.

