# S3: H.264 encoders on the dev host

**Status: partially done (2026-11-28).** GStreamer 1.24.2, Intel RPL UHD, RTX 4050 Laptop (driver 595.104.02).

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

**Not measured yet.** The GStreamer `latency(flags=element)` tracer produced no per-element records on 1.24.2 in this setup. M1's `bridge-encoder` measures it with pad probes on the encoder's sink and src pads, which also serve as the production metric.

## CBR zero padding (found while building M1)

`vaapih264enc rate-control=cbr` pads the byte stream with `trailing_zero_8bits` to hold the bitrate. In a 10 s 1080p60 clip, **8.9 MB of 13.9 MB (64%) was zero padding**, and the real payload was about 4 Mb/s. Over a link that would be wasted bandwidth and added latency.

- The live encoder must use a non-padding mode (VBR/QVBR, or CBR without filler where the element allows it).
- `bridge-encoder::annexb` strips trailing zeros when it splits access units, which is valid per Annex B.

## Conclusions for ADR 0006

- Probe order: `vah264lpenc` (with a DMA-BUF / VAMemory input path) → `vaapih264enc` → `nvcudah264enc` → `openh264enc`.
- The probe must use a trial encode, not just a registry lookup, because the legacy `nvh264enc` is registered but fails at runtime.
- On hybrid graphics, prefer the encoder on the GPU that cosmic-comp renders on, to avoid cross-GPU copies. Validate this with S2's buffer type.
