# Builds "YTune TUI Icons" (ytune-tui-icons.ttf): the TUI's own icon font, drawn here as geometry on a
# 24x24 grid (filled, rounded), plus src/ui/icons_gen.rs with the codepoints. Metrics match Cascadia
# Mono (UPM 2048, 1200 wide cell, ascent 1900 / descent -480) so icons sit centred in a terminal cell.
# Codepoints start at U+F2000 (Supplementary PUA-A, after the Nerd Fonts v3 range) to avoid clashes.
#   python build_icons.py            -> font + icons_gen.rs + preview.png
import json
import math
import os
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

HERE = os.path.dirname(os.path.abspath(__file__))
UPM, CELL, ASC, DESC = 2048, 1200, 1900, -480
WIN_ASC, WIN_DESC = 2226, 480
BOX = 1950                      # icon size in font units: ~1.6 cells, spilling into the blank cell
S = BOX / 24                    # grid unit                  the TUI always leaves after an icon
X0 = 40
YC = (ASC + DESC) / 2           # vertical centre of the cell
BASE = 0xF2000
BRUSH_BASE = 0xF2100            # "YTune Brush" letters (the desktop app's title font) at BRUSH_BASE + char
BRUSH = os.path.join(HERE, '..', '..', '..', 'ytune', 'assets', 'YTuneBrush.otf')
BIG_TOP = 0xF2300               # big brush headers: top row at BIG_TOP + char, bottom row at BIG_BOTTOM + char
BIG_BOTTOM = 0xF2500
BIG_BASELINE = 1000             # baseline inside the bottom row: centres the letters over the two rows
BRUSH_SCALE = 2.55              # caps fill the cell; accents on capitals spill a little above
KEY_BASE = 0xF2700              # keycaps: single printable ASCII keys at KEY_BASE + char (2 cells: glyph + blank)
KEY_NAMED = 0xF2780             # named keys (Enter, PgDn, arrows...) from here, in KEYS order
MONO = r'C:/Windows/Fonts/CascadiaMono.ttf'   # keycap legends: Cascadia Mono outlines (SIL OFL 1.1)
CAP_VAR_BASE = 0xF2800          # pill cap experiment: variant v (1..) left at CAP_VAR_BASE + 2v, right at + 2v + 1
                                # (variant 0 is the original cap_left/cap_right at BASE + 13/14); see CAP_VARIANTS
KEY_SPLIT_L = 0xF2900           # 1-cell keycap halves (YTUNE_KEYCAPS=split): left half of ASCII key c at KEY_SPLIT_L + c,
KEY_SPLIT_R = 0xF2980           # right half at KEY_SPLIT_R + c
KEY_NAMED_SPLIT = 0xF2A00       # named key i (KEYS order), cell j (0..2) at KEY_NAMED_SPLIT + 3i + j
BASE_BMP = 0xE400               # same glyphs in a free BMP PUA gap (U+E400-E5F9), for terminals that only fall back there

# ---------- geometry (grid units, y down like SVG) ----------

def rounded(points, r):
    """Closed polygon with every corner rounded by radius r (quadratic arcs). Returns a contour:
    list of ('L', p) / ('Q', ctrl, p)."""
    n = len(points)
    out = []
    for i in range(n):
        p0, p1, p2 = points[i - 1], points[i], points[(i + 1) % n]
        def toward(a, b, d):
            dx, dy = b[0] - a[0], b[1] - a[1]
            L = math.hypot(dx, dy) or 1
            d = min(d, L / 2)
            return (a[0] + dx * d / L, a[1] + dy * d / L)
        a = toward(p1, p0, r)
        b = toward(p1, p2, r)
        out.append(('L', a))
        out.append(('Q', p1, b))
    return out


def poly(points):
    return [('L', p) for p in points]


def capsule(x0, y0, x1, y1):
    r = min(x1 - x0, y1 - y0) / 2
    return rounded([(x0, y0), (x1, y0), (x1, y1), (x0, y1)], r)


def circle(cx, cy, r, n=24):
    return poly([(cx + r * math.cos(2 * math.pi * k / n), cy + r * math.sin(2 * math.pi * k / n)) for k in range(n)])


def thick(a, b, w):
    """Rectangle of width w along segment a-b (square ends)."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    L = math.hypot(dx, dy)
    nx, ny = -dy / L * w / 2, dx / L * w / 2
    return [(a[0] + nx, a[1] + ny), (b[0] + nx, b[1] + ny), (b[0] - nx, b[1] - ny), (a[0] - nx, a[1] - ny)]


def arrow_head(tip, direction, size):
    """Triangle pointing along `direction` (unit vector) with its tip at `tip`; returns (points, base_centre)."""
    dx, dy = direction
    bx, by = tip[0] - dx * size, tip[1] - dy * size
    nx, ny = -dy * size * 0.75, dx * size * 0.75
    return [tip, (bx + nx, by + ny), (bx - nx, by - ny)], (bx, by)

# ---------- icons ----------

def play():
    # soft triangle, nudged right so it looks centred
    return [rounded([(6.8, 3.4), (21, 12), (6.8, 20.6)], 2.8)]


def pause():
    return [capsule(5.5, 4, 10, 20), capsule(14, 4, 18.5, 20)]


def prev_():
    return [capsule(3.5, 4.5, 7, 19.5), rounded([(20.5, 4), (20.5, 20), (8.6, 12)], 2.0)]


def next_():
    return [rounded([(3.5, 4), (3.5, 20), (15.4, 12)], 2.0), capsule(17, 4.5, 20.5, 19.5)]


def like():
    # filled heart from the classic parametric curve, sampled
    pts = []
    for k in range(48):
        t = 2 * math.pi * k / 48
        x = 16 * math.sin(t) ** 3
        y = 13 * math.cos(t) - 5 * math.cos(2 * t) - 2 * math.cos(3 * t) - math.cos(4 * t)
        pts.append((12 + x * 0.56, 11.2 - y * 0.56))
    return [poly(pts)]


def bezier(p0, p1, p2, p3, n=20):
    pts = []
    for k in range(n + 1):
        t = k / n
        u = 1 - t
        pts.append((u ** 3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t ** 3 * p3[0],
                    u ** 3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t ** 3 * p3[1]))
    return pts


def stroke(pts, w):
    """Outline of a polyline with width w (flat ends)."""
    left, right = [], []
    for i, p in enumerate(pts):
        a = pts[max(i - 1, 0)]
        b = pts[min(i + 1, len(pts) - 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        L = math.hypot(dx, dy) or 1
        nx, ny = -dy / L * w / 2, dx / L * w / 2
        left.append((p[0] + nx, p[1] + ny))
        right.append((p[0] - nx, p[1] - ny))
    return poly(left + right[::-1])


def shuffle():
    w = 2.5
    out = []
    # rising curve, continuous
    head, base = arrow_head((21.5, 6.5), (1, 0), 4.2)
    out.append(rounded(head, 0.7))
    c1 = bezier((2.5, 17.5), (9.5, 17.5), (10.5, 6.5), (base[0], 6.5))
    out.append(stroke(c1, w))
    # falling curve, with a gap where it passes under the rising one
    head, base = arrow_head((21.5, 17.5), (1, 0), 4.2)
    out.append(rounded(head, 0.7))
    c2 = bezier((2.5, 6.5), (9.5, 6.5), (10.5, 17.5), (base[0], 17.5), 40)
    out.append(stroke(c2[:15], w))
    out.append(stroke(c2[25:], w))
    return out


def repeat_(one=False):
    w = 2.6
    out = []
    # top run: from the left side going right, ending in a head
    head, base = arrow_head((20.5, 6.5), (1, 0), 4.0)
    out.append(rounded(head, 0.8))
    out.append(rounded([(3.5, 13), (3.5, 6.5 - w / 2), (base[0], 6.5 - w / 2), (base[0], 6.5 + w / 2),
                        (3.5 + w, 6.5 + w / 2), (3.5 + w, 13)], 1.0))
    # bottom run: from the right side going left, ending in a head
    head, base = arrow_head((3.5, 17.5), (-1, 0), 4.0)
    out.append(rounded(head, 0.8))
    out.append(rounded([(20.5, 11), (20.5, 17.5 + w / 2), (base[0], 17.5 + w / 2), (base[0], 17.5 - w / 2),
                        (20.5 - w, 17.5 - w / 2), (20.5 - w, 11)], 1.0))
    if one:
        out.append(capsule(11, 9.6, 13.2, 14.4))
    return out


class Hole(list):
    """A contour cut out of the shapes it sits in."""


def song():
    # eighth note: tilted head, stem, soft flag
    head = [(7.4 + 3.9 * math.cos(t) * math.cos(-0.45) - 2.9 * math.sin(t) * math.sin(-0.45),
             17.2 + 3.9 * math.cos(t) * math.sin(-0.45) + 2.9 * math.sin(t) * math.cos(-0.45))
            for t in (2 * math.pi * k / 28 for k in range(28))]
    flag = bezier((11.2, 3.2), (13.5, 7.5), (19.5, 7.2), (17.5, 13.6), 16)
    return [poly(head), capsule(9.0, 2.6, 11.6, 17.6), stroke(flag, 2.4)]


def artist():
    return [circle(12, 7.6, 4.6, 28),
            rounded([(3.2, 21.2), (3.2, 18.4), (6.4, 14.0), (17.6, 14.0), (20.8, 18.4), (20.8, 21.2)], 2.6)]


def album():
    # record: outer disc, groove ring, label, spindle hole
    return [circle(12, 12, 10, 40), Hole(circle(12, 12, 6.7, 36)), circle(12, 12, 5.0, 32), Hole(circle(12, 12, 1.5, 16))]


def playlist():
    return [capsule(2.8, 4.4, 16.2, 7.0), capsule(2.8, 10.2, 16.2, 12.8), capsule(2.8, 16.0, 10.8, 18.6),
            rounded([(13.6, 14.0), (21.6, 17.6), (13.6, 21.2)], 1.3)]


def video():
    return [rounded([(2.2, 5), (21.8, 5), (21.8, 19), (2.2, 19)], 3.2), Hole(rounded([(9.6, 8.4), (15.8, 12), (9.6, 15.6)], 1.2))]


class Raw(list):
    """A contour already in font units (y up): cell-edge pieces like pill caps."""


class RawHole(list):
    pass


H = ASC - DESC
MID = (ASC + DESC) / 2


def cap(side, y0=DESC, y1=ASC, rx=CELL * 0.92, overlap=40, inset=0):
    # half of a pill: flat edge on the text side (overlapping it a little so no seam shows), round
    # end facing outwards, by default filling the whole cell height (DESC..ASC). The experiment
    # variants (CAP_VARIANTS) change the height band, the round end's reach, the overlap and an
    # inset that pulls the round end towards the body.
    ry, mid, n = (y1 - y0) / 2, (y0 + y1) / 2, 32
    if side == 'right':
        cx, sweep, flat = -1 - inset, range(-n // 2, n // 2 + 1), -overlap
    else:
        cx, sweep, flat = CELL + 1 + inset, range(n // 2, 3 * n // 2 + 1), CELL + overlap
    pts = [(cx + rx * math.cos(math.pi * k / n), mid + ry * math.sin(math.pi * k / n)) for k in sweep]
    pts += [(flat, pts[-1][1]), (flat, pts[0][1])]
    return [Raw(poly(pts))]


def back():
    head = rounded([(2.6, 12), (11.4, 4.2), (11.4, 19.8)], 1.6)
    return [head, capsule(9.5, 10.3, 21.4, 13.7)]


TRACK_H = 230                   # slider track thickness (font units), centred in the cell


def track(kind):
    # slim slider pieces that join across cells: body, rounded left/right ends, and the knob
    y0, y1 = MID - TRACK_H / 2, MID + TRACK_H / 2
    r = TRACK_H / 2
    if kind == 'body':
        return [Raw(poly([(-20, y0), (CELL + 20, y0), (CELL + 20, y1), (-20, y1)]))]
    if kind == 'left':
        return [Raw(rounded([(CELL * 0.35, y0), (CELL + 20, y0), (CELL + 20, y1), (CELL * 0.35, y1)], r * 0.999))]
    if kind == 'right':
        return [Raw(rounded([(-20, y0), (CELL * 0.65, y0), (CELL * 0.65, y1), (-20, y1)], r * 0.999))]
    # knob: a dot sitting on the track
    return [Raw(poly([(-20, y0), (CELL + 20, y0), (CELL + 20, y1), (-20, y1)])),
            Raw(circle(CELL / 2, MID, 330, 28))]


def speaker(level):
    # body + cone, then 0-2 sound waves (or a cross for mute)
    out = [rounded([(2.6, 9), (6.6, 9), (12, 4.2), (12, 19.8), (6.6, 15), (2.6, 15)], 1.2)]
    if level < 0:
        out += [stroke([(15, 9), (21, 15)], 2.3), stroke([(21, 9), (15, 15)], 2.3)]
    for i in range(level):
        rad = 4.2 + 3.6 * i
        pts = [(11.2 + rad * math.cos(a), 12 + rad * math.sin(a)) for a in (math.radians(d) for d in range(-48, 49, 8))]
        out.append(stroke(pts, 2.2))
    return out


def dot():
    return [circle(12, 12, 2.4, 20)]


def expand():
    # two corner arrows pointing out (open in full)
    w = 2.4
    return [poly([(13.2, 3.2), (20.8, 3.2), (20.8, 10.8)]), stroke([(19.6, 4.4), (14.2, 9.8)], w),
            poly([(10.8, 20.8), (3.2, 20.8), (3.2, 13.2)]), stroke([(4.4, 19.6), (9.8, 14.2)], w)]


def search():
    # magnifier: ring + handle
    return [circle(10, 10, 7.2, 32), Hole(circle(10, 10, 4.6, 28)), stroke([(14.6, 14.6), (21, 21)], 3.0)]


def swap():
    # two opposite arrows (switch panel)
    out = []
    head, base = arrow_head((21.5, 7.5), (1, 0), 4.6)
    out += [rounded(head, 0.7), capsule(3, 6.2, base[0] + 0.5, 8.8)]
    head, base = arrow_head((2.5, 16.5), (-1, 0), 4.6)
    out += [rounded(head, 0.7), capsule(base[0] - 0.5, 15.2, 21, 17.8)]
    return out


def copy():
    # two overlapping sheets: the front one filled, the back one an outline showing only around it
    w, g = 2.4, 1.6
    bx0, by0, bx1, by1 = 3.2, 3.2, 15.2, 15.2
    fx0, fy0 = 8.8, 8.8
    cut = fx0 - g
    back = rounded([(bx0, by0), (bx1, by0), (bx1, cut), (bx1 - w, cut), (bx1 - w, by0 + w), (bx0 + w, by0 + w),
                    (bx0 + w, bx1 - w), (cut, bx1 - w), (cut, by1), (bx0, by1)], 0.9)
    return [back, rounded([(fx0, fy0), (20.8, fy0), (20.8, 20.8), (fx0, 20.8)], 2.6)]


ICONS = [
    ('play', play), ('pause', pause), ('prev', prev_), ('next', next_), ('like', like),
    ('shuffle', shuffle), ('repeat', repeat_), ('repeat_one', lambda: repeat_(True)),
    ('song', song), ('artist', artist), ('album', album), ('playlist', playlist), ('video', video),
    ('cap_left', lambda: cap('left')), ('cap_right', lambda: cap('right')), ('back', back), ('dot', dot),
    ('track', lambda: track('body')), ('track_left', lambda: track('left')), ('track_right', lambda: track('right')),
    ('knob', lambda: track('knob')),
    ('vol_mute', lambda: speaker(-1)), ('vol_low', lambda: speaker(1)), ('vol_high', lambda: speaker(2)),
    ('expand', expand), ('search', search), ('swap', swap),
    ('copy', copy),
]

# ---------- keycaps ----------
# A filled rounded key with its legend cut out (reads better than an outlined key at 14-18 px).
# Single-character keys span 2 cells, named keys 3 (the TUI leaves 1 / 2 blank cells after them).
# (name, legend, cells); a legend '@dir' is an arrow drawn as geometry.
KEYS = [('Enter', 'Enter', 3), ('Esc', 'Esc', 3), ('Tab', 'Tab', 3), ('Space', 'Space', 3), ('Backspace', 'Bksp', 3),
        ('Shift', 'Shift', 3), ('Ctrl', 'Ctrl', 3), ('Alt', 'Alt', 3), ('PgUp', 'PgUp', 3), ('PgDn', 'PgDn', 3),
        ('Home', 'Home', 3), ('End', 'End', 3), ('Del', 'Del', 3)] + \
       [(f'F{n}', f'F{n}', 3) for n in range(1, 13)] + \
       [('Up', '@up', 2), ('Down', '@down', 2), ('Left', '@left', 2), ('Right', '@right', 2)]
KEY_PAD = 70                    # gap from the cell edges
KEY_Y0, KEY_Y1 = DESC + 230, ASC - 170
KEY_R = 330


def key_glyph(legend, cells, mono_gs, mono_cm, pen=None):
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.reverseContourPen import ReverseContourPen
    from fontTools.pens.boundsPen import BoundsPen
    own = pen is None
    pen = pen or TTGlyphPen(None)
    x0, x1 = KEY_PAD, CELL * cells - KEY_PAD
    cx, cy = (x0 + x1) / 2, (KEY_Y0 + KEY_Y1) / 2
    if len(legend) > 1 and legend[0] == '@':
        # arrow pointing up, rotated; one polygon so the cut-out has no overlaps
        a, h = 300, 560
        pts = [(0, h), (-a * 1.25, h - a * 1.25), (-a * 0.42, h - a * 1.25), (-a * 0.42, -h), (a * 0.42, -h), (a * 0.42, h - a * 1.25), (a * 1.25, h - a * 1.25)]
        rot = {'up': (1, 0, 0, 1), 'down': (1, 0, 0, -1), 'left': (0, -1, 1, 0), 'right': (0, 1, -1, 0)}[legend[1:]]
        pts = [(cx + rot[0] * x + rot[1] * y, cy + rot[2] * x + rot[3] * y) for x, y in pts]
        draw([Raw(rounded([(x0, KEY_Y0), (x1, KEY_Y0), (x1, KEY_Y1), (x0, KEY_Y1)], KEY_R)), RawHole(poly(pts))], pen)
        return pen.glyph() if own else None
    # legend: Cascadia Mono letters, as big as the key allows, centred on their bounds
    adv = 1200 * len(legend)
    k = min(0.74, (x1 - x0 - 2 * 150) / adv)
    bp = BoundsPen(mono_gs)
    xs = 0
    for ch in legend:
        mono_gs[mono_cm[ord(ch)]].draw(TransformPen(bp, (1, 0, 0, 1, xs, 0)))
        xs += 1200
    bx0, by0, bx1, by1 = bp.bounds
    # vertical: a single character centred on its own bounds, words on the cap band
    lo, hi = (by0, by1) if len(legend) == 1 else (0, 1420)
    dx = cx - (bx0 + bx1) / 2 * k
    dy = cy - (lo + hi) / 2 * k
    from fontTools.pens.recordingPen import DecomposingRecordingPen
    # The variable Cascadia letters keep overlapping contours (e.g. the stem and arm of "r"). Drawn
    # reversed as holes, an overlap winds -2+1 = -1 under non-zero fill and shows up filled (the "r"
    # read as an "x"), so union the legend first and cut it from the body with skia-pathops.
    import pathops
    body = pathops.Path()
    draw([Raw(rounded([(x0, KEY_Y0), (x1, KEY_Y0), (x1, KEY_Y1), (x0, KEY_Y1)], KEY_R))], body.getPen())
    letters = pathops.Path()
    xs = 0
    for ch in legend:
        rec = DecomposingRecordingPen(mono_gs)
        mono_gs[mono_cm[ord(ch)]].draw(rec)
        rec.replay(TransformPen(letters.getPen(), (k, 0, 0, k, dx + xs * k, dy)))
        xs += 1200
    letters.simplify(fix_winding=True)
    cut = pathops.op(body, letters, pathops.PathOp.DIFFERENCE, fix_winding=True, keep_starting_points=False, clockwise=True)
    if own:
        pen = TTGlyphPen(None)
    cut.draw(pen)
    return pen.glyph() if own else None


SPLIT_OVERLAP = 20              # each half reaches this far past its cell edge so the halves meet without a seam


def key_halves(legend, cells, mono_gs, mono_cm):
    # the same keycap cut into one glyph per cell (skia-pathops), each shifted into its own cell, so
    # terminals that clip a glyph to one cell (foot) still show the whole key
    import pathops
    from fontTools.pens.transformPen import TransformPen
    whole = pathops.Path()
    key_glyph(legend, cells, mono_gs, mono_cm, whole.getPen())
    whole.simplify(fix_winding=True)
    out = []
    for c in range(cells):
        box = pathops.Path()
        bp = box.getPen()
        x0, x1 = c * CELL - SPLIT_OVERLAP, (c + 1) * CELL + SPLIT_OVERLAP
        bp.moveTo((x0, DESC - 100)); bp.lineTo((x1, DESC - 100)); bp.lineTo((x1, ASC + 100)); bp.lineTo((x0, ASC + 100)); bp.closePath()
        part = pathops.op(whole, box, pathops.PathOp.INTERSECTION, clockwise=True)
        pen = TTGlyphPen(None)
        part.draw(TransformPen(pen, (1, 0, 0, 1, -c * CELL, 0)))
        out.append(pen.glyph())
    return out


# Pill cap experiment (YTUNE_CAPS=v / tui.toml caps_variant): (id, description, cap() kwargs)
CAP_VARIANTS = [
    (0, 'original: DESC..ASC, round end 0.92 cell, 40 overlap', {}),
    (1, 'exact cell box: DESC..ASC, round end reaches the outer cell edge, no overlap', dict(rx=CELL, overlap=0)),
    (2, '90% of the cell height centred on the midline', dict(y0=MID - H * 0.45, y1=MID + H * 0.45)),
    (3, 'keycap height (KEY_Y0..KEY_Y1)', None),
    (4, 'semicircle, 0.8 of the cell height centred (typical typo ascender/descender band)', dict(y0=MID - H * 0.4, y1=MID + H * 0.4, rx=min(CELL, H * 0.4))),
    (5, 'original band and outer reach, flatter round end (centre 60 out), 100 overlap into the body (hides seams)', dict(overlap=100, inset=-60, rx=CELL * 0.92 - 60)),
]


# ---------- font ----------

def to_font(p):
    return (round(X0 + p[0] * S), round(YC + (12 - p[1]) * S))


def raw_font(p):
    return (round(p[0]), round(p[1]))


def area(c, tf=to_font):
    pts = [tf(seg[-1]) for seg in c]
    return sum(pts[i - 1][0] * pts[i][1] - pts[i][0] * pts[i - 1][1] for i in range(len(pts))) / 2


def draw(contours, into=None):
    pen = into or TTGlyphPen(None)
    for c in contours:
        # TrueType (non-zero fill): shapes clockwise (negative area in y-up), holes counter-clockwise
        hole = isinstance(c, (Hole, RawHole))
        tf = raw_font if isinstance(c, (Raw, RawHole)) else to_font
        c = list(c)
        if (area(c, tf) > 0) != hole:
            c = reverse(c)
        first = c[-1][-1]
        pen.moveTo(tf(first))
        for seg in c:
            if seg[0] == 'L':
                pen.lineTo(tf(seg[1]))
            else:
                pen.qCurveTo(tf(seg[1]), tf(seg[2]))
        pen.closePath()
    return None if into else pen.glyph()


def reverse(c):
    # rebuild the segment list walking backwards
    pts = []
    for seg in c:
        pts.append(seg)
    out = []
    n = len(pts)
    for i in range(n - 1, -1, -1):
        seg = pts[i]
        prev_end = pts[i - 1][-1]
        if seg[0] == 'L':
            out.append(('L', prev_end))
        else:
            out.append(('Q', seg[1], prev_end))
    return out


# accented letters are rebuilt: the brush font's own accents sit off to the left and its "í" keeps
# the dot, so the mark is cut out of the original glyph and centred over the bare base letter
ACCENTED = {'À': 'A', 'Á': 'A', 'Â': 'A', 'Ã': 'A', 'É': 'E', 'Ê': 'E', 'Í': 'I', 'Ó': 'O', 'Ô': 'O', 'Õ': 'O',
            'Ú': 'U', 'à': 'a', 'á': 'a', 'â': 'a', 'ã': 'a', 'é': 'e', 'ê': 'e', 'í': 'i', 'ó': 'o', 'ô': 'o',
            'õ': 'o', 'ú': 'u'}


def contours(glyph):
    """Splits a glyph into contours of recorded pen operations, each with its bounds."""
    from fontTools.pens.recordingPen import RecordingPen
    from fontTools.pens.boundsPen import BoundsPen
    rec = RecordingPen()
    glyph.draw(rec)
    out, cur = [], []
    for op in rec.value:
        cur.append(op)
        if op[0] in ('closePath', 'endPath'):
            rp = RecordingPen()
            rp.value = cur
            bp = BoundsPen(None)
            rp.replay(bp)
            out.append((cur, bp.bounds))
            cur = []
    return out


def replay(parts, pen, dx=0, dy=0):
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.recordingPen import RecordingPen
    t = TransformPen(pen, (1, 0, 0, 1, dx, dy))
    for ops, _ in parts:
        rp = RecordingPen()
        rp.value = ops
        rp.replay(t)


# per-letter optical corrections (brush units, + = right)
NUDGE = {'Á': 30}


def points(parts):
    return [pt for ops, _ in parts for _, args in ops for pt in args if isinstance(pt, tuple)]


def compose(gs, cm, ch):
    """Base letter plus the accent of `ch`: centred over the top of the base (the real outline
    points of its top band, so it follows the brush slant); on "i" the accent takes the dot's place."""
    from fontTools.pens.recordingPen import RecordingPen
    from fontTools.pens.transformPen import TransformPen
    base = contours(gs[cm[ord(ACCENTED[ch])]])
    full_top = max(b[3] for _, b in base)
    accent = [c for c in contours(gs[cm[ord(ch)]]) if c[1][1] > full_top - 40]
    if not accent:
        return None
    ax0, ay0 = min(b[0] for _, b in accent), min(b[1] for _, b in accent)
    acx = (ax0 + max(b[2] for _, b in accent)) / 2
    if ACCENTED[ch] == 'i':
        stem_top = min(b[3] for _, b in base)
        dot = [c for c in base if c[1][1] >= stem_top - 20]
        base = [c for c in base if c[1][1] < stem_top - 20]
        cx = (min(b[0] for _, b in dot) + max(b[2] for _, b in dot)) / 2
        k, y = 1.0, min(b[1] for _, b in dot)
    else:
        lo = min(b[1] for _, b in base)
        band = full_top - (full_top - lo) * 0.3
        xs = [p[0] for p in points(base) if p[1] >= band] or [b[0] for _, b in base]
        cx = (min(xs) + max(xs)) / 2 + (35 if ch.isupper() else 0) + NUDGE.get(ch, 0)   # optical: the slant pulls the eye right
        # capitals: a smaller mark tucked closer, so it stays (almost) inside the terminal cell
        k, gap = (0.72, 25) if ch.isupper() else (1.0, 70)
        y = full_top + gap
    rec = RecordingPen()
    replay(base, rec)
    t = TransformPen(rec, (k, 0, 0, k, cx - acx * k, y - ay0 * k))
    for ops, _ in accent:
        r = RecordingPen()
        r.value = ops
        r.replay(t)
    return rec


BRUSH_THIN = 0                 # brush units the outline moves inwards: a lighter stroke than the app font


def thin(src, d=BRUSH_THIN):
    """Flattens the outline and moves every point `d` units towards the filled side (this font: fill on the right of
    the path), so the strokes get thinner while the letter keeps its shape."""
    from fontTools.pens.basePen import BasePen
    from fontTools.pens.recordingPen import RecordingPen

    class Flat(BasePen):
        def __init__(self):
            super().__init__(None)
            self.contours, self.cur = [], []

        def _moveTo(self, p):
            self.cur = [p]

        def _lineTo(self, p):
            self.cur.append(p)

        def _curveToOne(self, a, b, c):
            p0 = self.cur[-1]
            for k in range(1, 9):
                t = k / 8
                u = 1 - t
                self.cur.append((u**3 * p0[0] + 3 * u * u * t * a[0] + 3 * u * t * t * b[0] + t**3 * c[0],
                                 u**3 * p0[1] + 3 * u * u * t * a[1] + 3 * u * t * t * b[1] + t**3 * c[1]))

        def _qCurveToOne(self, a, b):
            p0 = self.cur[-1]
            for k in range(1, 7):
                t = k / 6
                u = 1 - t
                self.cur.append((u * u * p0[0] + 2 * u * t * a[0] + t * t * b[0], u * u * p0[1] + 2 * u * t * a[1] + t * t * b[1]))

        def _closePath(self):
            if len(self.cur) > 2:
                self.contours.append(self.cur)
            self.cur = []

        _endPath = _closePath

    fp = Flat()
    src.replay(fp) if hasattr(src, 'replay') else src.draw(fp)
    rec = RecordingPen()
    for pts in fp.contours:
        if pts[0] == pts[-1]:
            pts = pts[:-1]
        n = len(pts)
        out = []
        for i in range(n):
            a, p, b = pts[i - 1], pts[i], pts[(i + 1) % n]
            def left(u, v):
                dx, dy = v[0] - u[0], v[1] - u[1]
                L = math.hypot(dx, dy) or 1
                return (-dy / L, dx / L)
            n1, n2 = left(a, p), left(p, b)
            mx, my = n1[0] + n2[0], n1[1] + n2[1]
            ml = math.hypot(mx, my)
            if ml < 1e-6:
                mx, my, ml = n2[0], n2[1], 1
            mx, my = mx / ml, my / ml
            cos = max(0.35, mx * n2[0] + my * n2[1])        # miter, capped on sharp corners
            out.append((p[0] - mx * d / cos, p[1] - my * d / cos))   # this font fills on the right
        rec.moveTo(out[0])
        for q in out[1:]:
            rec.lineTo(q)
        rec.closePath()
    return rec


# ---------- synthesized brush symbols ----------
# The brush font only has letters, digits and a few marks; titles also carry - – — ' " : / + # % ...
# These are drawn here in brush units (UPM 1000, x-height ~420, caps ~680) as tapered round-ended strokes
# with the brush slant, or rebuilt from the font's own "." and "," so dots and commas weigh exactly the same.
SLANT = 0.27                    # x per y of the brush italic
SW = 104                        # stroke weight of the letters


def trail(pts, w0, w1=None, n=10):
    """A stroke along the polyline `pts`, width w0 tapering to w1, with round ends: one closed polygon."""
    w1 = w0 if w1 is None else w1
    total = sum(math.dist(pts[i], pts[i + 1]) for i in range(len(pts) - 1)) or 1
    acc, ws = 0, []
    for i, p in enumerate(pts):
        if i:
            acc += math.dist(pts[i - 1], p)
        ws.append((w0 + (w1 - w0) * acc / total) / 2)

    def nrm(a, b):
        dx, dy = b[0] - a[0], b[1] - a[1]
        L = math.hypot(dx, dy) or 1
        return (-dy / L, dx / L)
    left, right = [], []
    for i, p in enumerate(pts):
        if i == 0:
            m = nrm(p, pts[1])
            k = 1
        elif i == len(pts) - 1:
            m = nrm(pts[i - 1], p)
            k = 1
        else:
            n1, n2 = nrm(pts[i - 1], p), nrm(p, pts[i + 1])
            mx, my = n1[0] + n2[0], n1[1] + n2[1]
            ml = math.hypot(mx, my) or 1
            m = (mx / ml, my / ml)
            k = 1 / max(0.5, m[0] * n2[0] + m[1] * n2[1])
        left.append((p[0] + m[0] * ws[i] * k, p[1] + m[1] * ws[i] * k))
        right.append((p[0] - m[0] * ws[i] * k, p[1] - m[1] * ws[i] * k))

    def cap(c, r, a0):
        return [(c[0] + r * math.cos(a0 - math.pi * j / n), c[1] + r * math.sin(a0 - math.pi * j / n)) for j in range(1, n)]
    e = nrm(pts[-2], pts[-1])
    s = nrm(pts[0], pts[1])
    poly = left + cap(pts[-1], ws[-1], math.atan2(e[1], e[0])) + right[::-1] + cap(pts[0], ws[0], math.atan2(-s[1], -s[0]))
    return poly


def ring(cx, cy, rx, ry, w, n=28):
    outer = [(cx + rx * math.cos(2 * math.pi * j / n) + SLANT * ry * math.sin(2 * math.pi * j / n), cy + ry * math.sin(2 * math.pi * j / n)) for j in range(n)]
    inner = [(cx + (rx - w) * math.cos(2 * math.pi * j / n) + SLANT * (ry - w) * math.sin(2 * math.pi * j / n), cy + (ry - w) * math.sin(2 * math.pi * j / n)) for j in range(n)]
    return [outer, ('hole', inner)]


def sl(x, y):
    """A point on the slanted grid: x measured at the baseline."""
    return (x + SLANT * y, y)


def poly_rec(polys):
    from fontTools.pens.recordingPen import RecordingPen
    rec = RecordingPen()
    for pl in polys:
        hole = isinstance(pl, tuple) and pl[0] == 'hole'
        pts = pl[1] if hole else pl
        a = sum(pts[i - 1][0] * pts[i][1] - pts[i][0] * pts[i - 1][1] for i in range(len(pts))) / 2
        if (a > 0) != hole:          # outlines clockwise like the brush font, holes the other way
            pts = pts[::-1]
        rec.moveTo(pts[0])
        for q in pts[1:]:
            rec.lineTo(q)
        rec.closePath()
    return rec


def brush_symbols(gs, cm):
    """{char: (recording, advance)} for symbols the brush font lacks."""
    from fontTools.pens.recordingPen import RecordingPen
    from fontTools.pens.transformPen import TransformPen

    def part(c, dx=0, dy=0, rot=False, into=None):
        rec = into if into is not None else RecordingPen()
        # rot: half turn about the glyph's centre (an opening quote from the comma)
        m = (-1, 0, 0, -1, 140 + dx, 118 + dy) if rot else (1, 0, 0, 1, dx, dy)
        gs[cm[ord(c)]].draw(TransformPen(rec, m))
        return rec

    def mix(*recs):
        out = RecordingPen()
        for r in recs:
            out.value += r.value
        return out
    D = lambda pl: poly_rec(pl)
    mid = 235                                   # middle of the x-height
    out = {}
    out['-'] = (D([trail([sl(20, mid - 12), sl(255, mid + 12)], SW, SW * 0.8)]), 330)
    out['\u2013'] = (D([trail([sl(20, mid - 12), sl(380, mid + 12)], SW, SW * 0.8)]), 450)
    out['\u2014'] = (D([trail([sl(20, mid - 14), sl(640, mid + 14)], SW, SW * 0.75)]), 710)
    out['_'] = (D([trail([(10, -40), (390, -30)], SW * 0.9, SW * 0.75)]), 420)
    tick = lambda x: trail([sl(x, 660), sl(x - 10, 500)], SW, SW * 0.45)
    out["'"] = (D([tick(70)]), 200)
    out['"'] = (D([tick(70), tick(185)]), 315)
    qy = 520                                     # quotes: the comma lifted to cap height
    out['\u2019'] = (part(',', 25 + SLANT * qy, qy), 200)
    out['\u2018'] = (part(',', 25 + SLANT * qy, qy, rot=True), 200)
    out['\u201D'] = (mix(part(',', 25 + SLANT * qy, qy), part(',', 140 + SLANT * qy, qy)), 315)
    out['\u201C'] = (mix(part(',', 25 + SLANT * qy, qy, rot=True), part(',', 140 + SLANT * qy, qy, rot=True)), 315)
    up = 270
    out[':'] = (mix(part('.', 10), part('.', 10 + SLANT * up, up)), 180)
    out[';'] = (mix(part(',', 10), part('.', 14 + SLANT * up, up)), 190)
    out['/'] = (D([trail([(10, -10), (330, 680)], SW * 0.95, SW * 0.8)]), 360)
    out['+'] = (D([trail([sl(20, mid - 6), sl(330, mid + 8)], SW, SW * 0.85),
                   trail([sl(180, mid + 165), sl(170, mid - 165)], SW, SW * 0.85)]), 370)
    out['='] = (D([trail([sl(25, mid + 70), sl(280, mid + 82)], SW, SW * 0.8),
                   trail([sl(25, mid - 75), sl(280, mid - 63)], SW, SW * 0.8)]), 330)
    out['#'] = (D([trail([sl(150, 600), sl(110, 40)], SW * 0.9, SW * 0.75), trail([sl(330, 600), sl(290, 40)], SW * 0.9, SW * 0.75),
                   trail([sl(20, 420), sl(440, 435)], SW * 0.9, SW * 0.75), trail([sl(10, 215), sl(420, 230)], SW * 0.9, SW * 0.75)]), 470)
    out['~'] = (D([trail([sl(20 + 280 * t / 16, mid + 55 * math.sin(math.pi * 2 * t / 16 + 0.6)) for t in range(17)], SW, SW * 0.8)]), 330)
    out['%'] = (D([*ring(*sl(115, 520), 80, 105, SW * 0.72), *ring(*sl(370, 150), 80, 105, SW * 0.72),
                   trail([(60, 0), (560, 680)], SW * 0.9, SW * 0.75)]), 560)
    chev = lambda x: trail([sl(x + 120, mid + 150), sl(x, mid), sl(x + 120, mid - 150)], SW * 0.85, SW * 0.7)
    chevr = lambda x: trail([sl(x, mid + 150), sl(x + 120, mid), sl(x, mid - 150)], SW * 0.85, SW * 0.7)
    out['\u00AB'] = (D([chev(40), chev(170)]), 380)
    out['\u00BB'] = (D([chevr(40), chevr(170)]), 380)
    return out



def add_brush(order, glyphs, cmap):
    """Copies the desktop app's brush letters, one per cell, centred, so titles can use them."""
    from fontTools.ttLib import TTFont
    from fontTools.pens.cu2quPen import Cu2QuPen
    from fontTools.pens.transformPen import TransformPen
    f = TTFont(BRUSH)
    gs, cm, hm = f.getGlyphSet(), f.getBestCmap(), f['hmtx']
    items = []
    for cp in sorted(cm):
        if cp <= 0x20:
            continue
        ch = chr(cp)
        src = gs[cm[cp]]
        adv = hm[cm[cp]][0]
        if ch in ACCENTED:
            src = compose(gs, cm, ch) or src
            adv = hm[cm[ord(ACCENTED[ch])]][0]
        items.append((cp, src, adv))
    have = {cp for cp, _, _ in items}
    for ch, (src, adv) in brush_symbols(gs, cm).items():
        if ord(ch) not in have:
            items.append((ord(ch), src, adv))
    chars = []
    for cp, src, adv in items:
        src = thin(src)

        def emit(name, code, scale, cells, dy):
            a = adv * scale
            sx = min(1.0, CELL * (cells + 0.5) / a) if a else 1.0      # squeeze the widest letters a little
            dx = (CELL * cells - a * sx) / 2
            pen = TTGlyphPen(None)
            tp = TransformPen(Cu2QuPen(pen, 1.0, reverse_direction=True), (scale * sx, 0, 0, scale, dx, dy))
            src.replay(tp) if hasattr(src, 'replay') else src.draw(tp)
            order.append(name)
            glyphs[name] = pen.glyph()
            cmap[code] = name

        emit(f'brush{cp:04X}', BRUSH_BASE + cp, BRUSH_SCALE, 1, 0)
        # big headers: the letter at double size over two rows and two cells; the top-row glyph and the
        # bottom-row glyph are the same outline shifted by one row, so it reads right whether or not the
        # terminal clips glyphs to their row
        big = BRUSH_SCALE * 1.6
        emit(f'bigtop{cp:04X}', BIG_TOP + cp, big, 2, BIG_BASELINE - (ASC - DESC))
        emit(f'bigbot{cp:04X}', BIG_BOTTOM + cp, big, 2, BIG_BASELINE)
        chars.append(chr(cp))
    return chars


def build():
    order = ['.notdef', 'space']
    glyphs = {'.notdef': TTGlyphPen(None).glyph(), 'space': TTGlyphPen(None).glyph()}
    cmap = {0x20: 'space'}
    for i, (name, fn) in enumerate(ICONS):
        order.append(name)
        glyphs[name] = draw(fn())
        cmap[BASE + i] = name
        cmap[BASE_BMP + i] = name
    brush_chars = add_brush(order, glyphs, cmap)
    from fontTools.ttLib import TTFont
    mono = TTFont(MONO)
    mgs = mono.getGlyphSet(location={'wght': 700}) if 'fvar' in mono else mono.getGlyphSet()
    mcm = mono.getBestCmap()
    for cp in range(0x21, 0x7F):
        name = f'key{cp:02X}'
        order.append(name)
        glyphs[name] = key_glyph(chr(cp), 2, mgs, mcm)
        cmap[KEY_BASE + cp] = name
    for i, (kname, legend, cells) in enumerate(KEYS):
        name = f'key_{kname.lower()}'
        order.append(name)
        glyphs[name] = key_glyph(legend, cells, mgs, mcm)
        cmap[KEY_NAMED + i] = name
    # pill cap variants (variant 0 keeps the original BASE codepoints)
    for v, _, kw in CAP_VARIANTS[1:]:
        kw = kw if kw is not None else dict(y0=KEY_Y0, y1=KEY_Y1)
        for j, side in enumerate(('left', 'right')):
            name = f'cap{v}_{side}'
            order.append(name)
            glyphs[name] = draw(cap(side, **kw))
            cmap[CAP_VAR_BASE + 2 * v + j] = name
    # keycaps cut into 1-cell halves
    for cp in range(0x21, 0x7F):
        for j, g in enumerate(key_halves(chr(cp), 2, mgs, mcm)):
            name = f'key{cp:02X}_{j}'
            order.append(name)
            glyphs[name] = g
            cmap[(KEY_SPLIT_L, KEY_SPLIT_R)[j] + cp] = name
    for i, (kname, legend, cells) in enumerate(KEYS):
        for j, g in enumerate(key_halves(legend, cells, mgs, mcm)):
            name = f'key_{kname.lower()}_{j}'
            order.append(name)
            glyphs[name] = g
            cmap[KEY_NAMED_SPLIT + 3 * i + j] = name
    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(cmap)
    fb.setupGlyf(glyphs)
    metrics = {}
    for g in order:
        gl = glyphs[g]
        gl.recalcBounds(fb.font['glyf']) if hasattr(gl, 'recalcBounds') else None
        metrics[g] = (CELL, getattr(gl, 'xMin', 0))
    fb.setupHorizontalMetrics(metrics)
    fb.setupHorizontalHeader(ascent=ASC, descent=DESC, lineGap=0)
    fb.setupNameTable({'familyName': 'YTune TUI Icons', 'styleName': 'Regular', 'fullName': 'YTune TUI Icons',
                       'psName': 'YTuneTUIIcons-Regular', 'uniqueFontIdentifier': 'YTune TUI Icons 1.0', 'version': 'Version 1.000',
                       'copyright': 'YTune contributors', 'licenseDescription': 'SIL Open Font License 1.1'})
    fb.setupOS2(sTypoAscender=ASC, sTypoDescender=DESC, sTypoLineGap=0, usWinAscent=WIN_ASC, usWinDescent=WIN_DESC,
                xAvgCharWidth=CELL, fsSelection=0x40,
                panose={'bFamilyType': 2, 'bSerifStyle': 0, 'bWeight': 5, 'bProportion': 9, 'bContrast': 0,
                        'bStrokeVariation': 0, 'bArmStyle': 0, 'bLetterForm': 0, 'bMidline': 0, 'bXHeight': 0})
    fb.setupPost(isFixedPitch=1)
    fb.font['hhea'].advanceWidthMax = CELL
    out = os.path.join(HERE, 'ytune-tui-icons.ttf')
    fb.save(out)
    # Rust constants
    rs = ['// Generated by assets/icons/build_icons.py: codepoints of the "YTune TUI Icons" font.', '#![allow(dead_code)]', '']
    for i, (name, _) in enumerate(ICONS):
        rs.append(f"pub const {name.upper()}: &str = \"\\u{{{BASE + i:X}}}\";")
    rs.append('')
    rs.append(f'/// "YTune Brush" title letters live at BRUSH_BASE + the character.')
    rs.append(f'pub const BRUSH_BASE: u32 = 0x{BRUSH_BASE:X};')
    rs.append('/// Big two-row brush headers: each letter is 2 cells wide (char + blank), top row then bottom row.')
    rs.append(f'pub const BIG_TOP: u32 = 0x{BIG_TOP:X};')
    rs.append(f'pub const BIG_BOTTOM: u32 = 0x{BIG_BOTTOM:X};')
    rs.append('pub const BRUSH_CHARS: &str = ' + json.dumps(''.join(brush_chars), ensure_ascii=False) + ';')
    rs.append('')
    rs.append('/// Keycaps: a printable ASCII key at KEY_BASE + the character, 2 cells (glyph + blank).')
    rs.append(f'pub const KEY_BASE: u32 = 0x{KEY_BASE:X};')
    rs.append('/// Named keycaps: (keymap label, glyph, cells: the glyph + blanks after it).')
    rs.append('pub const KEY_NAMED: &[(&str, &str, u16)] = &[')
    for i, (kname, _, cells) in enumerate(KEYS):
        rs.append(f'    ("{kname}", "\\u{{{KEY_NAMED + i:X}}}", {cells}),')
    rs.append('];')
    rs.append('')
    rs.append('/// Pill cap experiment: (left, right) per variant id (YTUNE_CAPS / tui.toml caps_variant).')
    rs.append('pub const CAP_VARIANTS: &[(&str, &str)] = &[')
    for v, desc, _ in CAP_VARIANTS:
        l, r = (BASE + 13, BASE + 14) if v == 0 else (CAP_VAR_BASE + 2 * v, CAP_VAR_BASE + 2 * v + 1)
        rs.append(f'    ("\\u{{{l:X}}}", "\\u{{{r:X}}}"), // {v}: {desc}')
    rs.append('];')
    rs.append('/// 1-cell keycap halves (YTUNE_KEYCAPS=split): ASCII key c at KEY_SPLIT_L + c / KEY_SPLIT_R + c;')
    rs.append('/// named key i (KEY_NAMED order), cell j at KEY_NAMED_SPLIT + 3i + j.')
    rs.append(f'pub const KEY_SPLIT_L: u32 = 0x{KEY_SPLIT_L:X};')
    rs.append(f'pub const KEY_SPLIT_R: u32 = 0x{KEY_SPLIT_R:X};')
    rs.append(f'pub const KEY_NAMED_SPLIT: u32 = 0x{KEY_NAMED_SPLIT:X};')
    with open(os.path.join(HERE, '..', '..', 'src', 'ui', 'icons_gen.rs'), 'w', encoding='utf-8', newline='\n') as f:
        f.write('\n'.join(rs) + '\n')
    return out


def preview(ttf):
    from PIL import Image, ImageDraw, ImageFont
    mono = r'C:\Windows\Fonts\CascadiaMono.ttf'
    img = Image.new('RGB', (1500, 1250), (24, 24, 28))
    d = ImageDraw.Draw(img)
    y = 12
    for sz in (16, 22, 34):
        icon, text = ImageFont.truetype(ttf, sz), ImageFont.truetype(mono, sz)
        x = 12
        d.text((x, y), f'{sz}px', font=ImageFont.truetype(mono, 12), fill=(130, 130, 130))
        x = 70
        for i in range(len(ICONS)):
            d.text((x, y), chr(BASE + i), font=icon, fill=(232, 120, 98))
            x += int(sz * 1.3)
        d.text((x + 20, y), 'Get Lucky  Daft Punk  1:21', font=text, fill=(225, 225, 225))
        y += int(sz * 1.7)
    big = ImageFont.truetype(ttf, 150)
    lab = ImageFont.truetype(mono, 14)
    x = 10
    for i, (name, _) in enumerate(ICONS):
        d.text((x, y), chr(BASE + i), font=big, fill=(232, 120, 98))
        d.text((x + 10, y + 150), name, font=lab, fill=(160, 160, 160))
        x += 120
        if x > 1000:
            x, y = 10, y + 180
    y += 190
    for sz in (14, 18, 28):
        kf = ImageFont.truetype(ttf, sz)
        x = 12
        for cp in [ord(c) for c in 'jkG/?:[+'] :
            d.text((x, y), chr(KEY_BASE + cp), font=kf, fill=(225, 225, 225))
            x += int(sz * 1.3)
        for i, (_, _, cells) in enumerate(KEYS):
            d.text((x, y), chr(KEY_NAMED + i), font=kf, fill=(225, 225, 225))
            x += int(sz * 0.6 * (cells + 1))
        y += int(sz * 1.6)
    # pill cap variants: each as [cap][body x3][cap] at three sizes, then split keycaps
    for sz in (16, 22, 34):
        f, lab2 = ImageFont.truetype(ttf, sz), ImageFont.truetype(mono, 12)
        cw, x = int(sz * CELL / (ASC - DESC)), 12
        for v, _, _ in CAP_VARIANTS:
            l, r = (BASE + 13, BASE + 14) if v == 0 else (CAP_VAR_BASE + 2 * v, CAP_VAR_BASE + 2 * v + 1)
            d.text((x, y), f'V{v}', font=lab2, fill=(130, 130, 130))
            x += 24
            d.rectangle([x + cw, y, x + 4 * cw - 1, y + sz - 1], fill=(232, 120, 98))
            d.text((x, y), chr(l), font=f, fill=(232, 120, 98))
            d.text((x + 4 * cw, y), chr(r), font=f, fill=(232, 120, 98))
            x += 6 * cw + 10
        for k in [KEY_SPLIT_L + ord('j'), KEY_SPLIT_R + ord('j'), None, KEY_NAMED_SPLIT, KEY_NAMED_SPLIT + 1, KEY_NAMED_SPLIT + 2]:
            if k:
                d.text((x, y), chr(k), font=f, fill=(225, 225, 225))
            x += cw
        y += int(sz * 1.5)
    p = os.path.join(HERE, 'preview.png')
    img.save(p)
    return p


def preview_titles(ttf, out):
    from PIL import Image, ImageDraw, ImageFont
    lines = ['All-time essentials Brazil', "Rock 'n' Roll: 80s/90s", 'Lo-fi \u2014 beats', '\u201cA\u201d \u2018b\u2019 #1 + 50% = a_b ~ \u00abx\u00bb; c\u2013d "e"']
    cw, ch = 24, 50                             # emulate a terminal cell: 1200/2048 wide
    f = ImageFont.truetype(ttf, int(ch * 2048 / (ASC - DESC)))
    img = Image.new('RGB', (cw * 2 * 50, ch * 13), (24, 24, 28))
    d = ImageDraw.Draw(img)
    asc = f.getmetrics()[0]
    y = 10
    for t in lines:
        for i, c in enumerate(t):
            if c != ' ':
                d.text((10 + i * cw, y + ch - asc + int(ASC / (ASC - DESC) * ch) - ch), chr(BRUSH_BASE + ord(c)), font=f, fill=(235, 235, 235))
        y += ch + 6
    for t in lines[:3]:
        for row, base in ((0, BIG_TOP), (1, BIG_BOTTOM)):
            for i, c in enumerate(t):
                if c != ' ':
                    d.text((10 + i * 2 * cw, y + row * ch + ch - asc + int(ASC / (ASC - DESC) * ch) - ch), chr(base + ord(c)), font=f, fill=(235, 235, 235))
        y += 2 * ch + 10
    img.save(out)
    return out


if __name__ == '__main__':
    t = build()
    print('font:', t)
    print('preview:', preview(t))
    if os.path.isdir('E:/tmp-cargo'):
        print('titles:', preview_titles(t, 'E:/tmp-cargo/brush-preview.png'))
