# -*- coding: utf-8 -*-
"""Build a single presentation board comparing the five splash directions."""
from PIL import Image, ImageDraw, ImageFont
import os

ROOT = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(ROOT, "fonts")
PRE = os.path.join(ROOT, "preview")
OUT = os.path.join(ROOT, "out")
W, H = 1760, 1710
BG = (11, 10, 9)
INK = (237, 229, 218)
MUTED = (143, 133, 121)
DIM = (92, 84, 76)
ACCENT = (196, 138, 88)
LINE = (44, 38, 33)

CN = "C:/Windows/Fonts/NotoSansSC-VF.ttf"


def font(path, size, axes=None):
    f = ImageFont.truetype(path, size)
    if axes:
        try:
            f.set_variation_by_axes(axes)
        except Exception:
            pass
    return f


def tracked(draw, text, f, x, y, fill, tracking):
    for ch in text:
        draw.text((x, y), ch, font=f, fill=fill, anchor="ls")
        x += f.getlength(ch) + tracking


def tracked_width(text, f, tracking):
    return sum(f.getlength(ch) for ch in text) + tracking * max(0, len(text) - 1)


def centered(draw, text, f, cx, y, fill, tracking):
    w = tracked_width(text, f, tracking)
    tracked(draw, text, f, cx - w / 2, y, fill, tracking)


def main():
    canvas = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(canvas)
    mono = os.path.join(FONTS, "Manrope.ttf")
    f_display = font(mono, 24, [300])
    f_kicker = font(mono, 10, [500])
    f_name = font(mono, 15, [600])
    f_spec = font(mono, 9, [500])
    f_num = font(mono, 11, [600])
    f_panel = font(mono, 13, [600])
    f_row = font(mono, 11, [500])
    f_small = font(mono, 9, [500])
    f_tiny = font(mono, 8, [500])
    f_cn = font(CN, 11, [300])

    # Header
    tracked(d, "RUSTLUA", f_display, 60, 72, INK, 8.5)
    tracked(d, "SPLASH COLOUR / TYPE STUDIES", f_kicker, 60, 93, MUTED, 2.6)
    d.text((W - 60, 72), "05 DIRECTIONS", font=f_kicker, fill=ACCENT, anchor="rs")
    d.text((W - 60, 93), "MARK UNTOUCHED / TILE DESIGNED", font=f_kicker, fill=DIM, anchor="rs")
    d.line([(60, 112), (W - 60, 112)], fill=LINE, width=1)

    items = [
        ("01", "NOCTURNE", "WARM BLACK / BODONI MODA", "01_nocturne.png",
         ["#17120F", "#F2E8D9", "#C07A4C", "#2B1C13"]),
        ("02", "ALABASTER", "IVORY PAPER / BODONI MODA", "02_alabaster.png",
         ["#FAF5EC", "#211B15", "#B76B40", "#3A2A20"]),
        ("03", "VERDIGRIS", "DEEP GREEN / CORMORANT GARAMOND", "03_verdigris.png",
         ["#18271F", "#EDE3D1", "#C38B59", "#18342A"]),
        ("04", "GRAPHITE", "GRAPHITE / MANROPE", "04_graphite.png",
         ["#1B2024", "#F2F2EE", "#C9875D", "#22282D"]),
        ("05", "BORDEAUX", "OXBLOOD / CINZEL", "05_bordeaux.png",
         ["#2A171B", "#EBDCCA", "#C48A58", "#301519"]),
    ]

    xcols = [60, 900]
    yrows = [150, 690, 1230]
    tw, th = 800, 450
    for i, (num, name, spec, fname, colors) in enumerate(items):
        col = i % 2
        row = i // 2
        x = xcols[col]
        y = yrows[row]
        # label line
        tracked(d, num, f_num, x, y - 16, ACCENT, 1.5)
        tracked(d, name, f_name, x + 28, y - 15, INK, 2.1)
        tracked(d, spec, f_spec, x + 28, y - 2, MUTED, 1.5)
        # tile
        tile = Image.open(os.path.join(PRE, fname)).convert("RGB")
        tile = tile.resize((tw, th), Image.LANCZOS)
        canvas.paste(tile, (x, y + 10))
        d.rectangle([x, y + 10, x + tw - 1, y + 10 + th - 1], outline=(56, 48, 41), width=1)

    # Sixth panel: palette logic
    x, y = xcols[1], yrows[2]
    d.rectangle([x, y + 10, x + tw - 1, y + 10 + th - 1], fill=(15, 14, 12), outline=(56, 48, 41), width=1)
    tracked(d, "PALETTE / TYPE / ICON", f_panel, x + 30, y + 54, INK, 2.8)
    d.line([(x + 30, y + 70), (x + 190, y + 70)], fill=ACCENT, width=1)

    d.text((x + 360, y + 94), "BG / TYPE / ACCENT / ICON", font=f_tiny, fill=DIM)

    for i, (num, name, spec, _, colors) in enumerate(items):
        yy = y + 122 + i * 50
        tracked(d, num, f_small, x + 30, yy, DIM, 1.2)
        tracked(d, name, f_row, x + 66, yy, INK, 1.2)
        for j, c in enumerate(colors):
            r = int(c[1:3], 16), int(c[3:5], 16), int(c[5:7], 16)
            bx = x + 360 + j * 24
            d.rectangle([bx, yy - 14, bx + 18, yy + 4], fill=r, outline=(74, 64, 54), width=1)
        tracked(d, spec.split(" / ")[-1], f_small, x + 500, yy, MUTED, 1.2)

    d.line([(x + 30, y + 385), (x + 770, y + 385)], fill=LINE, width=1)
    d.text((x + 30, y + 402), "Gear + moon mark untouched; tile colour designed per palette.",
           font=f_small, fill=MUTED)
    d.text((x + 30, y + 420), "标志图形保留，icon 底板按各版配色重设。", font=f_cn, fill=DIM)

    canvas.save(os.path.join(ROOT, "board.png"), optimize=True)
    print("board", canvas.size)


if __name__ == "__main__":
    main()
