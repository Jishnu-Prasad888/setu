#!/usr/bin/env bash
# Generate an H.264 Annex-B test clip (ball + running clock) for `setu stream --source file`.
# Usage: scripts/make-test-clip.sh [WIDTH] [HEIGHT] [FPS] [SECONDS] [OUT]
set -euo pipefail
W=${1:-1920} H=${2:-1080} FPS=${3:-60} SECS=${4:-10}
OUT=${5:-tests/media/ball-${W}x${H}p${FPS}.h264}
mkdir -p "$(dirname "$OUT")"
# openh264 is the portable choice. VBR-style output avoids the CBR zero
# padding vaapih264enc emits (S3 notes).
gst-launch-1.0 -q videotestsrc num-buffers=$((FPS * SECS)) pattern=ball \
  ! "video/x-raw,width=$W,height=$H,framerate=$FPS/1" \
  ! timeoverlay font-desc="Sans 48" halignment=center valignment=center \
  ! videoconvert ! video/x-raw,format=I420 \
  ! openh264enc gop-size="$FPS" complexity=low bitrate=8000000 \
  ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
  ! filesink location="$OUT"
echo "wrote $OUT ($(du -h "$OUT" | cut -f1))"
