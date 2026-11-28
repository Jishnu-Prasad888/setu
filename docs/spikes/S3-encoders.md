# S3: H.264 encoders on the dev host

**Status: done for M1 (2026-11-28).** GStreamer 1.24.2, Intel RPL UHD, RTX 4050 Laptop (driver 595.104.02).

## Throughput

600 frames from `videotestsrc pattern=ball`, `sync=false`. The CPU-side `videotestsrc` and `videoconvert` are included, so these numbers are **lower bounds on encoder speed**, not encode latency.

| Encoder | Upload / convert | 720p | 1080p | Notes |
|---|---|---:|---:|---|
| `vaapih264enc` (legacy VA-API) | videoconvert → NV12 | 356 fps | 153 fps | works |
| `vah264lpenc` (VA low-power) | vapostproc → VAMemory NV12 | 138 fps | 65 fps | works; `vapostproc` upload from system memory dominates (OK with DMA-BUF capture) |
| `nvcudah264enc` / `nvautogpuh264enc` | videoconvert → NV12 | 268–286 fps | 149–150 fps | works with `b-frames=0 zero-reorder-delay=true tune=ultra-low-latency` |
| `nvh264enc` (legacy NVENC) | videoconvert → NV12 | — | — | **fails**: "Could not configure supporting library" with this driver. Don't use it |
| `openh264enc` | videoconvert → I420 | 315 fps | 134 fps | works; prints one `cmInitParaError` at start, but the output is valid |

x264 is not installed.

## Per-frame latency

The GStreamer `latency(flags=element)` tracer produced no per-element records on 1.24.2. `bridge-encoder` measures encode latency with pad probes instead; see the live results below.

## CBR zero padding (found while building M1)

`vaapih264enc rate-control=cbr` pads the byte stream with `trailing_zero_8bits` to hold the bitrate. In a 10 s 1080p60 clip, **8.9 MB of 13.9 MB (64%) was zero padding**, and the real payload was about 4 Mb/s. Over a link that would be wasted bandwidth and added latency.

- The live encoder must use a non-padding mode (VBR/QVBR, or CBR without filler where the element allows it).
- `bridge-encoder::annexb` strips trailing zeros when it splits access units, which is valid per Annex B.

## Live pipeline results (M1, 2026-11-28)

Setup: `setu stream --source test` (live `videotestsrc` 1080p60 + clock/time overlays) → loopback → `setu dev-client`. Encode latency is measured from the encoder sink pad to appsink.

| Encoder | fps | Encode p50 | capture→rx p50 / p95 | Honours keyframe request | Notes |
|---|---:|---:|---:|---|---|
| `vah264lpenc` + `vapostproc` | 45 | 3.8 ms | 0.7 s / 1.4 s, growing | — | `vapostproc` upload from system memory is the bottleneck. The test source falls behind and its frame-count PTS drifts |
| `vah264lpenc` + `videoconvert` | 60 | 3.1–3.3 ms | 8.4 / 9.6 ms | **No** | Ignores force-key-unit, both upstream on the src pad and downstream on the sink pad. **Excluded by the trial** |
| `vaapih264enc` | 60 | 3.5 ms | 8.8 / 10.5 ms | Yes | **What `auto` picks on this host** |
| `nvcudah264enc` | 59 | 2.7 ms | 6.5 / 7.7 ms (p95 up to 40 ms in one run) | Yes | **Output PTS is shifted by exactly +1 h.** Capture time is therefore taken at encoder input, not from output PTS |
| `openh264enc` | 60 | 2.7 ms | 6.5 / 8.9 ms | Yes | Software; prints a harmless `cmInitParaError` at start |

What the trial encode now requires:
1. The stream starts with an IDR.
2. A downstream force-key-unit sent at frame 10 yields an IDR.
3. EOS without error within 5 s.

Keyframes are detected from the bitstream (IDR NAL), not GStreamer buffer flags, because `vah264lpenc`'s flags disagreed with its NALs.

## Conclusions for ADR 0006

- Probe order: `vah264lpenc` → `vah264enc` → `vaapih264enc` → `nvcudah264enc` → `openh264enc`. Any candidate that fails the trial (including the keyframe-request check) is skipped, and on this host `auto` resolves to `vaapih264enc`.
- The probe must use a trial encode, not just a registry lookup, because the legacy `nvh264enc` is registered but fails at runtime.
- On hybrid graphics, prefer the encoder on the GPU that cosmic-comp renders on, to avoid cross-GPU copies. Validate this with S2's buffer type.
