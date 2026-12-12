# Setu wire protocol (v1, draft)

Implementation: `crates/bridge-protocol`. Golden vectors: `tests/protocol/vectors/`.

## Frame header

The header is 24 bytes, little-endian, and precedes every message on a stream transport.

| Offset | Size | Field | Notes |
|---|---|---|---|
| 0 | 4 | magic | `"SETU"` |
| 4 | 1 | version | `1` |
| 5 | 1 | channel | 0 Control, 1 Video, 2 Telemetry, 3 Input, 4 Audio |
| 6 | 2 | flags | bit0 KEYFRAME, bit1 CONFIG; other bits must be 0 |
| 8 | 4 | seq | per-channel sequence number |
| 12 | 8 | capture_ts_us | host monotonic capture time (video); send time otherwise |
| 20 | 4 | payload_len | ≤ 8 MiB. A larger value is a protocol error and closes the session |

Receivers reject a bad magic, an unknown version, an unknown channel, reserved flags or an oversize payload. All of these are fatal for the session.

## Channels

- **Control.** One `setu.v1.ControlMessage` (protobuf, `proto/setu/v1/control.proto`) per frame.

## M1 session flow

The host listens and the client connects. Pairing and authentication are not in v1.

```
client → host  Hello{proto_version=1, role=CLIENT}
client → host  ClientCapabilities{decoders, display size/refresh/dpi}
host → client  Hello{role=HOST}
host → client  VideoConfig{codec, w, h, fps, bitrate, encoder}
host → client  Video AUs (first one is an IDR; KEYFRAME|CONFIG on IDRs)
client → host  Ping{t0} every 250 ms        host → client  Pong{t0, t1=host clock}
client → host  KeyframeRequest              (decoder start/error, or client-side drops)
client → host  ClientStats every ~1 s
client → host  TouchEvent on the Input channel, only if VideoConfig.touch
either         SessionStop{reason}
```

- The handshake must finish within 5 s.
- `capture_ts_us` on video is host CLOCK_MONOTONIC. The client estimates `offset = t1 − (t0 + t2)/2` from the lowest-RTT Pong in a sliding window. Then `capture→rx = client_now + offset − capture_ts_us`.
- **Video.** One H.264 Annex-B access unit per frame. SPS/PPS are repeated on every IDR (flag `CONFIG`).
- **Audio.** Host → client, raw PCM: 48 kHz, two channels, signed 16-bit little-endian, about 10 ms per frame. Sent only if the client set `ClientCapabilities.audio` and the host runs with `--audio`; an older client never sees the channel.
- **Volume.** `AudioVolume` (control channel, both directions) is the tablet's media volume in percent. The host sends it to set it; the client reports it at the start of a session and when it is changed on the tablet, never in answer to the host. The client sends it only if `VideoConfig.audio_volume` is set.
- **Input.** One `setu.v1.TouchEvent` per frame (client → host, not wrapped in `ControlMessage`): phase DOWN, MOVE, UP or CANCEL, finger slot 0–9, and x/y from 0 to 1 across the video. The host drops out-of-range slots and non-numbers, clamps positions, and lifts every finger when a session ends. Hosts without touch ignore the channel and leave `VideoConfig.touch` false.
- **Telemetry.** Defined later.

## Golden vector

`header_video_key_config.bin` encodes channel=Video, flags=KEYFRAME|CONFIG, seq=0xDEADBEEF, capture_ts_us=0x0102030405060708, payload_len=1234.

## Not in v1 yet

Pairing, authentication and encryption are out of scope for M1 (see SECURITY.md).
