use rustlua_render::font::FontAtlas;
use std::{collections::HashSet, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let font = manifest
        .join("..")
        .join("editor")
        .join("fonts")
        .join("NotoSansSC-VF.ttf");
    let mut atlas = FontAtlas::load(&fs::read(font)?)?;
    let text = "RustLua 字体 64 · 游戏引擎";
    let mut seen = HashSet::new();
    let unique: Vec<char> = text
        .chars()
        .filter(|ch| !ch.is_whitespace() && seen.insert(*ch))
        .collect();
    let warmed = atlas.prewarm(unique.iter().copied());
    let output = manifest
        .join("..")
        .join("..")
        .join("..")
        .join("artifacts")
        .join(format!("font-atlas-{}.png", atlas.raster_scale() as u32));
    fs::create_dir_all(output.parent().expect("artifact parent"))?;
    image::save_buffer(
        &output,
        atlas.pixels(),
        atlas.width(),
        atlas.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    println!(
        "font_scale_probe scale={} atlas={}x{} glyphs={} output={}",
        atlas.raster_scale(),
        atlas.width(),
        atlas.height(),
        warmed,
        output.display()
    );
    Ok(())
}
