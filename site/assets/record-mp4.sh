#!/usr/bin/env bash
# Re-record site/assets/demo.mp4 — live kitty capture (true colors, no GIF palette).
#
# Method: launch a dedicated kitty on an empty Hyprland workspace, fullscreen it,
# record the window region with wf-recorder, drive rfn with `kitty @ send-text`,
# then encode for the web. Needs: kitty, hyprctl, jq, wf-recorder, ffmpeg.
#
# Two gotchas learned the hard way:
#   - NO_COLOR must be stripped: this shell exports NO_COLOR=1 and rfn honors it
#     (src/main.rs color_enabled), which records a monochrome demo.
#   - HOME is faked for fish so rfn starts with the default theme (tokyo-night),
#     no restored tabs — the key sequence below depends on that starting state.
#
# Run from the repo root:  bash site/assets/record-mp4.sh
set -u
cd "$(dirname "$0")/../.."

rm -rf /tmp/rfn-demo-home/.config /tmp/rfn-demo-home/.local/state
rm -f /tmp/rfn-demo.sock /tmp/opencode/kitty-demo-raw.mp4
mkdir -p /tmp/opencode

ORIG_WS=$(hyprctl activeworkspace -j | jq -r .id)
echo "[1/7] workspace $ORIG_WS -> 9"
hyprctl dispatch 'hl.dsp.focus({ workspace = 9 })'
sleep 0.7

echo "[2/7] launch kitty (remote control, opaque, fake HOME for rfn only)"
kitty --listen-on unix:/tmp/rfn-demo.sock \
  --override allow_remote_control=yes \
  --override background_opacity=1 \
  --title rfn-demo \
  --directory "$PWD" \
  env -u NO_COLOR HOME=/tmp/rfn-demo-home fish >/tmp/opencode/kitty-launch.log 2>&1 &
KPID=$!
sleep 2.5

if [ "$(hyprctl activewindow -j | jq -r .title)" != "rfn-demo" ]; then
  echo "FAIL: rfn-demo not focused"; kill $KPID 2>/dev/null
  hyprctl dispatch "hl.dsp.focus({ workspace = $ORIG_WS })"; exit 1
fi

echo "[3/7] fullscreen + geometry"
hyprctl dispatch 'hl.dsp.window.fullscreen()'
sleep 0.8
RECT=$(hyprctl clients -j | jq -r '.[] | select(.title=="rfn-demo") | "\(.at[0]),\(.at[1]) \(.size[0])x\(.size[1])"' | head -1)
echo "      rect: $RECT"

echo "[4/7] record"
wf-recorder -g "$RECT" -f /tmp/opencode/kitty-demo-raw.mp4 >/tmp/opencode/wfrec.log 2>&1 &
WPID=$!
sleep 1.5

echo "[5/7] drive rfn (same beats as demo.tape)"
K="kitty @ --to unix:/tmp/rfn-demo.sock send-text"
$K 'rfn .\r'; sleep 1.4
$K 'j'; sleep 0.45
$K 'j'; sleep 0.55
$K 'l'; sleep 0.9
$K 'j'; sleep 0.75
$K 'h'; sleep 0.75
$K '\x14'; sleep 0.75
for i in 1 2 3 4 5; do $K '\x1b[B'; sleep 0.22; done
$K '\x1b[B'; sleep 0.35
$K '\r'; sleep 0.35
$K 'j'; sleep 0.5
$K '?'; sleep 1.2
$K '?'; sleep 0.5
$K 'q'; sleep 1.0

echo "[6/7] stop + return to your workspace"
kill -INT $WPID 2>/dev/null; sleep 2; kill $WPID 2>/dev/null
kill $KPID 2>/dev/null; sleep 0.5
hyprctl dispatch "hl.dsp.focus({ workspace = $ORIG_WS })"
sleep 0.5

echo "[7/7] encode"
ffmpeg -y -v error -i /tmp/opencode/kitty-demo-raw.mp4 -vf fps=30 \
  -c:v libx264 -crf 21 -preset slow -pix_fmt yuv420p -movflags +faststart -an \
  site/assets/demo.mp4
ls -la site/assets/demo.mp4
echo "done — refresh og-preview.png from a good frame if the layout changed:"
echo "  ffmpeg -y -ss 4.5 -i site/assets/demo.mp4 -frames:v 1 /tmp/og.png"
