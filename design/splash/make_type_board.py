# -*- coding: utf-8 -*-
"""Comparison board for the four Nocturne typography options."""
from PIL import Image, ImageDraw, ImageFont
import os

ROOT = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(ROOT, "fonts")
PRE = os.path.join(ROOT, "preview")
PRE_TYPE = os.path.join(PRE, "type")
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
    f_cn = font(CN, 11, [300])

    tracked(d, "01 / TYPOGRAPHY", f_display, 60, 72, INK, 8.5)
    tracked(d, "NOCTURNE PALETTE LOCKED / FOUR TYPE DIRECTIONS", f_kicker, 60, 93, MUTED, 2.4)
    d.text((W - 60, 72), "SAME COLOUR / SAME ICON", font=f_kicker, fill=DIM, anchor="rs")
    d.text((W - 60, 93), "ONLY TYPE CHANGED", font=f_kicker, fill=ACCENT, anchor="rs")
    d.line([(60, 112), (W - 60, 112)], fill=LINE, width=1)

    items = [
        ("00", "CURRENT", "BODONI MODA 450 / TRACKING .14", os.path.join(PRE, "01_nocturne.png")),
        ("A", "BODONI 600", "THICKER HAIRLINES / TRACKING .10", os.path.join(PRE_TYPE, "01a_bodoni-display.png")),
        ("B", "CORMORANT 600", "MORE SOLID / TRACKING .09", os.path.join(PRE_TYPE, "01b_cormorant.png")),
        ("C", "CINZEL 500", "MAXIMUM AUTHORITY / TRACKING .16", os.path.join(PRE_TYPE, "01c_cinzel.png")),
        ("D", "MANROPE 300", "CLEAREST AT DISTANCE / TRACKING .25", os.path.join(PRE_TYPE, "01d_manrope.png")),
    ]
    xcols = [60, 900]
    yrows = [150, 690, 1230]
    tw, th = 800, 450
    for i, (num, name, spec, path) in enumerate(items):
        col = i % 2
        row = i // 2
        x = xcols[col]
        y = yrows[row]
        tracked(d, num, f_num, x, y - 16, ACCENT, 1.5)
        tracked(d, name, f_name, x + 28, y - 15, INK, 2.1)
        tracked(d, spec, f_spec, x + 28, y - 2, MUTED, 1.5)
        tile = Image.open(path).convert("RGB").resize((tw, th), Image.LANCZOS)
        canvas.paste(tile, (x, y + 10))
        d.rectangle([x, y + 10, x + tw - 1, y + 10 + th - 1], outline=(56, 48, 41), width=1)

    # Notes panel
    x, y = xcols[1], yrows[2]
    d.rectangle([x, y + 10, x + tw - 1, y + 10 + th - 1], fill=(15, 14, 12), outline=(56, 48, 41), width=1)
    tracked(d, "WHY IT READS BETTER", f_panel, x + 30, y + 54, INK, 2.8)
    d.line([(x + 30, y + 70), (x + 220, y + 70)], fill=ACCENT, width=1)

    rows = [
        ("01", "Heavier stem weight", "The 450 hairlines were disappearing on the dark ground."),
        ("02", "Tighter tracking", "RUSTLUA reads as one word, not seven separate letters."),
        ("03", "Brighter ivory", "#F7EFE3 gives the wordmark a cleaner edge at 1280."),
        ("04", "Stronger subtitle", "12px / 600 / #B3A18C, still quiet but no longer faint."),
    ]
    for i, (num, title, note) in enumerate(rows):
        yy = y + 120 + i * 55
        tracked(d, num, f_small, x + 30, yy, DIM, 1.2)
        tracked(d, title, f_row, x + 66, yy, INK, 1.0)
        d.text((x + 66, yy + 18), note, font=f_small, fill=MUTED)

    d.line([(x + 30, y + 385), (x + 770, y + 385)], fill=LINE, width=1)
    d.text((x + 30, y + 402), "B = best balance. C = most authority. A = closest to current. D = most modern.",
           font=f_small, fill=MUTED)
    d.text((x + 30, y + 420), "同一套配色、icon 与细线，只改字体。", font=f_cn, fill=DIM)

    canvas.save(os.path.join(ROOT, "01-type-options.png"), optimize=True)
    print("type board", canvas.size)


if __name__ == "__main__":
    main()
