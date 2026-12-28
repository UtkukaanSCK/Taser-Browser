"""Draw Taser's ready wallpapers: assets/wallpapers/<id>.svg.

Run with Python 3 and no packages: python assets/make_wallpapers.py
The files are generated; change this script, not them. Every picture is made
of gradients and paths only (no filter, no text, no outside reference), so it
stays small and is quick to draw at any size. The top is kept calm, since the
tabs and the toolbar are drawn over it.
"""

import math
import random
from pathlib import Path

W, H = 2560, 1440
OUT = Path(__file__).resolve().parent / "wallpapers"


def linear(name, stops, x1=0, y1=0, x2=0, y2=1):
    body = "".join(stop(*s) for s in stops)
    return f'<linearGradient id="{name}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">{body}</linearGradient>'


def stop(offset, colour, opacity=1):
    alpha = "" if opacity == 1 else f' stop-opacity="{opacity}"'
    return f'<stop offset="{offset}" stop-color="{colour}"{alpha}/>'


def glow(name, colour, strength=1.0):
    """A soft round light: a smooth falloff, so no blur filter is needed."""
    steps = [(0, 1), (0.25, 0.78), (0.5, 0.38), (0.75, 0.1), (1, 0)]
    body = "".join(stop(o, colour, round(a * strength, 3)) for o, a in steps)
    return f'<radialGradient id="{name}">{body}</radialGradient>'


def ellipse(cx, cy, rx, ry, fill, turn=0):
    t = f' transform="rotate({turn} {cx} {cy})"' if turn else ""
    return f'<ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="{fill}"{t}/>'


def rect(fill, extra=""):
    return f'<rect width="{W}" height="{H}" fill="{fill}"{extra}/>'


def smooth(points):
    """A smooth line through the points (Catmull-Rom as cubic curves)."""
    p = [points[0], *points, points[-1]]
    d = f"M{p[1][0]:.0f} {p[1][1]:.0f}"
    for i in range(1, len(p) - 2):
        a, b, c, e = p[i - 1], p[i], p[i + 1], p[i + 2]
        d += (
            f"C{b[0] + (c[0] - a[0]) / 6:.0f} {b[1] + (c[1] - a[1]) / 6:.0f} "
            f"{c[0] - (e[0] - b[0]) / 6:.0f} {c[1] - (e[1] - b[1]) / 6:.0f} {c[0]:.0f} {c[1]:.0f}"
        )
    return d


def hill(base, height, waves, phase, step=160):
    """A rolling line from edge to edge, closed at the bottom."""
    points = []
    for x in range(-step, W + step + 1, step):
        t = x / W * math.tau
        y = base - height * sum(a * math.sin(f * t + phase * (i + 1)) for i, (f, a) in enumerate(waves))
        points.append((x, y))
    return smooth(points) + f"V{H}H{-step}Z"


def ridge(rng, base, height, rough, step=64):
    """A mountain line: midpoint displacement, straight edges."""
    n = 2 ** math.ceil(math.log2(W / step))
    y = [0.0] * (n + 1)
    y[0], y[n] = rng.uniform(-0.3, 0.3), rng.uniform(-0.3, 0.3)
    size, amp = n, 1.0
    while size > 1:
        for i in range(size // 2, n, size):
            y[i] = (y[i - size // 2] + y[i + size // 2]) / 2 + rng.uniform(-amp, amp)
        size //= 2
        amp *= rough
    d = "".join(f"{'L' if i else 'M'}{i * W / n:.0f} {base - v * height:.0f}" for i, v in enumerate(y))
    return d + f"V{H}H0Z"


def path(d, fill, extra=""):
    return f'<path d="{d}" fill="{fill}"{extra}/>'


def stars(rng, count, bottom, colour="#fff"):
    out = []
    for _ in range(count):
        x, y = rng.randrange(W), int(rng.random() ** 1.3 * bottom)
        r = rng.choice((1.2, 1.2, 1.6, 2.2))
        out.append(f'<circle cx="{x}" cy="{y}" r="{r}" opacity="{rng.uniform(0.25, 0.9):.2f}"/>')
    return f'<g fill="{colour}">{"".join(out)}</g>'


def aurora(rng):
    defs = [linear("s", [(0, "#071426"), (0.6, "#0d2b3e"), (1, "#0a1a2a")])]
    body = [rect("url(#s)"), stars(rng, 90, 800)]
    bands = [("#2ee6a6", 0.55, 700, 520, 1250, 250, -14), ("#23b5d3", 0.5, 1500, 430, 1200, 230, -20),
             ("#7a5cff", 0.5, 2150, 620, 1000, 280, -26), ("#2ee6a6", 0.4, 1700, 760, 1300, 170, -10)]
    for i, (colour, a, cx, cy, rx, ry, turn) in enumerate(bands):
        defs.append(glow(f"g{i}", colour, a))
        body.append(ellipse(cx, cy, rx, ry, f"url(#g{i})", turn))
    body.append(path(ridge(rng, 1190, 150, 0.52), "#081a26"))
    body.append(path(ridge(rng, 1310, 90, 0.5), "#04101a"))
    return defs, body


def dunes(rng):
    defs = [linear("s", [(0, "#f3c9a5"), (0.55, "#f7ddc0"), (1, "#f2c79c")]), glow("sun", "#fff4dd", 0.95)]
    body = [rect("url(#s)"), ellipse(1820, 560, 620, 620, "url(#sun)"),
            '<circle cx="1820" cy="560" r="112" fill="#fff6e4"/>']
    tones = [("#e9b183", "#dd9a68"), ("#dd9461", "#c97844"), ("#c9743f", "#ae5a2c"), ("#a9552a", "#853d1c")]
    for i, (top, low) in enumerate(tones):
        defs.append(linear(f"d{i}", [(0, top), (1, low)], x2=0.35))
        body.append(path(hill(850 + i * 155, 95 - i * 6, [(1 + i * 0.25, 1), (2.3, 0.35)], 1.1 + i * 1.7), f"url(#d{i})"))
    return defs, body


def peaks(rng):
    defs = [linear("s", [(0, "#8fb4d8"), (0.55, "#d5e3ee"), (1, "#f4e6df")]), glow("sun", "#fff", 0.8)]
    body = [rect("url(#s)"), ellipse(760, 640, 900, 460, "url(#sun)")]
    tones = ["#a9c1d6", "#7f9fbc", "#587c9d", "#36597a", "#1c3a56"]
    for i, tone in enumerate(tones):
        defs.append(linear(f"m{i}", [(0, tone), (0.9, mix(tone, "#eef3f7", 0.42 - i * 0.08))]))
        body.append(path(ridge(rng, 760 + i * 145, 250 - i * 32, 0.5), f"url(#m{i})"))
    return defs, body


def waves(rng):
    defs = [linear("s", [(0, "#1d4ed8"), (1, "#0ea5b7")], x2=1)]
    body = [rect("url(#s)")]
    tones = ["#2f6bea", "#2f86ee", "#2ba3e6", "#30bcd6", "#52d3c8", "#8fe6cf"]
    for i, tone in enumerate(tones):
        defs.append(linear(f"w{i}", [(0, tone, 0.95), (1, mix(tone, "#0b3a8f", 0.45), 0.95)], x2=0.6))
        body.append(path(hill(480 + i * 165, 135, [(1.1, 1), (2.1, 0.25)], 0.5 + i * 0.55), f"url(#w{i})"))
    return defs, body


def night(rng):
    defs = [linear("s", [(0, "#0b1030"), (0.65, "#232a63"), (1, "#4b3f7f")]), glow("h", "#aab6ff", 0.35),
            glow("c", "#6b5bd6", 0.4)]
    body = [rect("url(#s)"), ellipse(1250, 620, 1700, 330, "url(#c)", -24), stars(rng, 230, 1150),
            ellipse(1980, 420, 420, 420, "url(#h)"), '<circle cx="1980" cy="420" r="92" fill="#eef0ff"/>',
            '<g fill="#cfd4f3"><circle cx="1952" cy="396" r="17"/><circle cx="2010" cy="444" r="23"/><circle cx="1996" cy="378" r="9"/></g>']
    for i, tone in enumerate(("#2b2a62", "#1b1c47", "#0e1030")):
        body.append(path(hill(1110 + i * 110, 60, [(1.4 + i * 0.4, 1), (3.1, 0.3)], 0.8 + i * 2.1), tone))
    return defs, body


def sunset(rng):
    defs = [linear("s", [(0, "#4a2a6b"), (0.35, "#b4467a"), (0.6, "#f2785c"), (0.72, "#fbb668")]), glow("h", "#ffe0a0", 0.85),
            linear("sea", [(0, "#c4567a"), (0.35, "#7c3b78"), (1, "#2c1c4d")])]
    body = [rect("url(#s)"), ellipse(1280, 1000, 1000, 560, "url(#h)"),
            '<circle cx="1280" cy="930" r="150" fill="#ffedc2"/>',
            f'<path d="M0 1010H{W}V{H}H0Z" fill="url(#sea)"/>']
    for i in range(16):
        y = 1024 + i * i * 1.45 + i * 3
        half = 150 - i * 3 + rng.randrange(-46, 60)
        shift = rng.randrange(-24, 25)
        body.append(f'<rect x="{1280 - half + shift}" y="{y:.0f}" width="{half * 2}" height="{4 + i * 0.6:.1f}" rx="4" '
                    f'fill="#ffd9a0" opacity="{0.8 - i * 0.042:.2f}"/>')
    return defs, body


def forest(rng):
    defs = [linear("s", [(0, "#a9cdbd"), (0.6, "#dcebdc"), (1, "#cfe3d2")]), glow("sun", "#fffbe6", 0.9)]
    body = [rect("url(#s)"), ellipse(1700, 520, 900, 520, "url(#sun)")]
    tones = ["#93bda8", "#6a9f88", "#437a66", "#255748", "#11362d"]
    for i, tone in enumerate(tones):
        base, size = 830 + i * 135, 95 + i * 42
        d, x = f"M0 {H}V{base}", -size * 0.3
        while x < W + size:
            tall, wide = size * rng.uniform(1.0, 2.1), size * rng.uniform(0.62, 0.86)
            foot = base + rng.uniform(-14, 14)
            d += f"L{x:.0f} {foot:.0f}"
            for k in range(1, 5):
                d += f"L{x + wide / 2 * k / 4.6:.0f} {foot - tall * k / 4.6:.0f}h{-wide * 0.045:.0f}" if k < 4 else ""
            d += f"L{x + wide / 2:.0f} {foot - tall:.0f}"
            for k in range(3, 0, -1):
                d += f"L{x + wide - wide / 2 * k / 4.6 - wide * 0.045:.0f} {foot - tall * k / 4.6:.0f}h{wide * 0.045:.0f}"
            d += f"L{x + wide:.0f} {foot:.0f}"
            x += wide * rng.uniform(0.42, 0.72)
        defs.append(linear(f"f{i}", [(0, tone), (1, mix(tone, "#e3efe4", 0.3 - i * 0.06))]))
        body.append(path(d + f"V{H}Z", f"url(#f{i})"))
    return defs, body


def ocean(rng):
    defs = [linear("s", [(0, "#0fb5c9"), (0.4, "#0a7fa6"), (1, "#062a4f")]), glow("l", "#c8fbff", 0.55)]
    body = [rect("url(#s)"), ellipse(1280, -60, 1700, 620, "url(#l)")]
    for i in range(7):
        x = 420 + i * 290 + rng.randrange(-60, 60)
        lean, wide = (x - 1280) * 0.55, rng.randrange(60, 170)
        defs.append(linear(f"r{i}", [(0, "#e6ffff", 0.2), (1, "#e6ffff", 0)]))
        body.append(path(f"M{x} 0h{wide}L{x + lean + wide * 2.6:.0f} 1200H{x + lean - wide:.0f}Z", f"url(#r{i})"))
    for _ in range(46):
        x, y, r = rng.randrange(W), rng.randrange(300, H), rng.choice((3, 4, 6, 9, 14))
        body.append(f'<circle cx="{x}" cy="{y}" r="{r}" fill="#dffcff" opacity="{rng.uniform(0.08, 0.32):.2f}"/>')
    body.append(path(hill(1300, 60, [(1.3, 1), (3.2, 0.4)], 2.0), "#05213f"))
    return defs, body


def blossom(rng):
    defs = [linear("s", [(0, "#fbd3df"), (0.6, "#fdeaea"), (1, "#f8cfd8")], x2=0.4), glow("a", "#ffffff", 0.8), glow("b", "#f39ab5", 0.5)]
    body = [rect("url(#s)"), ellipse(1700, 400, 1100, 640, "url(#a)"), ellipse(300, 1250, 1100, 640, "url(#b)")]
    flower = "".join(f'<path d="M0 0C-34 -26 -30 -74 -7 -82L0 -72L7 -82C30 -74 34 -26 0 0Z" transform="rotate({72 * k})"/>' for k in range(5))
    defs.append(f'<g id="f">{flower}<circle r="11" fill="#fff3c9"/></g>')
    branch = [(-60, 1180), (300, 1050), (640, 1010), (980, 860), (1240, 830), (1520, 690)]
    body.append(f'<path d="{smooth(branch)}" fill="none" stroke="#8a4b5c" stroke-width="20" stroke-linecap="round"/>')
    for a, b in (((640, 1010), (800, 1190)), ((980, 860), (1010, 660)), ((300, 1050), (380, 860))):
        body.append(f'<path d="{smooth([a, ((a[0] + b[0]) / 2 + 24, (a[1] + b[1]) / 2), b])}" fill="none" stroke="#8a4b5c" stroke-width="11" stroke-linecap="round"/>')
        branch.append(b)
    for x, y in branch[1:]:
        for _ in range(4):
            tone = rng.choice(("#f28bab", "#f7a9c0", "#fbc4d3", "#ec7599"))
            body.append(f'<use href="#f" fill="{tone}" transform="translate({x + rng.randrange(-95, 96)} {y + rng.randrange(-80, 81)}) '
                        f'rotate({rng.randrange(72)}) scale({rng.uniform(0.6, 1.15):.2f})"/>')
    for _ in range(26):
        body.append(f'<path d="M0 0C-14 -11 -12 -30 0 -34C12 -30 14 -11 0 0Z" fill="#f29ab4" opacity="{rng.uniform(0.35, 0.85):.2f}" '
                    f'transform="translate({rng.randrange(700, W)} {rng.randrange(260, H)}) rotate({rng.randrange(360)})"/>')
    return defs, body


def neon(rng):
    defs = [linear("s", [(0, "#12061f"), (0.62, "#3a0f5c"), (0.625, "#0d0418"), (1, "#1a0730")]), glow("h", "#ff3fa4", 0.6),
            linear("sun", [(0, "#ffd34e"), (0.55, "#ff5f8f"), (1, "#c42bd1")])]
    line = 893
    body = [rect("url(#s)"), stars(rng, 90, 700, "#f7d9ff"), f'<g clip-path="url(#sky)">{ellipse(1280, line, 1250, 420, "url(#h)")}</g>']
    defs.append(f'<clipPath id="sky"><rect width="{W}" height="{line}"/></clipPath>')
    bars, y = f'<rect x="900" y="300" width="760" height="{640 - 300}"/>', 640
    for k in range(6):
        gap = 7 + k * 4
        bars += f'<rect x="900" y="{y + gap}" width="760" height="{44 - gap}"/>'
        y += 44
    defs.append(f'<clipPath id="bars">{bars}</clipPath>')
    body.append('<circle cx="1280" cy="650" r="270" fill="url(#sun)" clip-path="url(#bars)"/>')
    grid = "".join(f"M{1280 + k * 70} {line}L{1280 + k * 470} {H}" for k in range(-20, 21))
    grid += "".join(f"M0 {line + (H - line) * (i / 11) ** 2.1:.0f}H{W}" for i in range(12))
    body.append(f'<path d="{grid}" fill="none" stroke="#ff4fc0" stroke-width="3" opacity=".7"/>')
    return defs, body


def mono(rng):
    defs = [linear("s", [(0, "#2b2d31"), (1, "#17181b")], x2=1)]
    body = [rect("url(#s)")]
    for i in range(9):
        r = 1650 - i * 175
        defs.append(linear(f"c{i}", [(0, "#4b4e55", 0.55), (0.55, "#26282c", 0.5), (1, "#0f1012", 0.65)], x2=0.8))
        body.append(f'<circle cx="{2050 - i * 34}" cy="{1330 - i * 22}" r="{r}" fill="url(#c{i})"/>')
    return defs, body


def paper(rng):
    defs = []
    body = [rect("#efe9df")]
    tones = [("#e4dccd", 1), ("#cfd8cf", 1), ("#a9bfb4", 1), ("#e5b99a", 1), ("#d98f6c", 1), ("#53716a", 1)]
    for i, (tone, _) in enumerate(tones):
        d = hill(620 + i * 150, 120 - i * 8, [(0.8 + i * 0.17, 1), (1.9, 0.4)], 2.4 + i * 1.3)
        body.append(path(d, "#5a4a3a", ' opacity=".07" transform="translate(0 -14)"'))
        body.append(path(d, "#5a4a3a", ' opacity=".07" transform="translate(0 -6)"'))
        body.append(path(d, tone))
    return defs, body


def mix(a, b, t):
    pa, pb = (([int(c[i:i + 2], 16) for i in (1, 3, 5)]) for c in (a, b))
    return "#" + "".join(f"{round(x + (y - x) * t):02x}" for x, y in zip(pa, pb))


ALL = [aurora, dunes, peaks, waves, night, sunset, forest, ocean, blossom, neon, mono, paper]


def main():
    OUT.mkdir(exist_ok=True)
    for seed, draw in enumerate(ALL, 1):
        defs, body = draw(random.Random(seed))
        svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" '
               f'preserveAspectRatio="xMidYMid slice"><defs>{"".join(defs)}</defs>{"".join(body)}</svg>\n')
        (OUT / f"{draw.__name__}.svg").write_text(svg, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
