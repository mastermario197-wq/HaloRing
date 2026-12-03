"""HALO RING title logo in Halo 2's logo style, for Elden Ring's title screen.

Letters are drawn as shapes (thin wide strokes, flared wedge serifs, the O as the Halo ring with its
bar and dot), filled with Halo 2's logo gradient (sampled from its loading-screen logo: silver-white
on top, blue below, bright rim at the bottom), dark-outlined, with a blue glow and a Halo ring
behind them on black. Output: the size of Elden Ring's MENU_Title_EldenRing_01 sprite.

usage: make_logo.py <out.png> [width height]
"""
import math
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

SS = 2  # supersampling


def quad(p0, p1, p2, n=10):
    """Quadratic bezier points from p0 to p2 (control p1)."""
    out = []
    for i in range(n + 1):
        t = i / n
        a, b, c = (1 - t) ** 2, 2 * (1 - t) * t, t * t
        out.append((a * p0[0] + b * p1[0] + c * p2[0], a * p0[1] + b * p1[1] + c * p2[1]))
    return out


class Pen:
    """Letter shapes in letter units: cap height 1, y up from the baseline."""

    def __init__(self, draw, x0, base, h):
        self.d, self.x0, self.base, self.h = draw, x0, base, h

    def pt(self, x, y):
        return (self.x0 + x * self.h, self.base - y * self.h)

    def poly(self, pts):
        self.d.polygon([self.pt(x, y) for x, y in pts], fill=255)

    def stem(self, x, w=0.085, fl=0.2, fr=0.2, top=True, bottom=True, y0=0.0, y1=1.0):
        """A vertical stroke whose ends flare into wedge serifs (Halo's letters)."""
        t, fh = 0.022, 0.2  # serif tip thickness, flare height
        l, r = x - w / 2, x + w / 2
        pts = []
        # Left side, bottom to top.
        if bottom:
            pts += [(l - fl, y0), (l - fl, y0 + t)] + quad((l - fl, y0 + t), (l, y0 + t), (l, y0 + fh))[1:]
        else:
            pts += [(l, y0)]
        if top:
            pts += quad((l, y1 - fh), (l, y1 - t), (l - fl, y1 - t)) + [(l - fl, y1), (r + fr, y1), (r + fr, y1 - t)]
            pts += quad((r + fr, y1 - t), (r, y1 - t), (r, y1 - fh))[1:]
        else:
            pts += [(l, y1), (r, y1)]
        if bottom:
            pts += quad((r, y0 + fh), (r, y0 + t), (r + fr, y0 + t)) + [(r + fr, y0)]
        else:
            pts += [(r, y0)]
        self.poly(pts)

    def bar(self, x0, x1, y, t=0.06):
        self.poly([(x0, y - t / 2), (x1, y - t / 2), (x1, y + t / 2), (x0, y + t / 2)])

    def stroke(self, a, b, w):
        """A straight stroke of width w from a to b."""
        dx, dy = b[0] - a[0], b[1] - a[1]
        n = math.hypot(dx, dy)
        ox, oy = -dy / n * w / 2, dx / n * w / 2
        self.poly([(a[0] + ox, a[1] + oy), (b[0] + ox, b[1] + oy), (b[0] - ox, b[1] - oy), (a[0] - ox, a[1] - oy)])

    def foot(self, x, y, w, fl, fr):
        """A flared wedge foot under a stroke ending at (x, y) with width w."""
        t, fh = 0.022, 0.18
        l, r = x - w / 2, x + w / 2
        pts = [(l - fl, y), (l - fl, y + t)] + quad((l - fl, y + t), (l, y + t), (l, y + fh))[1:]
        pts += quad((r, y + fh), (r, y + t), (r + fr, y + t)) + [(r + fr, y)]
        self.poly(pts)

    def ring(self, cx, cy, a, b, t, gap0, gap1, steps=180):
        """An elliptical ring (outer radii a, b; thickness t) open between angles gap0..gap1 (deg)."""
        ang0, ang1 = gap1, gap0 + 360
        outer = [(cx + a * math.cos(math.radians(g)), cy + b * math.sin(math.radians(g)))
                 for g in np.linspace(ang0, ang1, steps)]
        inner = [(cx + (a - t) * math.cos(math.radians(g)), cy + (b - t) * math.sin(math.radians(g)))
                 for g in np.linspace(ang1, ang0, steps)]
        self.poly(outer + inner)

    def ellipse(self, cx, cy, a, b):
        x0, y0 = self.pt(cx - a, cy + b)
        x1, y1 = self.pt(cx + a, cy - b)
        self.d.ellipse([x0, y0, x1, y1], fill=255)


# Letter widths (advance, cap heights) and drawing, Halo 2 style.
def H(p):
    p.stem(0.18, fl=0.16, fr=0.16)
    p.stem(1.12, fl=0.16, fr=0.16)
    p.bar(0.2, 1.1, 0.5, 0.055)
    return 1.3


def A(p):
    apex = (0.62, 0.97)
    p.stroke((0.12, 0.02), (apex[0] - 0.01, apex[1]), 0.05)
    p.stroke((1.12, 0.02), (apex[0] + 0.01, apex[1]), 0.11)
    # One clean point over where the strokes meet.
    p.poly([(apex[0] - 0.05, 0.9), (apex[0] + 0.1, 0.9), (apex[0] + 0.02, 1.03)])
    p.foot(0.12, 0.0, 0.06, 0.2, 0.08)
    p.foot(1.12, 0.0, 0.12, 0.1, 0.2)
    p.bar(0.36, 0.92, 0.33, 0.05)
    return 1.35


def L(p):
    p.stem(0.18, fl=0.16, fr=0.16, bottom=False, y0=0.04)
    # The long foot, rising at its tip.
    p.poly([(0.02, 0.0), (1.0, 0.0), (1.06, 0.16), (0.98, 0.07), (0.25, 0.07), (0.25, 0.2), (0.135, 0.2),
            (0.135, 0.022), (0.02, 0.022)])
    return 1.15


def O(p):
    # The Halo ring: open on the right, a bar through the gap and a dot in the middle.
    cx, cy, a, b = 0.64, 0.5, 0.62, 0.5
    p.ring(cx, cy, a, b, 0.085, -24, 24)
    p.bar(cx + 0.16, cx + a + 0.04, cy, 0.04)
    p.ellipse(cx, cy, 0.11, 0.07)
    return 1.35


def R(p):
    p.stem(0.18, fl=0.16, fr=0.05)
    # The bowl: a half ring from the top to the middle.
    cx, cy, a, b = 0.6, 0.75, 0.42, 0.25
    pts_o = [(cx + a * math.cos(math.radians(g)), cy + b * math.sin(math.radians(g))) for g in np.linspace(90, -90, 60)]
    pts_i = [(cx + (a - 0.085) * math.cos(math.radians(g)), cy + (b - 0.06) * math.sin(math.radians(g))) for g in np.linspace(-90, 90, 60)]
    p.poly([(0.2, 1.0)] + pts_o + [(0.2, 0.5), (0.2, 0.56)] + pts_i + [(0.2, 0.94)])
    # The leg, with a flared foot.
    p.stroke((0.45, 0.52), (1.02, 0.02), 0.1)
    p.foot(1.02, 0.0, 0.12, 0.08, 0.2)
    return 1.3


def I(p):
    p.stem(0.22, fl=0.16, fr=0.16)
    return 0.45


def N(p):
    p.stem(0.16, w=0.06, fl=0.16, fr=0.08, top=False, y1=0.97)
    p.stem(1.08, w=0.06, fl=0.08, fr=0.16, bottom=False, y0=0.03)
    p.stroke((0.16, 1.0), (1.08, 0.0), 0.12)
    p.poly([(0.0, 1.0), (0.24, 1.0), (0.24, 0.978), (0.0, 0.978)])
    p.poly([(1.0, 0.0), (1.24, 0.0), (1.24, 0.022), (1.0, 0.022)])
    return 1.3


def G(p):
    # The Halo ring open at the top right, with a bar pointing in at mid height.
    cx, cy, a, b = 0.64, 0.5, 0.62, 0.5
    p.ring(cx, cy, a, b, 0.085, 18, 58)
    p.bar(cx + 0.12, cx + a, cy, 0.06)
    p.poly([(cx + a - 0.085, cy), (cx + a, cy), (cx + a, cy + 0.12), (cx + a - 0.085, cy + 0.12)])
    return 1.35


def space(p):
    return 0.55


LETTERS = [H, A, L, O, space, R, I, N, G]
GAP = 0.14


def text_mask(width, height, cap):
    """The letters' mask, centred, at supersampled size."""
    W, Hh = width * SS, height * SS
    capx = cap * SS
    total = sum(f(Pen(ImageDraw.Draw(Image.new("L", (8, 8))), 0, 0, 1)) for f in LETTERS) + GAP * (len(LETTERS) - 1)
    m = Image.new("L", (W, Hh), 0)
    d = ImageDraw.Draw(m)
    x = (W - total * capx) / 2
    base = Hh / 2 + capx / 2
    for f in LETTERS:
        adv = f(Pen(d, x, base, capx))
        x += (adv + GAP) * capx
    # Stroke ends that poke past the baseline or the cap line (the A's point may rise a little).
    d.rectangle([0, base + 1, W, Hh], fill=0)
    d.rectangle([0, 0, W, base - capx * 1.035], fill=0)
    return m, base, capx


def gradient(h, top_y, cap):
    """Halo 2's logo colours by height through the letters (0 = cap top, 1 = baseline)."""
    stops = [(0.0, (193, 196, 207)), (0.06, (240, 245, 250)), (0.42, (229, 233, 241)), (0.55, (200, 210, 235)),
             (0.68, (165, 178, 219)), (0.78, (135, 155, 215)), (0.9, (107, 123, 203)), (0.97, (96, 112, 196)),
             (1.0, (197, 215, 255))]
    col = np.zeros((h, 3), np.float32)
    for y in range(h):
        f = (y - top_y) / cap
        f = min(max(f, 0.0), 1.0)
        for (a, ca), (b, cb) in zip(stops, stops[1:]):
            if a <= f <= b:
                k = (f - a) / (b - a) if b > a else 0
                col[y] = [ca[i] + (cb[i] - ca[i]) * k for i in range(3)]
                break
    return col


def halo_ring(W, H):
    """A Halo ring seen edge-on behind the text: a thin bright ellipse with a blue glow."""
    ring = Image.new("L", (W, H), 0)
    d = ImageDraw.Draw(ring)
    cx, cy = W / 2, H / 2
    rx, ry = W * 0.47, H * 0.2
    for k, width in ((0, 10 * SS), ):
        d.ellipse([cx - rx, cy - ry, cx + rx, cy + ry], outline=255, width=width)
    return ring.rotate(-6, resample=Image.BICUBIC, center=(cx, cy))


def main():
    out = sys.argv[1]
    width = int(sys.argv[2]) if len(sys.argv) > 2 else 2532
    height = int(sys.argv[3]) if len(sys.argv) > 3 else 1532
    units = sum(f(Pen(ImageDraw.Draw(Image.new("L", (8, 8))), 0, 0, 1)) for f in LETTERS) + GAP * (len(LETTERS) - 1)
    cap = int(width * 0.86 / units)
    mask, base, capx = text_mask(width, height, cap)
    W, Hh = mask.size
    top_y = base - capx

    m = np.asarray(mask, np.float32) / 255
    # Dark outline, glow and the ring.
    outline = np.asarray(mask.filter(ImageFilter.MaxFilter(2 * SS * 2 + 1)), np.float32) / 255
    glow = np.asarray(mask.filter(ImageFilter.GaussianBlur(28 * SS)), np.float32) / 255
    ring = np.asarray(halo_ring(W, Hh), np.float32) / 255
    ring_glow = np.asarray(halo_ring(W, Hh).filter(ImageFilter.GaussianBlur(22 * SS)), np.float32) / 255
    # The ring passes behind the letters: hide it near them.
    near = np.asarray(mask.filter(ImageFilter.MaxFilter(12 * SS + 1)).filter(ImageFilter.GaussianBlur(6 * SS)), np.float32) / 255

    img = np.zeros((Hh, W, 3), np.float32)
    # Space-black, with the ring's glow and line.
    img += ring_glow[..., None] * np.array([40, 90, 255], np.float32) * 1.6
    img += (ring * (1 - near))[..., None] * np.array([170, 205, 255], np.float32)
    img += glow[..., None] * np.array([30, 70, 220], np.float32) * 1.4
    # Outline, then the chrome letters with a highlight along their top edges.
    img = img * (1 - outline[..., None]) + outline[..., None] * np.array([8, 12, 40], np.float32)
    col = gradient(Hh, top_y, capx)
    letters = np.repeat(col[:, None, :], W, axis=1)
    shifted = np.zeros_like(m)
    s = 3 * SS
    shifted[s:] = m[:-s]
    top_edge = np.clip(m - shifted, 0, 1)
    letters = letters + top_edge[..., None] * 40
    img = img * (1 - m[..., None]) + letters * m[..., None]
    img = np.clip(img, 0, 255).astype(np.uint8)
    final = Image.fromarray(img, "RGB").resize((width, height), Image.LANCZOS)
    final.save(out)
    print(f"{out}: {width}x{height}, letters {cap} px tall")


if __name__ == "__main__":
    main()
