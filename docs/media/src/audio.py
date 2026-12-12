"""Build voice.wav (narration placed on the timeline), music.wav (original pad) and captions.ass."""
import json, numpy as np, soundfile as sf
SR = 48000
tl = json.load(open("out/timeline.json"))
N = int(tl["total"] * SR)
voice = np.zeros(N)
for i, l in enumerate(tl["lines"]):
    s, sr = sf.read(f"line_{i}_{l['id']}.wav")
    # resample 24k -> 48k by linear interpolation
    x = np.interp(np.arange(0, len(s), sr / SR), np.arange(len(s)), s)
    a = int(l["start"] * SR)
    voice[a:a + len(x)] += x[: N - a]
voice = voice / max(1e-9, np.abs(voice).max()) * 0.89
sf.write("out/voice.wav", voice, SR)

# original ambient pad: Am - F - C - G, 4 s per chord, soft sines with slow attack
t = np.arange(N) / SR
chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63], [196.0, 261.63, 329.63], [196.0, 246.94, 293.66]]
music = np.zeros(N)
seg = 4.0
for k in range(int(np.ceil(tl["total"] / seg))):
    a, b = int(k * seg * SR), min(N, int((k + 1) * seg * SR + 1.0 * SR))
    tt = t[a:b] - k * seg
    env = np.minimum(1, tt / 1.2) * np.clip((seg + 1.0 - tt) / 1.2, 0, 1)
    for f in chords[k % 4]:
        for h, g in ((1, 1.0), (2, 0.18), (0.5, 0.35)):
            music[a:b] += g * env * np.sin(2 * np.pi * f * h * tt + k)
music *= np.minimum(1, t / 2.0) * np.clip((tl["total"] - t) / 2.5, 0, 1)
music = music / np.abs(music).max()
# duck under speech
speech = np.convolve(np.abs(voice), np.ones(4800) / 4800, mode="same")
duck = np.where(speech > 0.01, 0.10, 0.18)
duck = np.convolve(duck, np.ones(9600) / 9600, mode="same")
sf.write("out/music.wav", music * duck, SR)
mix = voice + music * duck
sf.write("out/mix.wav", mix / max(1, np.abs(mix).max()) * 0.95, SR)

# captions: chunks of up to ~7 words, timed by word onsets
def ts(x):
    h = int(x // 3600); m = int(x % 3600 // 60); s = x % 60
    return f"{h}:{m:02d}:{s:05.2f}"
ev = []
for l in tl["lines"]:
    words = [(w.replace("A.I.", "AI"), at) for w, at in l["words"]]
    chunks, cur = [], []
    for w in words:
        cur.append(w)
        if len(cur) >= 7 or w[0].endswith((".", ",", "?")) and len(cur) >= 3:
            chunks.append(cur); cur = []
    if cur: chunks.append(cur)
    for i, c in enumerate(chunks):
        a = c[0][1]
        b = chunks[i + 1][0][1] if i + 1 < len(chunks) else l["start"] + l["dur"] + 0.3
        ev.append(f"Dialogue: 0,{ts(a)},{ts(b)},Cap,,0,0,0,,{' '.join(w for w, _ in c)}")
ass = """[Script Info]
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080
WrapStyle: 0

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Cap,Geist,46,&H00F3EEEC,&H00F3EEEC,&H00000000,&H90100C0A,0,0,0,0,100,100,0,0,3,14,0,2,200,200,56,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
""" + "\n".join(ev) + "\n"
open("out/captions.ass", "w").write(ass)
print(len(ev), "captions")
