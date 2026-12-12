#!/usr/bin/env bash
# Rebuild docs/media/graft-demo.mp4 and the silent preview GIF.
# Needs: python3 with kokoro-onnx, soundfile, numpy, pillow; ffmpeg with libass;
# Geist, Geist Mono and Instrument Serif TTFs in ~/.fonts;
# kokoro-v1.0.onnx and voices-v1.0.bin (kokoro-onnx release model-files-v1.0) in $KOKORO_DIR.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="${WORK:-/tmp/graft-video}"
mkdir -p "$work/out"
cp "$here"/*.py "$here/narration.json" "$here/../../../assets/icon-512.png" "$work/"
cd "$work"
python3 tts.py                 # line_*.wav, voice bm_george, en-gb
python3 render.py out          # out/video-silent.mp4, out/captions.ass, out/timeline.json
python3 audio.py               # out/voice.wav, out/music.wav, out/mix.wav
ffmpeg -y -loglevel error -i out/video-silent.mp4 -i out/mix.wav \
  -vf "ass=out/captions.ass" -c:v libx264 -pix_fmt yuv420p -crf 23 \
  -c:a aac -b:a 160k -shortest -movflags +faststart out/graft-demo.mp4
ffmpeg -y -loglevel error -i out/graft-demo.mp4 \
  -vf "fps=8,scale=720:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse=dither=bayer" \
  out/graft-demo-preview.gif
echo "done: $work/out/graft-demo.mp4"
