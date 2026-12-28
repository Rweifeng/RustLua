//! G07：透明区 RGB 清理的导入期像素 golden。
//!
//! 构造一张「透明区残留橙色底色」的 PNG，验证：
//! 1. `TextureImporter::produce` 的缓存产物透明像素 RGB=0；
//! 2. `atlas_pack::compose_page_rgba` 合成的 `.rltex`/`.png` 页透明像素 RGB=0；
//! 3. 模拟线性过滤放大时不再出现橙色色框（无 GPU 依赖的确定性 CPU 版本）。

use std::collections::BTreeMap;
use std::path::Path;

use image::{ExtendedColorType, ImageEncoder};
use rustlua_assets::atlas_format::AtlasRect;
use rustlua_assets::importer::{Importer, ImporterRegistry};
use rustlua_assets::resource_db::AssetId;
use rustlua_assets::resource_kind::ResourceKind;
use rustlua_assets_import::atlas_pack::{PackSource, PackedPage, compose_page_rgba};
use rustlua_assets_import::core_importers;

/// 2×2：左列不透明绿，右列全透明橙（脏底色）。
/// 半透明像素的保留由下面两条逐字节断言单独验证，避免它混入线性过滤 golden。
const DIRTY_RGBA: [u8; 16] = [
    0, 180, 0, 255, //
    255, 128, 0, 0, //
    0, 180, 0, 255, //
    255, 128, 0, 0, //
];

const EXPECTED_CLEAN_RGBA: [u8; 16] = [
    0, 180, 0, 255, //
    0, 0, 0, 0, //
    0, 180, 0, 255, //
    0, 0, 0, 0, //
];

fn dirty_png() -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&DIRTY_RGBA, 2, 2, ExtendedColorType::Rgba8)
        .expect("encode dirty png");
    out
}

fn decode_rgba(bytes: &[u8]) -> Vec<u8> {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("decode png")
        .to_rgba8()
        .into_raw()
}

fn texture_importer() -> &'static dyn Importer {
    let registry = ImporterRegistry::from_importers(&core_importers());
    registry
        .get(ResourceKind::Texture)
        .expect("Texture importer must exist")
}

#[test]
fn texture_importer_produce_clears_transparent_rgb_and_keeps_alpha() {
    let importer = texture_importer();
    assert_eq!(importer.version(), "texture-2", "bump 以强制旧缓存重导");

    let produced = importer
        .produce(&dirty_png(), AssetId::from_seed("g07-dirty"), "h1")
        .expect("produce");
    assert_eq!(produced.len(), 1);
    assert_eq!(
        decode_rgba(&produced[0].bytes),
        EXPECTED_CLEAN_RGBA,
        "缓存产物透明像素 RGB 必须为 0，不透明像素不变"
    );
    // 半透明像素（alpha=128）必须保留原色，不能被误清。
    let mut semitransparent = DIRTY_RGBA;
    semitransparent[12..16].copy_from_slice(&[255, 128, 0, 128]);
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&semitransparent, 2, 2, ExtendedColorType::Rgba8)
        .unwrap();
    let produced = importer
        .produce(&png, AssetId::from_seed("g07-semi"), "h3")
        .expect("produce semi");
    let mut expected_semi = EXPECTED_CLEAN_RGBA;
    expected_semi[12..16].copy_from_slice(&[255, 128, 0, 128]);
    assert_eq!(decode_rgba(&produced[0].bytes), expected_semi);

    let jpeg_magic = b"\xff\xd8\xff\xe0no-alpha";
    let copied = importer
        .produce(jpeg_magic, AssetId::from_seed("g07-jpeg"), "h2")
        .expect("produce jpeg");
    assert_eq!(copied[0].bytes, jpeg_magic, "无 alpha 格式原样复制");
}

#[test]
fn atlas_page_compose_clears_transparent_rgb_for_both_png_and_rltex() {
    let root = std::env::temp_dir().join(format!("rustlua-g07-atlas-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("dirty.png");
    std::fs::write(&source, dirty_png()).unwrap();

    let rect = AtlasRect {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let page = PackedPage {
        width: 2,
        height: 2,
        regions: BTreeMap::from([("dirty".to_owned(), rect)]),
        placements: vec![("dirty".to_owned(), rect)],
    };
    let sources = vec![PackSource {
        name: "dirty".to_owned(),
        path: source.clone(),
    }];
    // encode_page_rltex / encode_page_png / render_page_rgba 都走 compose_page_rgba，
    // 所以这里断言的就是两条图集输出的唯一像素来源。
    assert_eq!(
        compose_page_rgba(&page, &sources).unwrap(),
        EXPECTED_CLEAN_RGBA
    );
    let _ = std::fs::remove_dir_all(Path::new(&root));
}

/// 把 2×2 RGBA8 按双线性过滤放大到 4×4，取中心点落在黑底上的直通混合结果。
fn bilinear_center_on_black(rgba: &[u8; 16]) -> [u8; 3] {
    let mut sum = [0.0_f32; 4];
    for texel in rgba.chunks_exact(4) {
        for channel in 0..4 {
            sum[channel] += f32::from(texel[channel]) * 0.25;
        }
    }
    let alpha = sum[3] / 255.0;
    [
        (sum[0] * alpha).round() as u8,
        (sum[1] * alpha).round() as u8,
        (sum[2] * alpha).round() as u8,
    ]
}

#[test]
fn bilinear_filter_golden_has_no_orange_fringe() {
    let before = bilinear_center_on_black(&DIRTY_RGBA);
    let after = bilinear_center_on_black(&EXPECTED_CLEAN_RGBA);
    assert_eq!(before, [64, 77, 0], "清理前橙色底色渗进过滤中心");
    assert_eq!(after, [0, 45, 0], "清理后只剩绿色边缘、无红色/橙色残留");
}
