# S4: USB tethering with the test tablet

**Status: not run yet.** It needs the tablet.

## Plan

1. Tablet: Settings → Network → Hotspot & tethering → **USB tethering**. Record whether the option exists at all; Wi-Fi-only tablets often hide it.
2. Host: `ip -br addr` should show a new `usb0`/`enx*` interface with a DHCP address.
3. Measure `ping -c 100 <tablet-ip>` (RTT p50/p99) and `iperf3` throughput in both directions. That needs an iperf3 app on the tablet, or the M1 app's built-in test.
4. Record whether tethering must be re-enabled on every replug.

## Fallback if tethering isn't available

Use TCP over Wi-Fi LAN for M1. `adb reverse tcp:7878 tcp:7878` is acceptable as a **development-only** wired stand-in (needs developer mode); it is never a product requirement.

## Results (2026-11-28, Samsung SM-X610, Android API 36)

- **USB tethering is available** on this tablet. The host gets an `enx…` interface with a /24 from the tablet's DHCP (the tablet is the gateway). The host listens on the tethering address; no adb or Wi-Fi involved.
- RTT (100 pings at 50 ms intervals): min 0.35 / avg 1.38 / max 2.26 ms.
- M1 stream over it: 1080p60 at 3.5 Mb/s VBR (test pattern), 60 fps received, capture→rx p50 10.6 ms (includes encode, ~3.5 ms).
- Not yet measured: iperf3 throughput, and whether tethering must be re-enabled after every replug.
