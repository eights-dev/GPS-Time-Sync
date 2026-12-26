# Regenerates assets/icon.* (pip install cairocffi pillow; python tools/make_icons.py).
# Same design as the tray icon (src/tray.rs), anti-aliased, rendered natively at every size.
import math, cairocffi as cairo
from PIL import Image
import os
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
GREEN = (46/255, 160/255, 67/255)
EDGE = (28/255, 110/255, 45/255)

def render(size):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    c = cairo.Context(s)
    cx = cy = size / 2
    r = size / 2 - max(0.5, size * 0.02)
    # disc
    c.arc(cx, cy, r, 0, 2 * math.pi); c.set_source_rgb(*GREEN); c.fill_preserve()
    c.set_line_width(max(1.0, size * 0.03)); c.set_source_rgb(*EDGE); c.stroke()
    c.set_source_rgb(1, 1, 1)
    # ring (same proportions as the tray icon: radius 0.55r, width 0.10 of size)
    c.set_line_width(size * 0.10); c.arc(cx, cy, r * 0.55, 0, 2 * math.pi); c.stroke()
    # crosshair to 0.85r, width 0.09 of size
    w, L = size * 0.09, r * 0.85
    c.rectangle(cx - w / 2, cy - L, w, 2 * L); c.fill()
    c.rectangle(cx - L, cy - w / 2, 2 * L, w); c.fill()
    # centre dot
    c.arc(cx, cy, size * 0.11, 0, 2 * math.pi); c.fill()
    # cairo ARGB32 is premultiplied BGRA -> straight RGBA
    data = bytes(s.get_data())
    px = bytearray(size * size * 4)
    for i in range(0, len(data), 4):
        b, g, rr, a = data[i:i + 4]
        if a:
            px[i:i + 4] = bytes((min(255, rr * 255 // a), min(255, g * 255 // a), min(255, b * 255 // a), a))
    return Image.frombytes("RGBA", (size, size), bytes(px))

imgs = {n: render(n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024)}
for n in (32, 64, 128, 256, 512, 1024):
    imgs[n].save(f"{OUT}/icon-{n}.png")
imgs[512].save(f"{OUT}/icon.png")
ico = [16, 20, 24, 32, 40, 48, 64, 128, 256]
imgs[256].save(f"{OUT}/icon.ico", sizes=[(n, n) for n in ico], append_images=[imgs[n] for n in ico if n != 256])
icns = [16, 32, 64, 128, 256, 512, 1024]
imgs[1024].save(f"{OUT}/icon.icns", append_images=[imgs[n] for n in icns if n != 1024])
print("done")
