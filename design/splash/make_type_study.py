# -*- coding: utf-8 -*-
"""Four typography options for the Nocturne (01) direction.

Palette, background and icon tile are locked to 01; only the type system changes.
"""
from PIL import Image, ImageDraw, ImageFont
import os
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, ROOT)
import generate as g  # noqa: E402

OUT = os.path.join(g.OUT, "type")
PRE = os.path.join(g.PRE, "type")
os.makedirs(OUT, exist_ok=True)
os.makedirs(PRE, exist_ok=True)

WORD_COLOR = g.hx("F7EFE3")
SUB_COLOR = g.hx("B3A18C")

OPTIONS = {
    "01a_bodoni-display": dict(
        kicker="A / BODONI DISPLAY",
        note="Bodoni Moda 600 · thicker hairlines · tighter tracking",
        font="BodoniModa.ttf", size=86, axes=[600, 96],
        tracking=0.10, baseline=485,
    ),
    "01b_cormorant": dict(
        kicker="B / CORMORANT",
        note="Cormorant Garamond 600 · softer · book-like",
        font="CormorantGaramond.ttf", size=96, axes=[600],
        tracking=0.09, baseline=483,
    ),
    "01c_cinzel": dict(
        kicker="C / CINZEL",
        note="Cinzel 500 · Roman caps · maximum authority",
        font="Cinzel.ttf", size=78, axes=[500],
        tracking=0.16, baseline=477,
    ),
    "01d_manrope": dict(
        kicker="D / MANROPE",
        note="Manrope 300 · even strokes · clearest at distance",
        font="Manrope.ttf", size=80, axes=[300],
        tracking=0.25, baseline=478,
    ),
}


def render(option, name):
    cfg = g.CFG["01_nocturne"]
    bg = cfg["bg"]
    canvas = g.make_bg(bg["center"], bg["edge"], bg["glow"],
                       bg["glow_strength"], bg["seed"], bg["grain"],
                       bg["vignette"], False)
    icon_cfg = cfg["icon"]
    icon = g.tinted_icon(cfg["tile"])
    g.draw_icon(canvas, icon, icon_cfg["size"], icon_cfg["top"],
                icon_cfg.get("shadow"), icon_cfg.get("glow"))

    draw = ImageDraw.Draw(canvas, "RGBA")
    font = g.load_font(option["font"], int(option["size"] * g.S), option["axes"])
    word_w = g.draw_tracked(draw, "RUSTLUA", font,
                            int(option["baseline"] * g.S),
                            WORD_COLOR + (255,),
                            option["tracking"] * option["size"] * g.S,
                            640 * g.S)

    rule = cfg["rule"]
    draw.rectangle([
        (640 - rule["width"] / 2) * g.S,
        (rule["y"] - rule["thickness"] / 2) * g.S,
        (640 + rule["width"] / 2) * g.S,
        (rule["y"] + rule["thickness"] / 2) * g.S,
    ], fill=rule["color"] + (255,))

    sub_font = g.load_font("Manrope.ttf", int(12 * g.S), [600])
    sub_w = g.draw_tracked(draw, "GAME ENGINE", sub_font,
                           int(542 * g.S), SUB_COLOR + (255,),
                           0.48 * 12 * g.S, 640 * g.S)

    hi = canvas.convert("RGB")
    hi.save(os.path.join(OUT, name + ".png"), optimize=True)
    hi.resize((g.W, g.H), Image.LANCZOS).save(os.path.join(PRE, name + ".png"), optimize=True)
    print(name, "word", round(word_w / g.S, 1), "sub", round(sub_w / g.S, 1))


def main():
    for name, opt in OPTIONS.items():
        render(opt, name)


if __name__ == "__main__":
    main()
