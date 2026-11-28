# Performance results

JSON-lines metrics written by `setu stream --metrics`, one object per second (host and client stats).

| File | Setup | Result |
|---|---|---|
| `tablet-1080p60-test.jsonl` | First tablet run, before the SPS fix (vaapih264enc) | decode p50 ≈ 85 ms, 14 startup drops |
| `soak-1080p60-vaapi-sm-x610.jsonl` | 30 min, 1080p60 test pattern, vaapih264enc + SPS patch, USB tethering, Samsung SM-X610 | 1798 s, 0 dropped (host & client), queue max depth 1, 0 forced IDRs. Medians: rx 59.9 fps, capture→rx 10.6 ms, decode p50 18.9 / p95 45 ms, encode 3.6 ms, 3.0 Mb/s. First/middle/last-5-min medians identical, so no latency drift. |

Seconds with rx < 55 fps in the 1080p soak are host source jitter (e.g. 55 then 63 fps in consecutive buckets), not frame loss.
