# ADR 0006: GStreamer + H.264, runtime encoder selection

- Status: Accepted
- Date: 2026-11-28

## Context
H.264 has the widest hardware support on both Linux encoders and Android decoders.

## Decision
GStreamer via `gstreamer-rs`, using H.264 (no B-frames, CBR, SPS/PPS on IDR). Encoders are probed at runtime by trial encode. The initial preference order comes from S3 on the dev host: `vah264lpenc` / `vaapih264enc` (Intel), then `nvcudah264enc` (NVENC), then `openh264enc`. HEVC may be negotiated later and is optional.

## Consequences
Element names and properties differ per plugin and GStreamer version (GStreamer 1.24 on the dev host), so the probe must handle this. One example: the legacy `nvh264enc` fails on this driver while `nvcudah264enc` works.

## Validation
`docs/spikes/S3-encoders.md`; M1 per-frame encode latency via pad probes.
