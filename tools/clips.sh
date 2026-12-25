#!/usr/bin/env bash
# Makes the clips of the README again: the simulator films each, 30 frames to the second, and ffmpeg
# (on the PATH) turns the frames into docs/img/<clip>.gif, each with a palette of its own colors.
# No dithering: the palette holds the soft shadows nearly level for level, and diffused errors
# would flicker where the picture stands still.
# Run it on Windows: only there the simulator has the real font.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
rm -rf out/clips
for clip in progress music home; do
    cargo run --locked -q -p isle-core --bin isle-sim -- film "$clip" out/clips
    ffmpeg -v error -y -framerate 30 -i "out/clips/$clip/%04d.png" \
        -vf "split[a][b];[a]palettegen[p];[b][p]paletteuse=dither=none" "docs/img/$clip.gif"
    echo "docs/img/$clip.gif $(stat -c %s "docs/img/$clip.gif") bytes"
done
