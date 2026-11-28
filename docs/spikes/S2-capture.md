# S2: capture a specific output

**Status: blocked.** Waiting on the `gstreamer1.0-pipewire` package (`pipewiresrc` is missing) and S1.

## Plan

1. `sudo apt install gstreamer1.0-pipewire`
2. A small `ashpd` program: a ScreenCast session with `SourceType::Monitor`, where you pick the vkms monitor. It prints the PipeWire node id and fd.
3. `pipewiresrc fd=<fd> path=<node> ! fpsdisplaysink video-sink=fakesink text-overlay=false -v`
4. Record the caps (memory type: DMA-BUF vs SHM; format; modifier) and the sustained FPS while moving a window.
5. **Clone check:** set Mirror in COSMIC Settings and confirm the captured content matches the mirrored output.
6. Note whether portal restore tokens avoid the dialog on reconnect.

## Results

TBD.
