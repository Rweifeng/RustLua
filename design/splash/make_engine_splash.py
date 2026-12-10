# -*- coding: utf-8 -*-
"""Install the chosen 01B type direction as the engine's built-in splash.

Landscape: engine/assets/engine_splash.png          1280x720
Portrait:  engine/assets/engine_splash_portrait.png 720x1280

The engine picks the built-in image by window orientation and contains it
without cropping, so both files are rendered at their exact design sizes.
Run with --check to verify the installed bytes without writing.
"""
from PIL import Image, ImageDraw
import argparse
import io
import os
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(ROOT, "..", ".."))
sys.path.insert(0, ROOT)
import generate as g  # noqa: E402

ENGINE_ASSETS = os.path.join(REPO, "engine", "assets")
OUT_ENGINE = os.path.join(ROOT, "out", "engine")
PRE = os.path.join(ROOT, "preview", "engine")

WORD_COLOR = g.hx("F7EFE3")
SUB_COLOR = g.hx("B3A18C")
COPPER = g.hx("C07A4C")

# 01B: Cormorant Garamond 600, tighter tracking, brighter ivory.
LAND_W, LAND_H = 1280, 720
PORT_W, PORT_H = 720, 1280

# Portrait-specific composition: icon at ~41% height, generous top/bottom.
PORT_ICON_SIZE = 248
PORT_ICON_TOP = 404
PORT_WORD_SIZE = 78
PORT_WORD_BASELINE = 794
PORT_RULE_Y = 826
PORT_RULE_WIDTH = 84
PORT_SUB_BASELINE = 864


def render_portrait():
    cfg = g.CFG["01_nocturne"]
    bg = cfg["bg"]
    canvas = g.make_bg(bg["center"], bg["edge"], bg["glow"],
                       bg["glow_strength"], bg["seed"], bg["grain"],
                       bg["vignette"], False, design_size=(PORT_W, PORT_H))

    icon_cfg = cfg["icon"]
    icon = g.tinted_icon(cfg["tile"])
    g.draw_icon(canvas, icon, PORT_ICON_SIZE, PORT_ICON_TOP,
                icon_cfg.get("shadow"), icon_cfg.get("glow"))

    draw = ImageDraw.Draw(canvas, "RGBA")
    font = g.load_font("CormorantGaramond.ttf", PORT_WORD_SIZE * g.S, [600])
    word_w = g.draw_tracked(draw, "RUSTLUA", font,
                            PORT_WORD_BASELINE * g.S,
                            WORD_COLOR + (255,),
                            0.09 * PORT_WORD_SIZE * g.S,
                            PORT_W * g.S / 2)

    draw.rectangle([
        (PORT_W / 2 - PORT_RULE_WIDTH / 2) * g.S,
        (PORT_RULE_Y - 0.5) * g.S,
        (PORT_W / 2 + PORT_RULE_WIDTH / 2) * g.S,
        (PORT_RULE_Y + 0.5) * g.S,
    ], fill=COPPER + (255,))

    sub_font = g.load_font("Manrope.ttf", 12 * g.S, [600])
    sub_w = g.draw_tracked(draw, "GAME ENGINE", sub_font,
                           PORT_SUB_BASELINE * g.S, SUB_COLOR + (255,),
                           0.48 * 12 * g.S, PORT_W * g.S / 2)

    master = canvas.convert("RGB")
    small = master.resize((PORT_W, PORT_H), Image.LANCZOS)
    print("portrait", "word", round(word_w / g.S, 1), "sub", round(sub_w / g.S, 1))
    return master, small


def render_landscape():
    source = os.path.join(ROOT, "out", "type", "01b_cormorant.png")
    master = Image.open(source).convert("RGB")
    if master.size != (LAND_W * 2, LAND_H * 2):
        raise SystemExit(f"unexpected 01B master size: {master.size}")
    small = master.resize((LAND_W, LAND_H), Image.LANCZOS)
    print("landscape", small.size)
    return small


def png_bytes(image):
    buffer = io.BytesIO()
    image.save(buffer, format="PNG", optimize=True)
    return buffer.getvalue()


def check_asset(path, image):
    expected = png_bytes(image)
    if not os.path.exists(path):
        print(f"FAIL {os.path.relpath(path, REPO)} missing")
        return False
    with open(path, "rb") as handle:
        actual = handle.read()
    if actual != expected:
        print(f"FAIL {os.path.relpath(path, REPO)} differs from 01B render")
        return False
    print(f"OK   {os.path.relpath(path, REPO)} ({len(actual)} bytes)")
    return True


def main():
    parser = argparse.ArgumentParser(description="安装/校验 01B 引擎启动图")
    parser.add_argument("--check", action="store_true", help="只校验，不写文件")
    args = parser.parse_args()
    if not args.check:
        os.makedirs(OUT_ENGINE, exist_ok=True)
        os.makedirs(PRE, exist_ok=True)

    landscape = render_landscape()
    portrait_master, portrait = render_portrait()
    targets = (
        (os.path.join(ENGINE_ASSETS, "engine_splash.png"), landscape),
        (os.path.join(ENGINE_ASSETS, "engine_splash_portrait.png"), portrait),
    )

    if args.check:
        ok = all(check_asset(path, image) for path, image in targets)
        return 0 if ok else 1

    landscape.save(os.path.join(PRE, "01b_landscape_1280x720.png"), optimize=True)
    portrait.save(os.path.join(PRE, "01b_portrait_720x1280.png"), optimize=True)
    portrait_master.save(os.path.join(OUT_ENGINE, "01b_portrait_1440x2560.png"), optimize=True)
    for path, image in targets:
        image.save(path, optimize=True)
        print(f"wrote {os.path.relpath(path, REPO)} ({os.path.getsize(path)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
