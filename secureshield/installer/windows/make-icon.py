#!/usr/bin/env python3
"""Render secureshield.ico (16–256 px) from the brand shield shape. Requires Pillow."""
from PIL import Image, ImageDraw
import pathlib

BRAND = (24, 88, 214, 255)      # --ss-color-brand (light)
WHITE = (255, 255, 255, 255)

def shield(size: int) -> Image.Image:
    s = size * 4                 # supersample for smooth edges
    im = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    m = s * 0.08
    top, bottom, left, right = m, s - m, s * 0.14, s * 0.86
    mid = s / 2
    pts = [(mid, top), (right, top + s * 0.12), (right, s * 0.48),
           (mid + s * 0.18, s * 0.78), (mid, bottom), (mid - s * 0.18, s * 0.78),
           (left, s * 0.48), (left, top + s * 0.12)]
    d.polygon(pts, fill=BRAND)
    w = max(4, int(s * 0.09))
    d.line([(s * 0.33, s * 0.50), (s * 0.45, s * 0.62), (s * 0.68, s * 0.36)], fill=WHITE, width=w, joint="curve")
    return im.resize((size, size), Image.LANCZOS)

out = pathlib.Path(__file__).with_name("secureshield.ico")
sizes = [16, 24, 32, 48, 64, 128, 256]
shield(256).save(out, sizes=[(n, n) for n in sizes])
print("wrote", out)
