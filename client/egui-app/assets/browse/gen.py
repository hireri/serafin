#!/usr/bin/env python3
"""Writes the Browse tile covers (search page) in Metrolist's cover style: a diagonal gradient crossed by bands that run edge to
edge in neighbouring hues (each genre with its own edge character and layout, plus a small detail), and an accent strip along the bottom where the app draws the label. Film grain over all of it. Writes
<name>.svg and a 2x <name>.webp the app embeds. Needs resvg and cwebp. Run: python3 gen.py"""
import math
import os
import random
import subprocess

HERE = os.path.dirname(os.path.abspath(__file__))
W, H = 344, 200
STRIP = 50  # a quarter of H; live.rs browse_tiles draws the label there


A = H - STRIP  # bottom of the art, top of the strip


def P(pts):
    return "M" + " L".join(f"{x:.1f},{y:.1f}" for x, y in pts) + "Z"


def wave(y, amp, period, phase=0):
    return [(x, y + amp * math.sin((x / period + phase) * 2 * math.pi)) for x in range(-4, W + 6, 4)]


def band(top, bottom):
    """Region between two left-to-right edges."""
    return P(top + bottom[::-1])


def petal(x, y, s, rot):
    return (f'<path d="M0,-.78 L-.2,-1 C-.75,-.7 -.6,.45 0,1 C.6,.45 .75,-.7 .2,-1Z" '
            f'transform="translate({x} {y}) rotate({rot}) scale({s})"/>')


def lumpy(cx, cy, R, seed):
    rng = random.Random(seed)
    k = [(n, rng.uniform(.03, .08), rng.uniform(0, 6.3)) for n in (2, 3, 5)]
    return P([(cx + R * (1 + sum(a * math.sin(n * t + p) for n, a, p in k)) * math.cos(t), cy + R * (1 + sum(a * math.sin(n * t + p) for n, a, p in k)) * math.sin(t))
              for t in (2 * math.pi * i / 240 for i in range(240))])


def star(cx, cy, R, r, n, rot=0):
    return P([(cx + (R if i % 2 == 0 else r) * math.cos(math.pi * i / n + rot), cy + (R if i % 2 == 0 else r) * math.sin(math.pi * i / n + rot)) for i in range(2 * n)])


# Edge profiles: y(x) for a curve that runs right across the tile. Their character carries the genre.
TAU = 2 * math.pi
smooth = lambda y0, amp, per, ph=0: lambda x: y0 + amp * math.sin(TAU * (x / per + ph))
crest = lambda y0, amp, per, ph=0: lambda x: y0 + amp * abs(math.sin(math.pi * (x / per + ph))) ** .75  # sharp peaks, round troughs
scallop = lambda y0, amp, per, ph=0: lambda x: y0 - amp * abs(math.sin(math.pi * (x / per + ph)))  # round bumps, sharp valleys
tongue = lambda y0, amp, per, ph=0, k=3: lambda x: y0 - amp * max(0, math.sin(TAU * (x / per + ph))) ** k  # flames rising
step = lambda y0, amp, per, ph=0: lambda x: y0 + amp * math.tanh(3 * math.sin(TAU * (x / per + ph)))  # soft-cornered blocks
def jag(y0, amps, per):
    def f(x):
        i, t = divmod((x + 1000) / per, 1)
        return y0 - amps[int(i) % len(amps)] * (1 - abs(2 * t - 1))
    return f


def layers(edges, fills, rot=0):
    """Bands between successive edges (the last runs to well past the bottom), sampled wide so a rotation never shows an end."""
    xs = range(-260, W + 262, 2)
    out = []
    for k, fill in enumerate(fills):
        top = [(x, edges[k](x)) for x in xs]
        bot = [(x, edges[k + 1](x)) for x in xs] if k + 1 < len(edges) else [(x, 700) for x in xs]
        out.append(f'<path d="{P(top + bot[::-1])}" fill="{fill}"/>')
    return f'<g transform="rotate({rot} {W / 2} {A / 2})">{"".join(out)}</g>'


def ripples(cx, cy, radii, fills, amp=0, n=0):
    """Rings spreading out of a point off the tile, optionally rippled; drawn big to small so each band shows as a ring."""
    out = []
    for r, fill in sorted(zip(radii, fills), reverse=True):
        out.append(f'<path d="{P([(cx + r * (1 + amp * math.sin(n * t)) * math.cos(t), cy + r * (1 + amp * math.sin(n * t)) * math.sin(t)) for t in (TAU * i / 720 for i in range(720))])}" fill="{fill}"/>')
    return "".join(out)


def dots(pts, fill, op=.85):
    return "".join(f'<circle cx="{x}" cy="{y}" r="{r}" fill="{fill}" fill-opacity="{op}"/>' for x, y, r in pts)


ART = {
    # Chill: a calm sea, two slow wide swells.
    "chill": lambda a, b, lt, dp: layers([smooth(84, 6, 300), smooth(112, 5, 240, .4)], [lt, dp]),
    # Focus: perfect rings spreading out of the corner.
    "focus": lambda a, b, lt, dp: ripples(W + 20, A + 30, [210, 150, 92], [b, lt, dp]),
    # Workout: sharp-crested waves surging up a diagonal.
    "workout": lambda a, b, lt, dp: layers([crest(40, 40, 70), crest(96, 34, 56, .3)], [lt, dp], -16)
        + "".join(f'<rect x="{x}" y="{y}" width="{w}" height="5" rx="2.5" fill="#fff4e0" fill-opacity=".9"/>' for x, y, w in [(26, 24, 46), (46, 38, 30), (16, 52, 38)]),
    # Sleep: soft rolling hills under a crescent moon and stars.
    "sleep": lambda a, b, lt, dp: layers([smooth(100, 12, 420, .1), smooth(128, 9, 300, .6)], [lt, dp])
        + '<path d="M244,22 A24,24 0 1 0 268,54 A18,18 0 1 1 244,22Z" fill="#fff6d8"/>'
        + dots([(40, 30, 2), (96, 52, 1.5), (150, 22, 2), (196, 64, 1.3), (310, 80, 1.6), (130, 76, 1.2)], "#fff6d8"),
    # Party: a bouncing line with two rhythms in it; confetti.
    "party": lambda a, b, lt, dp: layers([lambda x: 66 + 16 * math.sin(x / 22) + 8 * math.sin(x / 9), lambda x: 116 + 12 * math.sin(x / 18 + 1) + 6 * math.sin(x / 7)], [lt, dp], 8)
        + "".join(f'<rect x="-5" y="-2.5" width="10" height="5" rx="1.5" fill="{c}" transform="translate({x} {y}) rotate({r})"/>' for x, y, r, c in [(40, 20, 20, "#fff"), (96, 34, -30, "#ffe14a"), (150, 16, 50, "#fff"), (210, 30, -15, "#5af0ff"), (270, 14, 35, "#ffe14a"), (320, 36, 70, "#fff")]),
    # Commute: long straight-ish lanes streaking past on a diagonal; speed lines.
    "commute": lambda a, b, lt, dp: layers([smooth(58, 3, 500), smooth(84, 3, 460, .3), smooth(110, 3, 520, .6)], [lt, a, dp], -14)
        + "".join(f'<rect x="{x}" y="{y}" width="{w}" height="4" rx="2" fill="#ffffff" fill-opacity=".85" transform="rotate(-14 172 75)"/>' for x, y, w in [(30, 30, 56), (60, 40, 30), (230, 40, 44)]),
    # Anime: soft ripples from the top corner like a pond; drifting petals.
    "anime": lambda a, b, lt, dp: ripples(-30, -40, [200, 130], [lt, dp], .035, 9)
        + f'<g fill="#ffffff" fill-opacity=".92">{petal(270, 46, 13, 30)}{petal(222, 112, 10, -40)}{petal(310, 104, 9, 80)}{petal(300, 20, 7, 120)}</g>',
    # Lo-fi: lazy, uneven dunes; steam curls.
    "lofi": lambda a, b, lt, dp: layers([lambda x: 92 + 10 * math.sin(x / 70) + 6 * math.sin(x / 31 + 1), lambda x: 122 + 7 * math.sin(x / 52 + 2) + 5 * math.sin(x / 23)], [lt, dp])
        + '<path d="M250,74 q-9,-11 0,-22 q9,-11 0,-22 M266,74 q-9,-11 0,-22 q9,-11 0,-22" fill="none" stroke="#fff7e8" stroke-opacity=".85" stroke-width="3" stroke-linecap="round"/>',
    # Pop: bubbly scallops climbing the side; bubbles.
    "pop": lambda a, b, lt, dp: layers([scallop(110, 16, 30), scallop(172, 14, 24, .5)], [lt, dp], -90)
        + "".join(f'<circle cx="{x}" cy="{y}" r="{r}" fill="none" stroke="#ffffff" stroke-opacity=".9" stroke-width="2.5"/>' for x, y, r in [(120, 50, 12), (150, 92, 7), (90, 100, 5), (160, 30, 4)]),
    # Rock: jagged ridges; a bolt.
    "rock": lambda a, b, lt, dp: layers([jag(120, [24, 42, 18, 36, 30, 46, 22], 34), jag(144, [20, 14, 28, 16, 24], 26)], [lt, dp])
        + g(P([(172, 6), (154, 36), (168, 36), (156, 66), (192, 28), (178, 28), (190, 6)]), "#ffe6c8", .95),
    # Hip-hop: chunky blocks bouncing up like a beat.
    "hiphop": lambda a, b, lt, dp: layers([step(70, 18, 64), step(120, 12, 44, .25)], [lt, dp]),
    # Jazz: big sinuous swing bands on a diagonal; one note.
    "jazz": lambda a, b, lt, dp: layers([smooth(62, 24, 220), smooth(112, 20, 220, .06)], [lt, dp], 18)
        + '<g fill="#fff3dc" transform="translate(110 -36)"><ellipse cx="168" cy="96" rx="9" ry="7" transform="rotate(-20 168 96)"/><rect x="175" y="50" width="3" height="46"/><path d="M178,50 q14,6 10,22 q-2,-10 -10,-12Z"/></g>',
}


def g(d, fill, op=1):
    return f'<path d="{d}" fill="{fill}" fill-opacity="{op}"/>'


GRAIN = ('<filter id="grain" x="0" y="0" width="100%" height="100%"><feTurbulence type="fractalNoise" baseFrequency=".85" numOctaves="2" seed="4" stitchTiles="stitch"/>'
         '<feColorMatrix type="saturate" values="0"/><feComponentTransfer><feFuncR type="linear" slope="2.6" intercept="-.8"/><feFuncG type="linear" slope="2.6" intercept="-.8"/>'
         '<feFuncB type="linear" slope="2.6" intercept="-.8"/><feFuncA type="linear" slope="0" intercept="1"/></feComponentTransfer></filter>')

# name: (gradient from, to, shape light, shape deep, strip from, to)
TILES = {
    "chill": ("#86e3cc", "#3cb3ae", "#c2f5e4", "#2593a3", "#1d6a86", "#2a8f9c"),
    "focus": ("#94acff", "#5a6ce6", "#c8d3ff", "#3f4cc4", "#2a2d86", "#4a3cae"),
    "workout": ("#ff8f5c", "#ff4a4f", "#ffc46a", "#d42848", "#9e102c", "#d0223a"),
    "sleep": ("#6e60dc", "#2c2b7c", "#a093ff", "#1b1a52", "#141348", "#2c2172"),
    "party": ("#ff6cc2", "#b44cff", "#ffa6de", "#772ee0", "#561aa4", "#8a1f9c"),
    "commute": ("#72d2ff", "#3a8aff", "#bdeeff", "#285fd6", "#1b3d98", "#2a5abe"),
    "anime": ("#ffb4ce", "#ff78a6", "#ffdbe8", "#de4e88", "#a2265a", "#c63a72"),
    "lofi": ("#ebbd8e", "#c98a6c", "#f7dcb8", "#a6645a", "#5c3838", "#7a4a44"),
    "pop": ("#ffe25c", "#ffae3a", "#fff4a6", "#ff8a38", "#cf4c1c", "#ea6a28"),
    "rock": ("#ff5e4c", "#8e1c2c", "#ff9070", "#4c0f1c", "#1c1416", "#3c1c22"),
    "hiphop": ("#bce35c", "#4ebd6a", "#e2f69c", "#289858", "#18583a", "#22784a"),
    "jazz": ("#4c7cff", "#1c3a9c", "#7ea2ff", "#ffb04c", "#0e1e58", "#1c2e7a"),
}

for name, (a, b, lt, dp, s0, s1) in TILES.items():
    art = A
    shapes = ART[name](a, b, lt, dp)
    body = f'''<defs><linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>
<linearGradient id="strip" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="{s0}"/><stop offset="1" stop-color="{s1}"/></linearGradient>{GRAIN}</defs>
<rect width="{W}" height="{H}" fill="url(#bg)"/>{shapes}
<rect y="{art}" width="{W}" height="{STRIP}" fill="url(#strip)"/>
<rect width="{W}" height="{H}" filter="url(#grain)" opacity=".2" style="mix-blend-mode:overlay"/>'''
    svg = os.path.join(HERE, f"{name}.svg")
    with open(svg, "w") as f:
        f.write(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}">\n{body}\n</svg>\n')
    # The app ships a 2x raster; the SVG stays as the source.
    png = svg[:-4] + ".png"
    subprocess.run(["resvg", "-w", str(W * 2), svg, png], check=True)
    subprocess.run(["cwebp", "-quiet", "-q", "90", png, "-o", svg[:-4] + ".webp"], check=True)
    os.remove(png)
print(" ".join(TILES))
