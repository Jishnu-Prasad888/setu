# ADR 0010: Android renders via MediaCodec → SurfaceView

- Status: Accepted
- Date: 2026-11-28

## Decision
Decode with hardware MediaCodec configured with the Surface of a `SurfaceView` (hosted in Compose via `AndroidView`). Set `KEY_LOW_LATENCY` where supported (API 30+). Compose renders only the UI chrome; frames never pass through bitmaps.

## Validation
S5 decoder capabilities on the tablet; M1 decode-latency metrics.
