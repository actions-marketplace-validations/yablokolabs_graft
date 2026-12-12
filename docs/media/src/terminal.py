import os, subprocess, textwrap
from PIL import Image, ImageDraw, ImageFont
F=os.path.expanduser("~/.fonts")
M=ImageFont.truetype(F+"/GeistMono-400-normal.ttf",17); MB=ImageFont.truetype(F+"/GeistMono-600-normal.ttf",17)
W,H=1100,600; FPS=12; LH=24; COLS=96
BG=(13,15,21); FG=(220,224,232); GREEN=(120,200,140); CORAL=(224,96,58); AMBER=(240,185,70); DIM=(110,118,138)
def wrap(s):
    out=[]
    for ln in s.rstrip("\n").split("\n"):
        if not ln: out.append(""); continue
        w=textwrap.wrap(ln,COLS,subsequent_indent="    ") or [""]
        out+=w
    return out
# Run from the repo root: python3 docs/media/src/terminal.py OUT.gif  (GRAFT=path to the graft binary)
import sys
G=os.environ.get("GRAFT","graft")
def run(cmd, show_exit):
    r=subprocess.run(cmd,shell=True,capture_output=True,text=True)
    return r.stdout+(f"[exit {r.returncode}]\n" if show_exit else "")
CMDS=[("graft check examples/intent",True),("graft ship examples/intent yabloko/classify-intent",True),
      ("graft check examples/bugs | grep -E 'uncertain|units,'",False)]
steps=[(c,run(c.replace("graft",G,1),e)) for c,e in CMDS]
# build an event list of screen states
frames=[]; lines=[]
def snap(n=1,cursor=None):
    for _ in range(n): frames.append((list(lines),cursor))
snap(6,"")
for cmd,out in steps:
    for i in range(len(cmd)+1):
        lines_tmp=lines+[("$ "+cmd[:i],"cmd")]
        frames.append((lines_tmp,"x"))
    lines.append(("$ "+cmd,"cmd")); snap(4)
    for ln in wrap(out):
        lines.append((ln,"out")); snap(1)
    lines.append(("","out")); snap(22)
def color(s):
    if s.startswith("$"): return GREEN
    if s.startswith("error"): return CORAL
    if s.startswith(("note","refused")): return AMBER
    if s.startswith("[exit"): return DIM
    return FG
p=subprocess.Popen(["ffmpeg","-y","-loglevel","error","-f","rawvideo","-pix_fmt","rgb24","-s",f"{W}x{H}","-r",str(FPS),"-i","-",
  "-vf","split[a][b];[a]palettegen=max_colors=32[p];[b][p]paletteuse=dither=none","-loop","0",sys.argv[1]],stdin=subprocess.PIPE)
for ls,cur in frames:
    img=Image.new("RGB",(W,H),BG); d=ImageDraw.Draw(img)
    d.rectangle((0,0,W,34),fill=(24,27,36))
    for i,c in enumerate([(255,95,86),(255,189,46),(39,201,63)]): d.ellipse((14+i*22,11,26+i*22,23),fill=c)
    d.text((W/2,9),"graft — demo",font=M,fill=DIM,anchor="ma")
    vis=ls[-((H-56)//LH):]
    for i,(s,k) in enumerate(vis):
        y=48+i*LH
        d.text((18,y),s,font=MB if k=="cmd" else M,fill=color(s))
        if cur and i==len(vis)-1: 
            x=18+d.textlength(s,font=MB)+2; d.rectangle((x,y+2,x+9,y+20),fill=FG)
    p.stdin.write(img.tobytes())
p.stdin.close(); p.wait(); print(len(frames)/FPS,"s")
