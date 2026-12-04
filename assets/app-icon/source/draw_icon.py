#!/usr/bin/env python3
"""Draws the PadCraft icon: an engraved owl with a pencil. Original work; standard library only.

Writes ../padcraft.svg. packaging/icons.sh turns it into the raster files.
"""
import math
import random
from pathlib import Path

INK, PAPER, FIELD = "#0b0b0c", "#efe9dc", "#d08c0b"
rng = random.Random(7)
out = []


def path(d, fill="none", stroke=None, width=0, extra=""):
    s = f' stroke="{stroke}" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"' if stroke else ""
    out.append(f'<path d="{d}" fill="{fill}"{s}{extra}/>')


def stroke_line(x, y, angle, length, width, color=INK, bend=0.18):
    """A tapered engraving stroke: a thin curved sliver."""
    dx, dy = math.cos(angle), math.sin(angle)
    ex, ey = x + dx * length, y + dy * length
    mx, my = (x + ex) / 2 - dy * length * bend, (y + ey) / 2 + dx * length * bend
    path(
        f"M{x:.1f} {y:.1f}Q{mx - dy * width:.1f} {my + dx * width:.1f} {ex:.1f} {ey:.1f}"
        f"Q{mx + dy * width:.1f} {my - dx * width:.1f} {x:.1f} {y:.1f}Z",
        fill=color,
    )


BODY = ("M92 540C70 430 84 340 118 282C100 232 96 176 106 128C108 100 106 72 98 44"
        "C138 58 170 80 194 104C214 96 234 92 256 92C278 92 298 96 318 104C342 80 374 58 414 44"
        "C406 72 404 100 406 128C416 176 412 232 394 282C428 340 442 430 420 540Z")

out.append('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">')
out.append('<defs><clipPath id="tile"><rect x="6" y="6" width="500" height="500" rx="106"/></clipPath>'
           f'<clipPath id="owl"><path d="{BODY}"/></clipPath></defs>')
out.append(f'<rect width="512" height="512" rx="112" fill="{FIELD}"/>')
out.append('<g clip-path="url(#tile)">')
path(BODY, fill=PAPER, stroke=INK, width=8)

# Plumage inside the silhouette.
out.append('<g clip-path="url(#owl)">')
# Shaded flanks: strokes that crowd toward the edges.
for _ in range(900):
    side = rng.choice((-1, 1))
    t = rng.random() ** 2.2
    x = 256 + side * (172 - t * 110)
    y = rng.uniform(60, 520)
    angle = math.pi / 2 - side * 0.35 + rng.uniform(-0.18, 0.18)
    stroke_line(x, y, angle, rng.uniform(12, 30), rng.uniform(1.4, 3.6) * (1 - t * 0.5))
# Breast: rows of small chevrons.
for row in range(9):
    y = 306 + row * 25
    for col in range(-5, 6):
        x = 256 + col * 25 + (12 if row % 2 else 0) + rng.uniform(-3, 3)
        if abs(x - 256) > 118:
            continue
        s = 7 + row * 0.4
        path(f"M{x - s:.1f} {y:.1f}Q{x - s / 3:.1f} {y + s * .5:.1f} {x:.1f} {y + s * 1.25:.1f}"
             f"Q{x + s / 3:.1f} {y + s * .5:.1f} {x + s:.1f} {y:.1f}Q{x:.1f} {y + s * .55:.1f} {x - s:.1f} {y:.1f}Z", fill=INK)
# Wings: long feathers down each side.
for side in (-1, 1):
    wing = (f"M{256 + side * 138} 290C{256 + side * 96} 350 {256 + side * 92} 440 {256 + side * 122} 530"
            f"L{256 + side * 200} 540C{256 + side * 196} 420 {256 + side * 176} 340 {256 + side * 138} 290Z")
    path(wing, fill=PAPER, stroke=INK, width=7)
    for i in range(7):
        x = 256 + side * (118 + i * 9)
        path(f"M{x} {342 + i * 6}Q{x - side * 14} {430 + i * 5} {x + side * 6} 530", stroke=INK, width=6.5 - i * .4)
        for j in range(9):
            stroke_line(x - side * 3, 360 + i * 6 + j * 19, math.pi / 2 - side * 0.8, 15, 1.7)
# Crown and ear tufts: strokes fanning up from between the eyes.
for _ in range(330):
    x = rng.uniform(100, 412)
    y = rng.uniform(52, 168)
    angle = math.atan2(y - 235, x - 256) + rng.uniform(-0.12, 0.12)
    if math.hypot(x - 186, y - 200) < 82 or math.hypot(x - 326, y - 200) < 82:
        continue
    stroke_line(x, y, angle, rng.uniform(13, 28), rng.uniform(1.3, 3.2))
for side in (-1, 1):
    for i in range(8):
        stroke_line(256 + side * (66 + i * 8), 112 + i * 1.5, math.atan2(-60, side * (52 + i * 3)), 62 - i * 3, 4.2)
out.append("</g>")

# Facial discs with radiating strokes.
for cx in (184, 328):
    out.append(f'<circle cx="{cx}" cy="206" r="78" fill="{PAPER}"/>')
    for i in range(96):
        a = i / 96 * math.tau + rng.uniform(-0.02, 0.02)
        r = rng.uniform(48, 58)
        stroke_line(cx + math.cos(a) * r, 206 + math.sin(a) * r, a, 76 - r + rng.uniform(-4, 4), 1.5, bend=0.1)
    out.append(f'<circle cx="{cx}" cy="206" r="78" fill="none" stroke="{INK}" stroke-width="7"/>')
# Eyes.
for cx in (184, 328):
    out.append(f'<circle cx="{cx}" cy="206" r="43" fill="{FIELD}" stroke="{INK}" stroke-width="9"/>')
    out.append(f'<circle cx="{cx}" cy="208" r="23" fill="{INK}"/>')
    out.append(f'<circle cx="{cx + 10}" cy="197" r="7.5" fill="{PAPER}"/>')
# Brows.
path("M100 134C150 128 214 142 256 188C298 142 362 128 412 134C372 148 300 164 256 220C212 164 140 148 100 134Z", fill=INK)
# Beak.
path("M232 226Q256 214 280 226Q276 268 256 290Q236 268 232 226Z", fill=INK)
path("M247 232Q246 252 255 270", stroke=PAPER, width=4)

# The pencil, held across the breast.
out.append('<g transform="translate(262 392) rotate(-22)">')
path("M-168 -23H112V23H-168Z", fill=PAPER, stroke=INK, width=9)
path("M-168 -7H112M-168 8H112", stroke=INK, width=5)
path("M112 -23L176 0L112 23Z", fill=PAPER, stroke=INK, width=9)
path("M152 -9L176 0L152 9Z", fill=INK, stroke=INK, width=6)
path("M-168 -23H-196Q-208 -23 -208 -11V11Q-208 23 -196 23H-168Z", fill=INK, stroke=INK, width=9)
path("M-150 -23V23M-136 -23V23", stroke=INK, width=6)
out.append("</g>")
# Talons gripping it.
for fx, fy in ((196, 420), (318, 370)):
    for i in range(3):
        x = fx + i * 21
        y = fy - i * 8.5
        path(f"M{x - 8} {y - 28}C{x + 14} {y - 24} {x + 17} {y + 8} {x + 6} {y + 30}L{x - 2} {y + 42}C{x - 3} {y + 24} {x - 14} {y + 6} {x - 8} {y - 28}Z",
             fill=PAPER, stroke=INK, width=6)
        path(f"M{x + 6} {y + 28}L{x - 2} {y + 43}L{x - 3} {y + 24}Z", fill=INK)
out.append("</g></svg>")
Path(__file__).resolve().parent.parent.joinpath("padcraft.svg").write_text("\n".join(out) + "\n")
