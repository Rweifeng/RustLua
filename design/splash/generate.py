# -*- coding: utf-8 -*-
"""Generate premium splash-screen colour/typography studies for RUSTLUA.

The gear + crescent mark is kept intact. Its tile background is recoloured
per direction, with a shallow gradient and a fine top-edge highlight.
Outputs:
  out/<name>.png      2560x1440 master
  preview/<name>.png  1280x720 preview

The companion icon-tile comparison board is built by make_icons.py.
"""
from PIL import Image, ImageDraw, ImageFont, ImageFilter
import numpy as np
import os
import json

ROOT = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(ROOT, "fonts")
ICON = os.path.join(ROOT, "icon-source.png")
W, H = 1280, 720
S = 2
OUT = os.path.join(ROOT, "out")
PRE = os.path.join(ROOT, "preview")


def hx(value):
    value = value.lstrip("#")
    return tuple(int(value[i:i + 2], 16) for i in (0, 2, 4))


def smooth(t):
    t = np.clip(t, 0, 1)
    return t * t * (3 - 2 * t)


# The source mark uses three flat colours. We unmix the orange and cream
# foreground from the old navy tile so the tile can be recoloured without
# touching the gear or moon, including their anti-aliased edges.
SRC_BG = np.array([15, 25, 43], dtype=np.float32) / 255.0
SRC_ORANGE = np.array([218, 132, 79], dtype=np.float32) / 255.0
SRC_CREAM = np.array([247, 239, 217], dtype=np.float32) / 255.0


def _extract_mark():
    src = Image.open(ICON).convert("RGBA")
    arr = np.asarray(src).astype(np.float32)
    rgb = arr[..., :3] / 255.0
    tile_alpha = arr[..., 3] / 255.0

    p = rgb - SRC_BG
    v_orange = SRC_ORANGE - SRC_BG
    v_cream = SRC_CREAM - SRC_BG
    a_orange = np.clip((p @ v_orange) / np.dot(v_orange, v_orange), 0, 1)
    a_cream = np.clip((p @ v_cream) / np.dot(v_cream, v_cream), 0, 1)
    err_orange = np.linalg.norm(rgb - (SRC_BG + a_orange[..., None] * v_orange), axis=2)
    err_cream = np.linalg.norm(rgb - (SRC_BG + a_cream[..., None] * v_cream), axis=2)

    inside = tile_alpha > 0.99
    fg_rgb = np.zeros_like(rgb)
    fg_alpha = np.zeros_like(tile_alpha)
    use_orange = inside & (err_orange <= err_cream) & (a_orange > 0.01)
    use_cream = inside & (err_cream < err_orange) & (a_cream > 0.01)
    fg_rgb[use_orange] = SRC_ORANGE
    fg_alpha[use_orange] = a_orange[use_orange]
    fg_rgb[use_cream] = SRC_CREAM
    fg_alpha[use_cream] = a_cream[use_cream]
    return fg_rgb, fg_alpha, tile_alpha


FG_RGB, FG_ALPHA, TILE_ALPHA = _extract_mark()


def tinted_icon(tile):
    """Rebuild the icon with a new tile colour, gradient and top rim-light."""
    top = np.array(hx(tile["top"]), dtype=np.float32) / 255.0
    bottom = np.array(hx(tile["bottom"]), dtype=np.float32) / 255.0
    rim = np.array(hx(tile["rim"]), dtype=np.float32) / 255.0

    yy = np.linspace(0, 1, 256, dtype=np.float32)[:, None, None]
    tile_rgb = top[None, None, :] * (1 - yy) + bottom[None, None, :] * yy
    tile_rgb = np.repeat(tile_rgb, 256, axis=1)

    # A 2px edge band, faded down the sides, reads as a lacquer bevel.
    mask = Image.fromarray((TILE_ALPHA * 255).astype(np.uint8), "L")
    eroded = mask.filter(ImageFilter.MinFilter(5))
    band = (np.asarray(mask, dtype=np.float32) - np.asarray(eroded, dtype=np.float32)) / 255.0
    band = np.clip(band, 0, 1)
    yy2 = np.arange(256, dtype=np.float32)[:, None]
    fade = np.clip(1 - (yy2 - 3) / (256 * 0.58), 0, 1)
    fade = smooth(fade)
    band = band * fade * tile.get("rim_alpha", 0.5)
    tile_rgb = tile_rgb * (1 - band[..., None]) + rim * band[..., None]

    out_a = FG_ALPHA + TILE_ALPHA * (1 - FG_ALPHA)
    out_rgb = (FG_RGB * FG_ALPHA[..., None]
               + tile_rgb * TILE_ALPHA[..., None] * (1 - FG_ALPHA[..., None])) \
        / np.maximum(out_a[..., None], 1e-6)
    out = np.dstack([np.clip(out_rgb, 0, 1) * 255, out_a * 255]).astype(np.uint8)
    return Image.fromarray(out, "RGBA")


def make_bg(center, edge, glow, glow_strength=0.0, seed=1,
            grain=1.6, vignette=0.22, light=False, design_size=None):
    """Soft radial light with a fine, film-like grain (not a flat gradient)."""
    design_w, design_h = design_size if design_size else (W, H)
    w, h = design_w * S, design_h * S
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    cx, cy = w * 0.5, h * 0.42
    nx = (xx - cx) / (w * 0.72)
    ny = (yy - cy) / (h * 0.80)
    d = np.sqrt(nx * nx + ny * ny) / 1.35
    t = smooth(d)
    c = np.array(center, dtype=np.float32)
    e = np.array(edge, dtype=np.float32)
    img = c[None, None, :] * (1 - t[..., None]) + e[None, None, :] * t[..., None]

    # Broad secondary pool of light for depth.
    nx2 = (xx - w * 0.5) / (w * 0.48)
    ny2 = (yy - h * 0.37) / (h * 0.60)
    g = np.exp(-(nx2 * nx2 + ny2 * ny2) * 1.35)[..., None]
    img = img + np.array(glow, dtype=np.float32)[None, None, :] * g * glow_strength

    # Gentle grounding toward the lower edge.
    v = (yy / h)[..., None]
    img = img * (0.985 + 0.03 * (1 - v))

    # Vignette.
    nx3 = (xx - w * 0.5) / (w * 0.62)
    ny3 = (yy - h * 0.48) / (h * 0.68)
    r = np.sqrt(nx3 * nx3 + ny3 * ny3)
    vig = 1.0 - vignette * smooth(np.clip(r / 1.7, 0, 1)) ** 1.4
    img = img * vig[..., None]

    # Very subtle monochrome grain, slightly diffused so it reads as paper/film.
    rng = np.random.default_rng(seed)
    n = rng.normal(0, 1, (h, w)).astype(np.float32)
    n = Image.fromarray(((n * 0.5 + 0.5) * 255).clip(0, 255).astype(np.uint8))
    n = n.filter(ImageFilter.GaussianBlur(0.7))
    n = np.asarray(n, dtype=np.float32) - 127.5
    n = n / 127.5
    amp = grain * (0.85 if light else 1.3)
    img = img + n[..., None] * amp
    return Image.fromarray(np.clip(img, 0, 255).astype(np.uint8), "RGB").convert("RGBA")


def load_font(name, size, axes):
    font = ImageFont.truetype(os.path.join(FONTS, name), size)
    try:
        font.set_variation_by_axes(axes)
    except Exception as exc:  # pragma: no cover - diagnostics only
        print("axis warning", name, exc)
    return font


def tracked_width(text, font, tracking):
    return sum(font.getlength(ch) for ch in text) + tracking * max(0, len(text) - 1)


def draw_tracked(draw, text, font, baseline, fill, tracking, center_x):
    total = tracked_width(text, font, tracking)
    x = center_x - total / 2
    for ch in text:
        draw.text((x, baseline), ch, font=font, fill=fill, anchor="ls")
        x += font.getlength(ch) + tracking
    return total


def add_shadow(canvas, icon, pos, color, blur, opacity=1.0):
    w, h = canvas.size
    mask = Image.new("L", (w, h), 0)
    alpha = icon.split()[3].point(lambda v: int(v * opacity))
    mask.paste(alpha, pos)
    mask = mask.filter(ImageFilter.GaussianBlur(blur))
    shadow = Image.new("RGBA", (w, h), color + (255,))
    shadow.putalpha(mask)
    canvas.alpha_composite(shadow)


def add_glow(canvas, icon, pos, color, blur, opacity=1.0):
    w, h = canvas.size
    mask = Image.new("L", (w, h), 0)
    alpha = icon.split()[3].point(lambda v: int(v * opacity))
    mask.paste(alpha, pos)
    mask = mask.filter(ImageFilter.GaussianBlur(blur))
    glow = Image.new("RGBA", (w, h), color + (255,))
    glow.putalpha(mask)
    canvas.alpha_composite(glow)


def draw_icon(canvas, icon, size, top, shadow, glow=None):
    size = int(size * S)
    icon = icon.resize((size, size), Image.LANCZOS)
    x = (canvas.width - size) // 2
    y = int(top * S)
    if glow:
        add_glow(canvas, icon, (x, y), glow[0], glow[1] * S, glow[2])
    if shadow:
        add_shadow(canvas, icon, (x, y + int(shadow[2] * S)),
                   shadow[0], shadow[1] * S, shadow[3])
    canvas.alpha_composite(icon, (x, y))


def draw_frame(canvas, color, inset=40, width=1, alpha=70):
    d = ImageDraw.Draw(canvas, "RGBA")
    d.rectangle([inset * S, inset * S, canvas.width - inset * S, canvas.height - inset * S],
                outline=color + (alpha,), width=width * S)


def draw_ring(canvas, center, radius, color, alpha=50, width=1):
    d = ImageDraw.Draw(canvas, "RGBA")
    r = radius * S
    d.ellipse([center[0] * S - r, center[1] * S - r,
               center[0] * S + r, center[1] * S + r],
              outline=color + (alpha,), width=width * S)


def finish(img, name):
    hi = img.convert("RGB")
    hi.save(os.path.join(OUT, name + ".png"), optimize=True)
    prev = hi.resize((W, H), Image.LANCZOS)
    prev.save(os.path.join(PRE, name + ".png"), optimize=True)
    return hi, prev


CFG = {
    "01_nocturne": dict(
        bg=dict(center=hx("17120F"), edge=hx("060505"), glow=hx("5D3620"),
                glow_strength=0.16, seed=11, grain=1.8, vignette=0.27),
        icon=dict(size=172, top=184, shadow=(hx("000000"), 20, 10, 0.34),
                  glow=(hx("8C4D2B"), 26, 0.10)),
        tile=dict(top="#2B1C13", bottom="#180F0A", rim="#C07A4C", rim_alpha=0.55),
        word=dict(font="BodoniModa.ttf", size=84, axes=[450, 96],
                  tracking=0.14, color=hx("F2E8D9"), baseline=484),
        sub=dict(font="Manrope.ttf", size=11.5, axes=[500], tracking=0.50,
                 color=hx("A4937F"), baseline=540),
        rule=dict(y=508, width=84, color=hx("C07A4C"), thickness=1),
    ),
    "02_alabaster": dict(
        bg=dict(center=hx("FAF5EC"), edge=hx("E7DCCB"), glow=hx("FFFFFF"),
                glow_strength=0.30, seed=22, grain=1.2, vignette=0.10, light=True),
        icon=dict(size=180, top=180,
                  shadow=(hx("6B4C36"), 18, 12, 0.18), glow=None),
        tile=dict(top="#3A2A20", bottom="#271C15", rim="#D9B892", rim_alpha=0.55),
        word=dict(font="BodoniModa.ttf", size=88, axes=[500, 96],
                  tracking=0.13, color=hx("211B15"), baseline=486),
        sub=dict(font="Manrope.ttf", size=11.5, axes=[600], tracking=0.52,
                 color=hx("7B6856"), baseline=543),
        rule=dict(y=511, width=78, color=hx("B76B40"), thickness=1),
        frame=dict(color=hx("C6B097"), inset=40, width=1, alpha=45),
    ),
    "03_verdigris": dict(
        bg=dict(center=hx("18271F"), edge=hx("070E0B"), glow=hx("31503E"),
                glow_strength=0.20, seed=33, grain=1.7, vignette=0.28),
        icon=dict(size=172, top=180, shadow=(hx("000000"), 22, 10, 0.32),
                  glow=(hx("A56E45"), 26, 0.10)),
        tile=dict(top="#18342A", bottom="#0C1D17", rim="#C38B59", rim_alpha=0.50),
        word=dict(font="CormorantGaramond.ttf", size=95, axes=[300],
                  tracking=0.10, color=hx("EDE3D1"), baseline=481),
        sub=dict(font="Manrope.ttf", size=11.5, axes=[500], tracking=0.50,
                 color=hx("91A195"), baseline=540),
        rule=dict(y=508, width=92, color=hx("C38B59"), thickness=1),
        ring=dict(center=(640, 266), radius=116, color=hx("C38B59"),
                  alpha=32, width=1),
    ),
    "04_graphite": dict(
        bg=dict(center=hx("1B2024"), edge=hx("090B0D"), glow=hx("2F3B43"),
                glow_strength=0.16, seed=44, grain=1.7, vignette=0.30),
        icon=dict(size=160, top=192, shadow=(hx("000000"), 20, 9, 0.36),
                  glow=(hx("5A6A74"), 22, 0.08)),
        tile=dict(top="#22282D", bottom="#121619", rim="#A7B2B8", rim_alpha=0.38),
        word=dict(font="Manrope.ttf", size=78, axes=[200], tracking=0.30,
                  color=hx("F2F2EE"), baseline=476),
        sub=dict(font="Manrope.ttf", size=10.5, axes=[500], tracking=0.56,
                 color=hx("90999F"), baseline=532),
        rule=dict(y=500, width=54, color=hx("C9875D"), thickness=1),
    ),
    "05_bordeaux": dict(
        bg=dict(center=hx("2A171B"), edge=hx("10090B"), glow=hx("6A3336"),
                glow_strength=0.16, seed=55, grain=1.7, vignette=0.30),
        icon=dict(size=168, top=184, shadow=(hx("000000"), 20, 10, 0.34),
                  glow=(hx("8C4B3A"), 24, 0.10)),
        tile=dict(top="#301519", bottom="#190A0D", rim="#C48A58", rim_alpha=0.50),
        word=dict(font="Cinzel.ttf", size=80, axes=[400], tracking=0.18,
                  color=hx("EBDCCA"), baseline=478, offset_x=-6),
        sub=dict(font="Manrope.ttf", size=11.5, axes=[500], tracking=0.52,
                 color=hx("B19A8A"), baseline=541),
        rule=dict(y=507, width=104, color=hx("C48A58"), thickness=1, gap=18),
    ),
}


def main():
    summary = {}
    os.makedirs(OUT, exist_ok=True)
    os.makedirs(PRE, exist_ok=True)
    for name, cfg in CFG.items():
        bg_cfg = cfg["bg"]
        canvas = make_bg(bg_cfg["center"], bg_cfg["edge"], bg_cfg["glow"],
                         bg_cfg["glow_strength"], bg_cfg["seed"],
                         bg_cfg["grain"], bg_cfg["vignette"],
                         bg_cfg.get("light", False))
        if "frame" in cfg:
            draw_frame(canvas, cfg["frame"]["color"], cfg["frame"]["inset"],
                       cfg["frame"]["width"], cfg["frame"]["alpha"])
        if "ring" in cfg:
            draw_ring(canvas, cfg["ring"]["center"], cfg["ring"]["radius"],
                      cfg["ring"]["color"], cfg["ring"]["alpha"],
                      cfg["ring"]["width"])
        icon_cfg = cfg["icon"]
        icon_img = tinted_icon(cfg["tile"])
        draw_icon(canvas, icon_img, icon_cfg["size"], icon_cfg["top"],
                  icon_cfg.get("shadow"), icon_cfg.get("glow"))

        draw = ImageDraw.Draw(canvas, "RGBA")
        word = cfg["word"]
        font = load_font(word["font"], int(word["size"] * S), word["axes"])
        word_width = draw_tracked(draw, "RUSTLUA", font,
                                  int(word["baseline"] * S),
                                  word["color"] + (255,),
                                  word["tracking"] * word["size"] * S,
                                  (640 + word.get("offset_x", 0)) * S)

        rule = cfg["rule"]
        gap = rule.get("gap", 0)
        if gap:
            seg = (rule["width"] - gap) / 2
            for x0, x1 in ((-rule["width"] / 2, -rule["width"] / 2 + seg),
                           (rule["width"] / 2 - seg, rule["width"] / 2)):
                draw.rectangle([
                    (640 + x0) * S,
                    (rule["y"] - rule["thickness"] / 2) * S,
                    (640 + x1) * S,
                    (rule["y"] + rule["thickness"] / 2) * S,
                ], fill=rule["color"] + (255,))
        else:
            draw.rectangle([
                (640 - rule["width"] / 2) * S,
                (rule["y"] - rule["thickness"] / 2) * S,
                (640 + rule["width"] / 2) * S,
                (rule["y"] + rule["thickness"] / 2) * S,
            ], fill=rule["color"] + (255,))

        if "diamond" in cfg:
            dm = cfg["diamond"]
            r = dm["r"] * S
            draw.polygon([
                (dm["x"] * S, (dm["y"] - dm["r"]) * S),
                ((dm["x"] + dm["r"]) * S, dm["y"] * S),
                (dm["x"] * S, (dm["y"] + dm["r"]) * S),
                ((dm["x"] - dm["r"]) * S, dm["y"] * S),
            ], fill=dm["color"] + (255,))

        sub = cfg["sub"]
        sub_font = load_font(sub["font"], int(sub["size"] * S), sub["axes"])
        sub_width = draw_tracked(draw, "GAME ENGINE", sub_font,
                                 int(sub["baseline"] * S),
                                 sub["color"] + (255,),
                                 sub["tracking"] * sub["size"] * S,
                                 640 * S)

        print(f"{name}: word {word_width / S:.1f}px, sub {sub_width / S:.1f}px")
        finish(canvas, name)

        summary[name] = {
            "background": "#%02X%02X%02X -> #%02X%02X%02X" % (
                bg_cfg["center"] + bg_cfg["edge"]),
            "icon_tile": cfg["tile"]["top"] + " -> " + cfg["tile"]["bottom"],
            "icon_rim": cfg["tile"]["rim"],
            "display_type": word["font"].replace(".ttf", ""),
            "wordmark": "#%02X%02X%02X" % word["color"],
            "accent": "#%02X%02X%02X" % rule["color"],
            "subtitle": "#%02X%02X%02X" % sub["color"],
        }

    with open(os.path.join(ROOT, "palettes.json"), "w", encoding="utf-8") as fh:
        json.dump(summary, fh, ensure_ascii=False, indent=2)
    print("done")


if __name__ == "__main__":
    main()
