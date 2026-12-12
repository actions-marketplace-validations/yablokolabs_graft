"""Render the Graft demo video: frames with PIL, piped into ffmpeg.

Usage: python3 render.py OUTDIR
Writes OUTDIR/video-silent.mp4, OUTDIR/captions.ass, OUTDIR/timeline.json
"""
import json, math, os, subprocess, sys, wave
from PIL import Image, ImageDraw, ImageFont

OUT = sys.argv[1]
W, H, FPS = 1920, 1080, 30
F = os.path.expanduser("~/.fonts")
def font(name, size): return ImageFont.truetype(os.path.join(F, name), size)
SANS = lambda s: font("Geist-600-normal.ttf", s)
SANS4 = lambda s: font("Geist-400-normal.ttf", s)
MONO = lambda s: font("GeistMono-400-normal.ttf", s)
MONO5 = lambda s: font("GeistMono-500-normal.ttf", s)
SERIF_I = lambda s: font("InstrumentSerif-400-italic.ttf", s)

BG = (16, 18, 25)
INK = (236, 238, 243)
MUTED = (150, 158, 178)
DIM = (92, 100, 120)
CORAL = (224, 96, 58)
CYAN = (110, 200, 220)
GREEN = (120, 200, 140)
CARD = (26, 29, 40)
CARD_EDGE = (52, 57, 74)

# ---------- timeline from narration ----------
lines = json.load(open("narration.json"))
LEAD, GAP, TAIL = 0.4, 0.6, 1.2
t = LEAD
for i, l in enumerate(lines):
    with wave.open(f"line_{i}_{l['id']}.wav") as w:
        l["dur"] = w.getnframes() / w.getframerate()
    l["start"] = round(t, 3)
    t += l["dur"] + GAP
TOTAL = round(t - GAP + TAIL, 3)
for i, l in enumerate(lines):
    l["end"] = lines[i + 1]["start"] if i + 1 < len(lines) else TOTAL
    words = l["text"].split()
    # word onset estimates, proportional to characters
    total_chars = sum(len(x) + 1 for x in words)
    acc, l["words"] = 0, []
    for wd in words:
        l["words"].append((wd, l["start"] + l["dur"] * acc / total_chars))
        acc += len(wd) + 1
json.dump({"total": TOTAL, "lines": lines}, open(os.path.join(OUT, "timeline.json"), "w"), indent=1)
S = {l["id"]: l for l in lines}

def word_at(scene, needle):
    """local time (s from scene start) when the word containing needle is spoken"""
    l = S[scene]
    for wd, at in l["words"]:
        if needle.lower() in wd.lower():
            return at - l["start"]
    raise KeyError(needle)

# ---------- helpers ----------
def ease(x): x = max(0.0, min(1.0, x)); return 1 - (1 - x) ** 3
def mix(a, b, k): return tuple(int(a[i] + (b[i] - a[i]) * k) for i in range(3))
def appear(t, at, dur=0.45): return ease((t - at) / dur)

def text(d, xy, s, f, col, k=1.0, dy=18, anchor="la"):
    if k <= 0: return
    x, y = xy
    d.text((x, y + (1 - k) * dy), s, font=f, fill=mix(BG, col, k), anchor=anchor)

def card(d, box, k=1.0, edge=CARD_EDGE, fill=CARD):
    if k <= 0: return
    x0, y0, x1, y1 = box
    off = (1 - k) * 24
    d.rounded_rectangle((x0, y0 + off, x1, y1 + off), 18, fill=mix(BG, fill, k), outline=mix(BG, edge, k), width=2)

def background(t):
    img = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(img)
    # drifting dot grid
    off = (t * 6) % 48
    for y in range(-48, H + 48, 48):
        for x in range(-48, W + 48, 48):
            d.ellipse((x + off - 1.5, y + off * 0.5 - 1.5, x + off + 1.5, y + off * 0.5 + 1.5), fill=(30, 33, 44))
    return img

ICON = Image.open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "icon-512.png")).convert("RGBA")
def paste_icon(img, x, y, size, k):
    if k <= 0: return
    ic = ICON.resize((size, size), Image.LANCZOS)
    a = ic.split()[3].point(lambda v: int(v * k))
    ic.putalpha(a)
    img.paste(ic, (int(x), int(y + (1 - k) * 20)), ic)

# ---------- scenes (t = seconds from scene start) ----------
def s_hook(img, d, t):
    x = 160
    text(d, (x, 300), "Programming languages were", SANS(84), INK, appear(t, 0.1))
    text(d, (x, 400), "built by humans, for machines.", SANS(84), INK, appear(t, word_at("hook", "humans") - 0.3))
    text(d, (x, 560), "Now AI writes the code.", SANS(84), MUTED, appear(t, word_at("hook", "Now") - 0.1))
    text(d, (x, 720), "It needs a form of its own.", SERIF_I(104), CORAL, appear(t, word_at("hook", "needs") - 0.2))

CODE = [
    ("id: yabloko/classify-intent", None),
    ("iface: \"sha256:8cb07ab9149d…\"", "iface"),
    ("in:", None), ("  text: String", None),
    ("out:", None), ("  label: Label", None),
    ("effects:", "fx"),
    ("  llm:", "fx"), ("    model: openai/gpt-oss-120b", "fx"), ("    yields: Uncertain<Label>", "fx"),
    ("  net: true", "fx"),
    ("holes:", None), ("  - id: threshold", None),
]
def s_what(img, d, t):
    k = appear(t, 0.0)
    paste_icon(img, 160, 330, 150, k)
    text(d, (340, 330), "graft", SANS(132), INK, k)
    text(d, (164, 520), "one unit = one plain YAML file", SANS4(40), MUTED, appear(t, 0.6))
    chips = [("one canonical spelling", word_at("what", "canonical") - 0.2, CYAN),
             ("every effect declared", word_at("what", "effects") - 0.2, CORAL),
             ("iface hash", word_at("what", "hash") - 0.2, GREEN)]
    for i, (c, at, col) in enumerate(chips):
        kk = appear(t, at)
        if kk > 0:
            y = 610 + i * 84
            d.rounded_rectangle((164, y + (1 - kk) * 18, 164 + 30 + len(c) * 22, y + 60 + (1 - kk) * 18), 30, outline=mix(BG, col, kk), width=2)
            text(d, (190, y + 12), c, MONO5(32), col, kk, dy=18)
    # code card
    ck = appear(t, 0.3, 0.6)
    card(d, (1000, 170, 1780, 920), ck)
    hl = {"iface": appear(t, chips[2][1]), "fx": appear(t, chips[1][1])}
    for i, (ln, tag) in enumerate(CODE):
        kk = appear(t, 0.6 + i * 0.12, 0.3)
        col = INK
        if tag == "fx": col = mix(INK, CORAL, hl["fx"])
        if tag == "iface": col = mix(INK, GREEN, hl["iface"])
        if i == 0: col = mix(INK, CYAN, appear(t, chips[0][1]))
        text(d, (1040, 210 + i * 52), ln, MONO(32), col, kk, dy=8)

TERM = [
    ("$ graft check examples/bugs", "cmd", 0.0),
    ("error[uncertain] bad/route-guess: output `label` is", "err", 1.4),
    ("  Uncertain<Label> but Label is expected; a model's guess", "err", 1.4),
    ("  cannot be used as a plain value.", "err", 1.4),
    ("error[holes] bad/magic-threshold: `min_confidence: 0.8`", "err", None),
    ("  hides a policy choice in working code. Declare a hole,", "err", None),
    ("  or take it as an input", "err", None),
    ("", None, None),
    ("$ graft ship examples/intent yabloko/classify-intent", "cmd", None),
    ("refused: yabloko/classify-intent depends on 1 open hole:", "ref", None),
    ("  yabloko/classify-intent#threshold", "ref", None),
]
def s_guess(img, d, t):
    k = appear(t, 0.0)
    text(d, (160, 120), "Guesses are typed. Choices stay open.", SANS(64), INK, k)
    card(d, (160, 240, 1760, 900), appear(t, 0.1), fill=(12, 13, 19))
    for i, c in enumerate([(255, 95, 86), (255, 189, 46), (39, 201, 63)]):
        d.ellipse((196 + i * 34, 272, 216 + i * 34, 292), fill=mix(BG, c, k))
    times = [0.3, word_at("guess", "Uncertain"), word_at("guess", "Uncertain"), word_at("guess", "Uncertain"),
             word_at("guess", "holes") - 0.8, word_at("guess", "holes") - 0.8, word_at("guess", "holes") - 0.8, 99,
             word_at("guess", "ship") - 0.9, word_at("guess", "refuses"), word_at("guess", "refuses")]
    for i, (ln, kind, _) in enumerate(TERM):
        at = times[i]
        kk = appear(t, at, 0.25)
        if kk <= 0 or not ln: continue
        y = 320 + i * 50
        if kind == "cmd":
            n = int(len(ln) * max(0.0, min(1.0, (t - at) / 0.9)))
            text(d, (200, y), ln[:n], MONO5(31), GREEN, 1.0, dy=0)
        else:
            col = {"err": CORAL, "ref": (255, 189, 46)}[kind]
            text(d, (200, y), ln, MONO(31), col if ln.startswith(("error", "refused")) else INK, kk, dy=6)

BARS = [("Python, one module", 15.4, "fifteen"), ("Python, one file per function", 2.9, "fifteen"), ("Graft field merge", 0.6, "under")]
def s_proof(img, d, t):
    text(d, (160, 120), "Simulated benchmark", SANS(64), INK, appear(t, 0.0))
    text(d, (160, 210), "1,000 pairs of parallel agent edits · share that hit a merge conflict", SANS4(36), MUTED, appear(t, 0.3))
    maxw = 860
    for i, (name, v, cue) in enumerate(BARS):
        at = word_at("proof", cue) - 0.4 + (0.5 if i == 1 else 0)
        kk = appear(t, at, 0.9)
        y = 320 + i * 130
        col = CORAL if name.startswith("Graft") else MUTED
        text(d, (160, y), name, SANS4(36), INK, appear(t, at - 0.2))
        bw = maxw * v / 15.4 * kk
        if kk > 0:
            d.rounded_rectangle((160, y + 54, 160 + max(8, bw), y + 94), 8, fill=mix(BG, col, min(1, kk * 2)))
            text(d, (180 + max(8, bw), y + 52), f"{v * kk:.1f}%", MONO5(36), col, min(1, kk * 2), dy=0)
    sk = appear(t, word_at("proof", "thirty") - 0.3, 0.5)
    if sk > 0:
        card(d, (1300, 320, 1760, 700), sk, edge=CORAL)
        text(d, (1530, 380), "30 / 30", SANS(110), CORAL, sk, anchor="ma")
        text(d, (1530, 530), "seeded bugs caught", SANS4(38), INK, sk, anchor="ma")
        text(d, (1530, 600), "mypy --strict baseline: 5", MONO(28), MUTED, sk, anchor="ma")
    text(d, (160, 760), "Reproduce:  cargo run --release --example bench", MONO(30), DIM, appear(t, 1.0))

def s_outro(img, d, t):
    k = appear(t, 0.0, 0.6)
    paste_icon(img, W / 2 - 400, 360, 180, k)
    text(d, (W / 2 - 190, 370), "graft", SANS(156), INK, k)
    text(d, (W / 2, 610), "a program form for code that AI writes", MONO(40), MUTED, appear(t, 0.5), anchor="ma")
    text(d, (W / 2, 700), "github.com/yablokolabs/graft", MONO5(40), CORAL, appear(t, 1.0), anchor="ma")

SCENES = [("hook", s_hook), ("what", s_what), ("guess", s_guess), ("proof", s_proof), ("outro", s_outro)]

def frame(tt):
    img = background(tt)
    for sid, fn in SCENES:
        l = S[sid]
        start = l["start"] - (LEAD if sid == "hook" else 0.25)
        end = l["end"]
        if start <= tt < end + 0.0:
            local = tt - l["start"]
            layer = img.copy()
            fn(layer, ImageDraw.Draw(layer), local)
            fade_in = ease((tt - start) / 0.35)
            fade_out = 1.0 if sid == "outro" else ease((end - tt) / 0.3)
            a = min(fade_in, fade_out)
            img = Image.blend(img, layer, a)
    return img

def preview(times, path):
    for s in times:
        frame(s).save(f"{path}_{s:05.1f}.png")

if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[2] == "stills":
        os.makedirs(os.path.join(OUT, "stills"), exist_ok=True)
        preview([float(x) for x in sys.argv[3:]], os.path.join(OUT, "stills", "s"))
        sys.exit()
    n = int(TOTAL * FPS)
    p = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
                          "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-preset", "medium",
                          "-crf", "20", "-pix_fmt", "yuv420p", os.path.join(OUT, "video-silent.mp4")], stdin=subprocess.PIPE)
    for i in range(n):
        p.stdin.write(frame(i / FPS).tobytes())
    p.stdin.close()
    p.wait()
    print("frames", n, "total", TOTAL)
