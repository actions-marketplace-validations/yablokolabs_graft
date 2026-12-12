# Credits

Everything below was used to make the demo video, the terminal recording and the diagrams. The Graft code itself has no runtime dependencies beyond `yaml-rust2` and `sha2` (see `Cargo.toml`).

## Demo video (`docs/media/graft-demo.mp4`)

| Part | What | Licence |
|---|---|---|
| Narration voice | [Kokoro-82M](https://github.com/hexgrad/kokoro) by hexgrad, voice `bm_george` (British English, male), speed 1.06 | Apache-2.0 |
| TTS runtime | [kokoro-onnx](https://github.com/thewh1teagle/kokoro-onnx), model files from its `model-files-v1.0` release | MIT (runtime), Apache-2.0 (model) |
| Phonemizer | [espeak-ng](https://github.com/espeak-ng/espeak-ng), used as a tool only, not shipped | GPL-3.0 |
| Music | An original ambient pad (A minor, F, C, G sine chords) generated with numpy in `docs/media/src/audio.py`, made for this repo | Released under CC0 1.0 |
| Fonts | [Geist and Geist Mono](https://github.com/vercel/geist-font), [Instrument Serif](https://github.com/Instrument/instrument-serif) | SIL Open Font License 1.1 |
| Look and pacing | Follows [remotion-video-skill](https://github.com/yablokolabs/remotion-video-skill) (dark glass cards, coral accent, word-timed reveals) | |
| Encoding | [ffmpeg](https://ffmpeg.org), following [ffmpeg-skill](https://github.com/kajisho5/ffmpeg-skill) | LGPL/GPL (tool only) |

The narration voice is synthetic. It is a stock Kokoro voice and does not imitate any real person.

Remotion needs a headless Chrome, which was not available where this video was made. So the frames were drawn with Pillow in the same style and encoded with ffmpeg. The scripts are in `docs/media/src/`. To rebuild:

```sh
KOKORO_DIR=/path/to/kokoro-files docs/media/src/build.sh
```

Captions are burned in from an ASS subtitle file generated from the narration timeline.

## Terminal recording (`docs/media/terminal-demo.gif`)

Real output of `graft check` and `graft ship` on the examples in this repo, drawn frame by frame with Pillow (`docs/media/src/terminal.py`) and encoded with ffmpeg.

## Diagrams (`docs/diagrams/`)

Made with [diagram-design](https://github.com/cathrynlavery/diagram-design) (MIT) in its default skin. SVG exported with the skill's `export_svg.py`; PNG rendered with [CairoSVG](https://cairosvg.org) (LGPL-3.0, tool only); JPG converted with ImageMagick.

## Logo and icon (`assets/`)

Original artwork made for Graft. Wordmark set in Geist (OFL 1.1).
