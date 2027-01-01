#!/usr/bin/env python3
"""TinyDictation icon: vector-style mic + soundwave on a rounded
indigo/teal tile, drawn programmatically (supersampled) at every size.
Regenerate: python assets/generate_icon.py   (needs Pillow)"""
from PIL import Image, ImageDraw
import pathlib

OUT = pathlib.Path(__file__).parent
SIZES = [16, 20, 24, 32, 48, 64, 128, 256]
SS = 4  # supersample factor

def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))

def draw(size, recording=False):
    s = size * SS
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    # Rounded tile with vertical indigo -> deep teal gradient.
    top, bottom = (79, 70, 229), (8, 94, 110)
    tile = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    td = ImageDraw.Draw(tile)
    for y in range(s):
        td.line([(0, y), (s, y)], fill=lerp(top, bottom, y / s) + (255,))
    mask = Image.new("L", (s, s), 0)
    md = ImageDraw.Draw(mask)
    inset = s * 0.03
    md.rounded_rectangle([inset, inset, s - inset, s - inset], radius=s * 0.22, fill=255)
    img.paste(tile, (0, 0), mask)
    d = ImageDraw.Draw(img)
    white = (255, 255, 255, 255)
    teal = (45, 212, 191, 255)
    # Microphone capsule (left of centre) + cradle arc + stem + base.
    cx, cy = s * 0.42, s * 0.40
    w, h = s * 0.20, s * 0.38
    d.rounded_rectangle([cx - w/2, cy - h/2, cx + w/2, cy + h/2], radius=w/2, fill=white)
    # Mic grille: three horizontal slots in tile colour.
    for i in range(3):
        gy = cy - h*0.22 + i * h*0.20
        d.rounded_rectangle([cx - w*0.24, gy, cx + w*0.24, gy + h*0.07],
                            radius=h*0.035, fill=(37, 84, 160, 255))
    arc_w = max(2, int(s * 0.045))
    r = s * 0.20
    d.arc([cx - r, cy - r*0.55, cx + r, cy + r*1.45], start=15, end=165, fill=white, width=arc_w)
    d.line([(cx, cy + r*1.42), (cx, s * 0.80)], fill=white, width=arc_w)
    d.line([(cx - s*0.11, s*0.80), (cx + s*0.11, s*0.80)], fill=white, width=arc_w)
    # Soundwave bars (right side), teal -> white.
    bars = [0.14, 0.26, 0.38, 0.26, 0.14]
    bw = s * 0.045
    x0 = s * 0.66
    for i, bh in enumerate(bars):
        x = x0 + i * s * 0.065
        col = teal if i % 2 == 0 else white
        d.rounded_rectangle([x, s*0.44 - s*bh/2, x + bw, s*0.44 + s*bh/2],
                            radius=bw/2, fill=col)
    if recording:
        r = s * 0.13
        d.ellipse([s - r*2 - s*0.04, s*0.04, s - s*0.04, r*2 + s*0.04],
                  fill=(239, 68, 68, 255), outline=white, width=max(2, int(s*0.03)))
    return img.resize((size, size), Image.LANCZOS)

def main():
    for recording, stem in [(False, "icon"), (True, "icon-recording")]:
        frames = [draw(size, recording) for size in SIZES]
        frames[-1].save(OUT / f"{stem}.ico", format="ICO",
                        sizes=[(s, s) for s in SIZES], append_images=frames[:-1])
        for size, frame in zip(SIZES, frames):
            frame.save(OUT / f"{stem}-{size}.png")
    print("wrote", sorted(p.name for p in OUT.glob("icon*")))

if __name__ == "__main__":
    main()
