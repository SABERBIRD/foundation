#!/usr/bin/env python3
"""Build the test archive for the window scenarios (docs/ui-scenarios.md): about 40 files of mixed kinds in a few
folders, one byte-identical pair in two folders, one same-pixels pair, one smaller copy, notes, text, a PDF and a
recording. Usage: make_archive.py SOURCE_DIR (the folder is made anew)."""
import math, os, random, zlib, shutil, struct, sys, wave
from PIL import Image, ImageDraw

src = sys.argv[1]
shutil.rmtree(src, ignore_errors=True)
rnd = random.Random(7)

def picture(path, seed, size=(800, 600), quality=90):
    r = random.Random(seed)
    im = Image.new("RGB", size, (r.randrange(256), r.randrange(256), r.randrange(256)))
    d = ImageDraw.Draw(im)
    for _ in range(14):
        x, y, s = r.randrange(size[0]), r.randrange(size[1]), r.randrange(30, 160)
        d.ellipse([x - s, y - s, x + s, y + s], fill=(r.randrange(256), r.randrange(256), r.randrange(256)))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    im.save(path, quality=quality)
    return im

for folder, n in [("Гори", 12), ("Море", 12), ("Місто", 10)]:
    for i in range(n):
        size = (800, 600) if i % 3 else (600, 800)
        picture(f"{src}/{folder}/{folder.lower()}-{i:02}.jpg", zlib.crc32(f"{folder}{i}".encode()), size)

# byte-identical pair in two folders, same pixels saved twice, a smaller copy
os.makedirs(f"{src}/Різне", exist_ok=True)
shutil.copy(f"{src}/Гори/гори-01.jpg", f"{src}/Різне/гори-01.jpg")
im = picture(f"{src}/Різне/квиток.png", 99, (1000, 750))
os.makedirs(f"{src}/Документи", exist_ok=True)
im.save(f"{src}/Документи/квиток.png", optimize=True)
big = picture(f"{src}/Море/вершина.jpg", 123, (1600, 1200))
big.resize((1200, 900)).save(f"{src}/Море/вершина-копія.jpg", quality=80)

# a pixel animation as GIF and its first frame as PNG: the same pixels, two files («Схожі», never «Дублікати»)
frames = []
for k in range(3):
    f = Image.new("RGB", (64, 64), (20, 20, 40))
    d = ImageDraw.Draw(f)
    d.rectangle([8 + k * 12, 20, 24 + k * 12, 36], fill=(240, 200, 40))
    d.rectangle([0, 52, 63, 63], fill=(60, 160, 60))
    frames.append(f)
frames[0].save(f"{src}/Різне/кадр.png")
frames[0].save(f"{src}/Різне/анімація.gif", save_all=True, append_images=frames[1:], duration=200, loop=0)

# notes and text
os.makedirs(f"{src}/Нотатки", exist_ok=True)
for i, t in enumerate(["# Список покупок\n\nхліб, молоко, кава\n", "# Похід\n\nвзяти намет і ліхтарик\n"]):
    open(f"{src}/Нотатки/нотатка-{i}.md", "w").write(t)
open(f"{src}/Документи/лист.txt", "w").write("Привіт! Це просто текстовий файл для перевірки.\n")

# the smallest valid PDF with one line of text
pdf = b"""%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj
4 0 obj<</Length 44>>stream
BT /F1 18 Tf 20 100 Td (Skrynia test) Tj ET
endstream endobj
5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj
trailer<</Root 1 0 R>>
%%EOF
"""
open(f"{src}/Документи/звіт.pdf", "wb").write(pdf)

# a short recording
with wave.open(f"{src}/Документи/голосове.wav", "w") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
    w.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(2 * math.pi * 440 * k / 16000))) for k in range(16000 * 2)))
print(sum(len(f) for _, _, f in os.walk(src)), "files in", src)
