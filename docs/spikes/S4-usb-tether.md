# S4: USB tethering with the test tablet

**Status: not run yet.** It needs the tablet.

## Plan

1. Tablet: Settings → Network → Hotspot & tethering → **USB tethering**. Record whether the option exists at all; Wi-Fi-only tablets often hide it.
2. Host: `ip -br addr` should show a new `usb0`/`enx*` interface with a DHCP address.
3. Measure `ping -c 100 <tablet-ip>` (RTT p50/p99) and `iperf3` throughput in both directions. That needs an iperf3 app on the tablet, or the M1 app's built-in test.
4. Record whether tethering must be re-enabled on every replug.

## Fallback if tethering isn't available

Use TCP over Wi-Fi LAN for M1. `adb reverse tcp:7878 tcp:7878` is acceptable as a **development-only** wired stand-in (needs developer mode); it is never a product requirement.

## Results

TBD.
