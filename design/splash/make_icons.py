# -*- coding: utf-8 -*-
"""Icon-tile comparison board: original navy tile vs. the five new bases."""
from PIL import Image, ImageDraw, ImageFont
import os
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, ROOT)
import generate as g  # noqa: E402  (local design generator)

W, H = 1760, 560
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


def rgb(value):
    value = value.lstrip("#")
    return tuple(int(value[i:i + 2], 16) for i in (0, 2, 4))


def card(icon, bg_hex, top_hex, bottom_hex, name, meta, light=False):
    w, h = 260, 360
    img = Image.new("RGBA", (w, h), rgb(bg_hex) + (255,))
    draw = ImageDraw.Draw(img)
    border = (216, 207, 194) if light else (52, 45, 38)
    draw.rectangle([0, 0, w - 1, h - 1], outline=border, width=1)

    icon = icon.resize((200, 200), Image.LANCZOS)
    shadow = (92, 70, 50) if light else (0, 0, 0)
    g.add_shadow(img, icon, (30, 43), shadow, 10 if light else 12, 0.20 if light else 0.34)
    img.alpha_composite(icon, (30, 35))

    ink = (33, 27, 21) if light else INK
    muted = (123, 104, 86) if light else MUTED
    name_font = font(os.path.join(g.FONTS, "Manrope.ttf"), 12, [600])
    meta_font = font(os.path.join(g.FONTS, "Manrope.ttf"), 8, [500])
    draw.text((24, 258), name, font=name_font, fill=ink)
    # tile-colour strip
    for x in range(60):
        t = x / 59
        c = tuple(int(rgb(top_hex)[i] * (1 - t) + rgb(bottom_hex)[i] * t) for i in range(3))
        draw.line([(24 + x, 280), (24 + x, 284)], fill=c)
    draw.rectangle([24, 280, 24 + 59, 284], outline=border, width=1)
    draw.text((24, 303), meta, font=meta_font, fill=muted)
    return img.convert("RGB")


def main():
    mono = os.path.join(g.FONTS, "Manrope.ttf")
    f_display = font(mono, 24, [300])
    f_kicker = font(mono, 10, [500])
    f_small = font(mono, 9, [500])
    f_cn = font(CN, 11, [300])

    canvas = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(canvas)
    tracked(d, "ICON TILE", f_display, 50, 50, INK, 8.5)
    tracked(d, "COLOUR / MATERIAL STUDIES", f_kicker, 50, 71, MUTED, 2.4)
    d.text((W - 50, 50), "05 DIRECTIONS", font=f_kicker, fill=ACCENT, anchor="rs")
    d.text((W - 50, 71), "MARK UNTOUCHED / TILE DESIGNED", font=f_kicker, fill=DIM, anchor="rs")
    d.line([(50, 92), (W - 50, 92)], fill=LINE, width=1)

    original = Image.open(g.ICON).convert("RGBA")
    cards = [card(original, "#0B0A09", "#0F192B", "#0F192B",
                  "ORIGINAL", "REFERENCE / #0F192B", light=False)]
    tiles = [
        ("01", "NOCTURNE", g.CFG["01_nocturne"]["tile"], "#17120F", False),
        ("02", "ALABASTER", g.CFG["02_alabaster"]["tile"], "#FAF5EC", True),
        ("03", "VERDIGRIS", g.CFG["03_verdigris"]["tile"], "#18271F", False),
        ("04", "GRAPHITE", g.CFG["04_graphite"]["tile"], "#1B2024", False),
        ("05", "BORDEAUX", g.CFG["05_bordeaux"]["tile"], "#2A171B", False),
    ]
    for num, name, tile, bg_hex, light in tiles:
        cards.append(card(g.tinted_icon(tile), bg_hex, tile["top"], tile["bottom"],
                          num + "  " + name,
                          "TILE " + tile["top"] + " -> " + tile["bottom"],
                          light=light))

    x0, gap = 50, 20
    for i, c in enumerate(cards):
        canvas.paste(c, (x0 + i * (260 + gap), 122))

    d.line([(50, 512), (W - 50, 512)], fill=LINE, width=1)
    d.text((50, 528), "Gear + crescent mark untouched. Tile colour, gradient and rim-light designed per palette.",
           font=f_small, fill=MUTED)
    d.text((50, 544), "标志图形保留；icon 底板颜色、微渐变和顶部高光按各版配色重新设计。",
           font=f_cn, fill=DIM)

    canvas.save(os.path.join(ROOT, "icons-tinted.png"), optimize=True)
    print("icons", canvas.size)


if __name__ == "__main__":
    main()
