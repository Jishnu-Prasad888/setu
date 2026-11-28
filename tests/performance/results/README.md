# Performance results

JSON-lines metrics written by `setu stream --metrics`, one object per second (host and client stats).

| File | Setup | Result |
|---|---|---|
| `tablet-1080p60-test.jsonl` | First tablet run, before the SPS fix (vaapih264enc) | decode p50 ≈ 85 ms, 14 startup drops |
| `soak-1080p60-vaapi-sm-x610.jsonl` | 30 min, 1080p60 test pattern, vaapih264enc + SPS patch, USB tethering, Samsung SM-X610 | 1798 s, 0 dropped (host & client), queue max depth 1, 0 forced IDRs. Medians: rx 59.9 fps, capture→rx 10.6 ms, decode p50 18.9 / p95 45 ms, encode 3.6 ms, 3.0 Mb/s. First/middle/last-5-min medians identical, so no latency drift. |

Seconds with rx < 55 fps in the 1080p soak are host source jitter (e.g. 55 then 63 fps in consecutive buckets), not frame loss.

| File | Setup | Result |
|---|---|---|
| `soak-720p60-vaapi-sm-x610.jsonl` | 1280×720@60, 10 Mb/s cap, vaapih264enc + SPS patch, USB tethering, SM-X610 | 1655 s streamed (27.6 min; the host's 31-min timer started before the tablet connected). Host: 0 dropped, queue max depth 1. Client: one event at t=669 s where 8 frames were dropped (decode fell to 52 fps for that second while receive stayed at 59.9: a decoder stall on the tablet that overflowed the 4-AU decoder input cap and recovered within the same second). Medians: rx 59.9 fps, capture→rx 6.6 ms, decode p50 13.0 / p95 37 ms, encode 1.9 ms, 2.1 Mb/s. First/middle/last medians flat, so no drift. |

Follow-ups: the host should log client `KeyframeRequest`s, and `--duration-secs` should count from the client connecting, not from host start.
