"""Generate the GitFacet logo files in site/public/brand/ (run after `npm ci` in site/).

Text is outlined from Archivo (SIL OFL 1.1) so the files never depend on an installed font.
Requires fontTools and brotli:  python3 -m pip install fonttools brotli
Usage:  python3 site/brand/build-logos.py
"""
import re
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

SITE = Path(__file__).resolve().parent.parent
OUT = SITE / "public" / "brand"
FONT = SITE / "node_modules/@fontsource-variable/archivo/files/archivo-latin-wdth-normal.woff2"

# Brand colors (must match src/styles/tokens.css and brand/tokens.json).
INK, PAPER, PAPER_LIGHT = "#15181b", "#f3f5f4", "#fbfcfb"
GIT, SKILLS, AUTH = "#c8431f", "#2548a6", "#a47606"
LINE = "#cbd2cf"

# The Facet mark: the common core of three circles (r = 190, centres on an equilateral
# triangle of side 210 around (320, 330)), cut into three facets from the centre.
C, TOP, BL, BR = (320, 330), (320, 232.27), (235.36, 378.86), (404.64, 378.86)
BOX = (235.36, 232.27, 169.28, 166.49)  # x, y, width, height of the mark
A = "A 190 190 0 0 0"
BODY = f"M {TOP[0]} {TOP[1]} {A} {BL[0]} {BL[1]} {A} {BR[0]} {BR[1]} {A} {TOP[0]} {TOP[1]} Z"
EDGES = " ".join(f"M {C[0]} {C[1]} L {x} {y}" for x, y in (TOP, BL, BR))
FACETS = {  # each facet is bounded by the arc of the circle it is named after
    GIT: f"M {C[0]} {C[1]} L {BL[0]} {BL[1]} {A} {BR[0]} {BR[1]} Z",
    SKILLS: f"M {C[0]} {C[1]} L {BR[0]} {BR[1]} {A} {TOP[0]} {TOP[1]} Z",
    AUTH: f"M {C[0]} {C[1]} L {TOP[0]} {TOP[1]} {A} {BL[0]} {BL[1]} Z",
}
EDGE_WIDTH = 9  # in mark units; the cut must stay visible at 16 px


def mark(body: str, cut: str, transform: str = "", color: bool = False) -> str:
    t = f' transform="{transform}"' if transform else ""
    fill = "".join(f'<path d="{d}" fill="{c}"/>' for c, d in FACETS.items()) if color else f'<path d="{BODY}" fill="{body}"/>'
    return f'<g{t}>{fill}<path d="{EDGES}" fill="none" stroke="{cut}" stroke-width="{EDGE_WIDTH}" stroke-linecap="butt"/></g>'


def mark_fit(size: float, x: float = 0, y: float = 0) -> str:
    """Transform that fits the mark's height into `size`, top-left at (x, y)."""
    s = size / BOX[3]
    return f"translate({x:.2f} {y:.2f}) scale({s:.5f}) translate({-BOX[0]} {-BOX[1]})"


_font = TTFont(FONT)
_inst = instantiateVariableFont(_font, {"wght": 800, "wdth": 118})
_glyphs, _cmap, _hmtx = _inst.getGlyphSet(), _inst.getBestCmap(), _inst["hmtx"]
CAP = _inst["OS/2"].sCapHeight


def text_path(text: str, tracking: float = -0.025) -> tuple[str, float]:
    """Outline `text`; returns (path in font units, baseline at y = 0, caps going up) and its width."""
    pen, x = SVGPathPen(_glyphs), 0.0
    for i, ch in enumerate(text):
        g = _cmap[ord(ch)]
        _glyphs[g].draw(TransformPen(pen, (1, 0, 0, -1, x, 0)))
        x += _hmtx[g][0] + (tracking * 1000 if i < len(text) - 1 else 0)
    d = re.sub(r"-?\d+\.\d+", lambda m: f"{float(m.group()):.1f}".rstrip("0").rstrip("."), pen.getCommands())
    return d, x


def text_at(text: str, cap: float, x: float, baseline: float, fill: str) -> tuple[str, float]:
    d, w = text_path(text)
    s = cap / CAP
    return f'<path transform="translate({x:.2f} {baseline:.2f}) scale({s:.5f})" d="{d}" fill="{fill}"/>', w * s


def svg(w: float, h: float, body: str, title: str) -> str:
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.0f} {h:.0f}" width="{w:.0f}" height="{h:.0f}" '
        f'role="img" aria-label="{title}"><title>{title}</title>{body}</svg>\n'
    )


def lockup(fg: str, cut: str) -> tuple[str, float, float]:
    """Horizontal logo: mark 1.4 x the cap height, gap 0.44 x the cap height, caps centred on the mark."""
    cap, m = 100, 140
    word, ww = text_at("GitFacet", cap, m * BOX[2] / BOX[3] + 44, (m + cap) / 2, fg)
    return mark(fg, cut, mark_fit(m)) + word, m * BOX[2] / BOX[3] + 44 + ww, m


def write(name: str, content: str) -> None:
    (OUT / name).write_text(content)
    print(f"wrote public/brand/{name} ({len(content)} bytes)")


OUT.mkdir(parents=True, exist_ok=True)
mw, mh = 200 * BOX[2] / BOX[3], 200
write("gitfacet-mark.svg", svg(mw, mh, mark(INK, PAPER, mark_fit(mh)), "GitFacet"))
write("gitfacet-mark-reversed.svg", svg(mw, mh, mark(PAPER, INK, mark_fit(mh)), "GitFacet"))
write("gitfacet-mark-color.svg", svg(mw, mh, mark("", PAPER_LIGHT, mark_fit(mh), color=True), "GitFacet"))

for name, fg, cut in (("gitfacet-logo.svg", INK, PAPER), ("gitfacet-logo-reversed.svg", PAPER, INK)):
    body, w, h = lockup(fg, cut)
    write(name, svg(w, h, body, "GitFacet"))

# App icon: ink square (platforms apply their own mask), paper mark at 62 % of the side.
side, m = 512, 512 * 0.62
icon = f'<rect width="{side}" height="{side}" fill="{INK}"/>' + mark(
    PAPER, INK, mark_fit(m, (side - m * BOX[2] / BOX[3]) / 2, (side - m) / 2 + 8)
)
write("gitfacet-app-icon.svg", svg(side, side, icon, "GitFacet"))

# Social card, 1200 x 630: paper, precision grid, lockup, promise, the three pigments.
W, H, pad = 1200, 630, 80
grid = "".join(f'<path d="M {x} 0 V {H}" />' for x in range(0, W + 1, 60)) + "".join(
    f'<path d="M 0 {y} H {W}" />' for y in range(0, H + 1, 60)
)
logo, lw, lh = lockup(INK, PAPER)
card = [
    f'<rect width="{W}" height="{H}" fill="{PAPER}"/>',
    f'<g stroke="{INK}" stroke-opacity="0.06" stroke-width="1">{grid}</g>',
    f'<g transform="translate({pad} {pad}) scale(0.5)">{logo}</g>',
    text_at("One Git repository.", 62, pad, 360, INK)[0],
    text_at("A facet for every person", 62, pad, 450, "#474c52")[0],
    text_at("and every AI agent.", 62, pad, 540, "#474c52")[0],
]
for i, color in enumerate((GIT, SKILLS, AUTH)):
    card.append(f'<rect x="{W - pad - 40 - i * 52}" y="{pad}" width="40" height="40" fill="{color}"/>')
card.append(mark("", PAPER_LIGHT, mark_fit(300, W - pad - 300 * BOX[2] / BOX[3], H - pad - 300), color=True))
write("og-card.svg", svg(W, H, "".join(card), "GitFacet — One Git repository. A facet for every person and every AI agent."))
