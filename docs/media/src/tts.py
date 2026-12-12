import json, os, soundfile as sf
D = os.environ.get("KOKORO_DIR", ".")  # folder with kokoro-v1.0.onnx and voices-v1.0.bin
from kokoro_onnx import Kokoro
k = Kokoro(os.path.join(D, "kokoro-v1.0.onnx"), os.path.join(D, "voices-v1.0.bin"))
for i, line in enumerate(json.load(open("narration.json"))):
    s, sr = k.create(line["text"], voice="bm_george", speed=1.06, lang="en-gb")
    sf.write(f"line_{i}_{line['id']}.wav", s, sr)
    print(line["id"], round(len(s)/sr, 2), sr)
