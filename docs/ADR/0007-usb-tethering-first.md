# ADR 0007: USB tethering is the first wired transport

- Status: Proposed — pending spike S4
- Date: 2026-11-28

## Context
AOA needs custom USB handling on both sides. Tethering gives a wired IP link immediately and shares the TCP transport with Wi-Fi.

## Decision (proposed)
M1 uses TCP over the tethering interface. If the test tablet doesn't offer tethering (common on Wi-Fi-only tablets), M1 uses TCP over Wi-Fi LAN. `adb reverse` is allowed only as a development stand-in. AOA follows in M4 (ADR 0008).

## Validation
S4: interface appears, RTT, iperf3 throughput.
