# Setu wire protocol (v1, draft)

Implementation: `crates/bridge-protocol`. Golden vectors: `tests/protocol/vectors/`.

## Frame header

The header is 24 bytes, little-endian, and precedes every message on a stream transport.

| Offset | Size | Field | Notes |
|---|---|---|---|
| 0 | 4 | magic | `"SETU"` |
| 4 | 1 | version | `1` |
| 5 | 1 | channel | 0 Control, 1 Video, 2 Telemetry, 3 Input |
| 6 | 2 | flags | bit0 KEYFRAME, bit1 CONFIG; other bits must be 0 |
| 8 | 4 | seq | per-channel sequence number |
| 12 | 8 | capture_ts_us | host monotonic capture time (video); send time otherwise |
| 20 | 4 | payload_len | ≤ 8 MiB. A larger value is a protocol error and closes the session |

Receivers reject a bad magic, an unknown version, an unknown channel, reserved flags or an oversize payload. All of these are fatal for the session.

## Channels

- **Control.** Protobuf messages (defined in M1): `Hello`, `ClientCapabilities`, `VideoConfig`, `KeyframeRequest`, `BitrateUpdate`, `Ping`/`Pong` (clock-offset estimation), `ClientStats`, `SessionStop`.
- **Video.** One H.264 Annex-B access unit per frame. SPS/PPS are repeated on every IDR (flag `CONFIG`).
- **Telemetry, Input.** Defined later (M1 stats; M6 input).

## Golden vector

`header_video_key_config.bin` encodes channel=Video, flags=KEYFRAME|CONFIG, seq=0xDEADBEEF, capture_ts_us=0x0102030405060708, payload_len=1234.

## Not in v1 yet

Pairing, authentication and encryption are out of scope for M1 (see SECURITY.md).
