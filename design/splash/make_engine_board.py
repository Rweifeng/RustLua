# -*- coding: utf-8 -*-
"""Presentation board for the two installed engine splash assets."""
from PIL import Image, ImageDraw, ImageFont
import os

ROOT = os.path.dirname(os.path.abspath(__file__))
ENGINE = os.path.abspath(os.path.join(ROOT, "..", "..", "engine", "assets"))
FONTS = os.path.join(ROOT, "fonts")
W, H = 1600, 900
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


def main():
    canvas = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(canvas)
    mono = os.path.join(FONTS, "Manrope.ttf")
    f_title = font(mono, 24, [300])
    f_kicker = font(mono, 10, [500])
    f_name = font(mono, 12, [600])
    f_small = font(mono, 9, [500])
    f_cn = font(CN, 11, [300])

    d.text((50, 58), "ENGINE SPLASH / 01B", font=f_title, fill=INK)
    d.text((50, 90), "CORMORANT 600 / NOCTURNE PALETTE", font=f_kicker, fill=MUTED)
    d.text((W - 50, 58), "LANDSCAPE 1280×720", font=f_kicker, fill=ACCENT, anchor="rs")
    d.text((W - 50, 90), "PORTRAIT 720×1280", font=f_kicker, fill=DIM, anchor="rs")
    d.line([(50, 120), (W - 50, 120)], fill=LINE, width=1)

    landscape = Image.open(os.path.join(ENGINE, "engine_splash.png")).convert("RGB")
    portrait = Image.open(os.path.join(ENGINE, "engine_splash_portrait.png")).convert("RGB")
    landscape = landscape.resize((1000, 562), Image.LANCZOS)
    portrait = portrait.resize((360, 640), Image.LANCZOS)

    d.text((50, 150), "LANDSCAPE", font=f_name, fill=INK)
    d.text((50, 168), "engine/assets/engine_splash.png", font=f_small, fill=MUTED)
    canvas.paste(landscape, (50, 190))
    d.rectangle([50, 190, 1049, 751], outline=(56, 48, 41), width=1)

    d.text((1100, 150), "PORTRAIT", font=f_name, fill=INK)
    d.text((1100, 168), "engine/assets/engine_splash_portrait.png", font=f_small, fill=MUTED)
    canvas.paste(portrait, (1100, 190))
    d.rectangle([1100, 190, 1459, 829], outline=(56, 48, 41), width=1)

    d.line([(50, 788), (1049, 788)], fill=LINE, width=1)
    d.text((50, 806), "Contain-safe at the design orientation: 1280×720 fills a 16:9 window,",
           font=f_small, fill=MUTED)
    d.text((50, 822), "720×1280 fills a 9:16 window. The same logo system, recomposed.",
           font=f_small, fill=MUTED)
    d.text((50, 856), "01B 已替换引擎内置横竖两版；窗口 icon / ICO 同步为烟草棕黑。", font=f_cn, fill=DIM)

    canvas.save(os.path.join(ROOT, "engine-splash-preview.png"), optimize=True)
    print("engine board", canvas.size)


if __name__ == "__main__":
    main()
