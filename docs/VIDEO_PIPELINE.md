# Video pipeline

```
capture (test | pipewiresrc) -> [Q1] -> convert/upload -> H.264 encoder -> h264parse
  -> appsink [Q2] -> send queue [Q3] -> transport -> Android receive -> MediaCodec -> Surface
```

## Buffering decisions

Every buffer in the path is listed here. Keep this table current.

| Id | Where | Depth | Policy | Why |
|---|---|---|---|---|
| Q1 | `queue` before encoder | 1 frame | `leaky=downstream` | A stale frame is worse than a dropped one; the encoder always sees the newest frame |
| Q2 | `appsink` | 2 AUs | `drop=true`, `sync=false` | Decouples the GStreamer thread from async send without accumulating latency |
| Q3 | tokio mpsc send queue | 3 AUs | When full, drop non-key AUs until the next IDR and force a key unit | Bounds transport backlog. Dropping a P-frame breaks the reference chain, so the stream resyncs at an IDR |
| Android | MediaCodec input | codec-owned | AUs are fed as they arrive; output is released immediately to the Surface | No app-side jitter buffer in M1 |

## Encoder settings (low latency)

No B-frames, a GOP of about 1 s, VBR (CBR filler wastes bandwidth, see S3), no lookahead, and SPS/PPS on every IDR.

Encoders are chosen at runtime by trial encode. A trial must start with an IDR and answer a mid-stream keyframe request with an IDR. No vendor is hardcoded.

## Timestamps

`capture_ts_us = base_time + PTS` is taken **at encoder input** and matched to encoder output (by PTS, else FIFO). Output PTS isn't trusted, because `nvcudah264enc` shifts it by 1 h. Keyframe requests go in as a downstream force-key-unit event just ahead of the next input buffer.
