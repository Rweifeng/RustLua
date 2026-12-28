//! PNG decoding and CPU-side texture asset representation for M3-02.

use std::path::Path;

/// The color interpretation to use when creating the GPU texture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureColorSpace {
    /// Color data such as sprites, UI, and base color textures.
    Srgb,
    /// Data textures such as normal maps, masks, and material channels.
    Linear,
}

/// A decoded RGBA8 texture ready for GPU upload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextureAsset {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    color_space: TextureColorSpace,
}

impl TextureAsset {
    /// Decodes a PNG file as RGBA8.
    pub fn load_png(
        path: impl AsRef<Path>,
        color_space: TextureColorSpace,
    ) -> Result<Self, TextureError> {
        let path = path.as_ref();
        // 经 `vfs` 取字节（**不是** `std::fs::read`）：wasm 上没有文件系统，裸读恒
        // `ENOSYS`——第 45 轮在 jhyt webgl 产物上实测：场景切换后按需加载的 34 张贴图
        // 全部落到 `could not read PNG …: operation not supported on this platform`
        // 并回退成内建白贴图，玩法画面成了一张白屏。桌面无 provider 时 `vfs::read`
        // 就是 `fs::read`，行为不变；解码那一步（`pack::decode` → `from_png_bytes`）不动。
        let bytes = rustlua_infra::vfs::read(path).map_err(|reason| TextureError::Read {
            path: path.display().to_string(),
            reason: reason.to_string(),
        })?;
        let bytes = rustlua_infra::pack::decode(&bytes).map_err(|reason| TextureError::Read {
            path: path.display().to_string(),
            reason,
        })?;
        // `.rltex`（图集页/大纹理的发布形态，`docs/67` §6.3）：裸像素 + 容器压缩，
        // 不走 PNG 解码器。分支放在这里而不是另开一个加载函数，是为了让**所有**贴图
        // 读取点（含图集页、Lua `sprite.set`）自动支持，不需要各自记得换函数。
        if rustlua_assets::rltex::is_rltex(&bytes) {
            return Self::from_rltex_bytes(&bytes, color_space).map_err(|error| {
                TextureError::Decode {
                    path: path.display().to_string(),
                    reason: error.to_string(),
                }
            });
        }
        Self::from_png_bytes(&bytes, color_space).map_err(|error| TextureError::Decode {
            path: path.display().to_string(),
            reason: error.to_string(),
        })
    }

    /// 解 `.rltex`（裸 RGBA8）为纹理。
    ///
    /// 收益不只是少一层 PNG：wasm 上省掉 unfilter 与解码器分派，且页的落盘字节由容器块
    /// 压缩负责（同一张页实测 153,012 B → 14,711 B）。
    pub fn from_rltex_bytes(
        bytes: &[u8],
        color_space: TextureColorSpace,
    ) -> Result<Self, TextureError> {
        let image = rustlua_assets::rltex::decode(bytes).map_err(|error| TextureError::Decode {
            path: "<rtex>".to_owned(),
            reason: error.to_string(),
        })?;
        Self::from_rgba8(image.width, image.height, image.pixels, color_space)
    }

    /// Decodes PNG bytes as RGBA8.
    pub fn from_png_bytes(
        bytes: &[u8],
        color_space: TextureColorSpace,
    ) -> Result<Self, TextureError> {
        if bytes.is_empty() {
            return Err(TextureError::EmptyInput);
        }
        let image = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| TextureError::Decode {
                path: "<memory>".to_owned(),
                reason: error.to_string(),
            })?
            .decode()
            .map_err(|error| TextureError::Decode {
                path: "<memory>".to_owned(),
                reason: error.to_string(),
            })?
            .into_rgba8();
        let (width, height) = image.dimensions();
        let pixels = image.into_raw();
        let expected = width
            .checked_mul(height)
            .and_then(|value| value.checked_mul(4))
            .ok_or(TextureError::TooLarge { width, height })? as usize;
        if pixels.len() != expected {
            return Err(TextureError::InvalidDecodedSize {
                width,
                height,
                actual: pixels.len(),
                expected,
            });
        }
        Self::from_rgba8(width, height, pixels, color_space)
    }

    /// Creates an RGBA8 texture asset from already-decoded pixels.
    pub fn from_rgba8(
        width: u32,
        height: u32,
        mut pixels: Vec<u8>,
        color_space: TextureColorSpace,
    ) -> Result<Self, TextureError> {
        let expected = width
            .checked_mul(height)
            .and_then(|value| value.checked_mul(4))
            .ok_or(TextureError::TooLarge { width, height })? as usize;
        if width == 0 || height == 0 || pixels.len() != expected {
            return Err(TextureError::InvalidRgba8Size {
                width,
                height,
                actual: pixels.len(),
                expected,
            });
        }
        // G07：所有纹理构造入口（PNG / .rltex / 内存 RGBA8）共用同一份透明区清理，
        // 覆盖打包进容器的源 PNG 与编辑器内直接加载，零每帧成本。
        rustlua_assets::alpha::clear_transparent_rgb(&mut pixels);
        Ok(Self {
            width,
            height,
            pixels,
            color_space,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    #[must_use]
    pub const fn color_space(&self) -> TextureColorSpace {
        self.color_space
    }

    #[must_use]
    pub const fn bytes_per_row(&self) -> u32 {
        self.width * 4
    }
}

/// 把 RGBA8 像素写成 PNG 文件。
///
/// 解码侧一直有入口（[`TextureAsset::from_png_bytes`]），编码侧此前没有——于是"真实窗口截图"
/// 只能留在内存里，而**证据不能归档就等于没有证据**（docs/55 阶段 0 要求 Windows
/// 100/150/200% DPI 截图归档）。这里复用引擎已经依赖的 `image` crate，不引入新依赖。
pub fn save_png_rgba8(
    path: impl AsRef<Path>,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), TextureError> {
    let path = path.as_ref();
    let expected = width
        .checked_mul(height)
        .and_then(|value| value.checked_mul(4))
        .ok_or(TextureError::TooLarge { width, height })? as usize;
    if width == 0 || height == 0 || pixels.len() != expected {
        return Err(TextureError::InvalidRgba8Size {
            width,
            height,
            actual: pixels.len(),
            expected,
        });
    }
    let image = image::RgbaImage::from_raw(width, height, pixels.to_vec()).ok_or(
        TextureError::InvalidRgba8Size {
            width,
            height,
            actual: pixels.len(),
            expected,
        },
    )?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|reason| TextureError::Write {
            path: path.display().to_string(),
            reason: reason.to_string(),
        })?;
    }
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|reason| TextureError::Write {
            path: path.display().to_string(),
            reason: reason.to_string(),
        })?;
    Ok(())
}

/// Builds an RGBA8 mip chain by repeated 2x2 box filtering.
///
/// Returns the base level first, then each half-size level until 1x1. Odd and
/// non-square sizes are handled by averaging the pixels that actually exist, so
/// the chain never indexes outside the source. The filter runs on stored bytes
/// (sRGB for colour textures), matching what the GPU sampler would have done at
/// generation time; the result is deterministic and platform independent.
///
/// Used by the generated terrain detail atlas, whose far-field mips are what
/// keep the god view from shimmering. Empty or zero-sized input yields an empty
/// chain rather than panicking.
#[must_use]
pub fn mip_chain_rgba8(rgba: &[u8], width: u32, height: u32) -> Vec<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return Vec::new();
    }
    let mut levels = Vec::new();
    let mut current_width = width;
    let mut current_height = height;
    let mut current: Vec<u8> = rgba[..(width as usize) * (height as usize) * 4].to_vec();
    levels.push((current_width, current_height, current.clone()));
    while current_width > 1 || current_height > 1 {
        let next_width = (current_width / 2).max(1);
        let next_height = (current_height / 2).max(1);
        let mut next = vec![0u8; (next_width as usize) * (next_height as usize) * 4];
        for y in 0..next_height {
            for x in 0..next_width {
                let src_x = x * 2;
                let src_y = y * 2;
                let src_x_end = (src_x + 2).min(current_width);
                let src_y_end = (src_y + 2).min(current_height);
                let mut sum = [0u32; 4];
                let mut count = 0u32;
                for sy in src_y..src_y_end {
                    for sx in src_x..src_x_end {
                        let index = ((sy * current_width + sx) * 4) as usize;
                        for channel in 0..4 {
                            sum[channel] += u32::from(current[index + channel]);
                        }
                        count += 1;
                    }
                }
                let index = ((y * next_width + x) * 4) as usize;
                for channel in 0..4 {
                    next[index + channel] = ((sum[channel] + count / 2) / count) as u8;
                }
            }
        }
        current_width = next_width;
        current_height = next_height;
        current = next.clone();
        levels.push((current_width, current_height, next));
    }
    levels
}

/// Errors returned by PNG decoding and texture data validation.
///
/// 文本字段统一命名为 `reason`（而不是 `source`）：thiserror 会把名为 `source` 的字段
/// 视为错误源并要求它实现 `std::error::Error`，而这里携带的是已格式化的文本。
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TextureError {
    #[error("texture input is empty")]
    EmptyInput,
    #[error("could not read PNG {path}: {reason}")]
    Read { path: String, reason: String },
    #[error("could not write PNG {path}: {reason}")]
    Write { path: String, reason: String },
    #[error("could not decode PNG {path}: {reason}")]
    Decode { path: String, reason: String },
    #[error("texture dimensions overflow RGBA8 size: {width}x{height}")]
    TooLarge { width: u32, height: u32 },
    #[error(
        "decoded PNG size mismatch for {width}x{height}: got {actual} bytes, expected {expected}"
    )]
    InvalidDecodedSize {
        width: u32,
        height: u32,
        actual: usize,
        expected: usize,
    },
    #[error("invalid RGBA8 size for {width}x{height}: got {actual} bytes, expected {expected}")]
    InvalidRgba8Size {
        width: u32,
        height: u32,
        actual: usize,
        expected: usize,
    },
}

#[cfg(test)]
mod tests {
    use image::ImageEncoder;

    use super::{TextureAsset, TextureColorSpace, TextureError, mip_chain_rgba8, save_png_rgba8};

    #[test]
    fn saved_png_round_trips_through_the_loader() {
        // docs/55 阶段 0：截图归档要能"写出去再读回来"，否则归档的文件无法被证据脚本校验。
        let root = std::env::temp_dir().join(format!(
            "rustlua-texture-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        let path = root.join("nested/evidence.png");
        let pixels: Vec<u8> = (0..(4 * 3 * 4))
            .map(|index| (index * 7 % 251) as u8)
            .collect();
        save_png_rgba8(&path, 4, 3, &pixels).expect("保存 PNG 必须成功（含自动建目录）");
        let loaded = TextureAsset::load_png(&path, TextureColorSpace::Srgb).expect("回读");
        assert_eq!(loaded.width(), 4);
        assert_eq!(loaded.height(), 3);
        assert_eq!(loaded.pixels(), pixels.as_slice());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_rejects_wrong_pixel_count_before_touching_the_disk() {
        let path = std::env::temp_dir().join("rustlua-texture-save-invalid/must-not-exist.png");
        let error = save_png_rgba8(&path, 2, 2, &[0, 0, 0]).unwrap_err();
        assert!(matches!(error, TextureError::InvalidRgba8Size { .. }));
        assert!(!path.exists(), "尺寸不合法时不得留下半截文件");
    }

    fn red_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0])))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn decodes_png_to_rgba8_and_preserves_color_space() {
        let red_png = red_png();
        let texture = TextureAsset::from_png_bytes(&red_png, TextureColorSpace::Srgb).unwrap();
        assert_eq!(texture.width(), 1);
        assert_eq!(texture.height(), 1);
        assert_eq!(texture.pixels(), &[255, 0, 0, 255]);
        assert_eq!(texture.bytes_per_row(), 4);
        assert_eq!(texture.color_space(), TextureColorSpace::Srgb);
    }

    #[test]
    fn clears_transparent_rgb_on_png_and_rltex_decode() {
        let dirty = [
            0u8, 180, 0, 255, //
            255, 128, 0, 0, //
            0, 180, 0, 255, //
            255, 128, 0, 128, //
        ];
        let expected = [
            0u8, 180, 0, 255, //
            0, 0, 0, 0, //
            0, 180, 0, 255, //
            255, 128, 0, 128, // 半透明像素保留原色
        ];
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&dirty, 2, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        let from_png = TextureAsset::from_png_bytes(&png, TextureColorSpace::Srgb).unwrap();
        assert_eq!(from_png.pixels(), expected.as_slice());

        let rltex = rustlua_assets::rltex::encode(2, 2, &dirty).unwrap();
        let from_rltex = TextureAsset::from_rltex_bytes(&rltex, TextureColorSpace::Srgb).unwrap();
        assert_eq!(from_rltex.pixels(), expected.as_slice());

        let from_raw =
            TextureAsset::from_rgba8(2, 2, dirty.to_vec(), TextureColorSpace::Linear).unwrap();
        assert_eq!(from_raw.pixels(), expected.as_slice());
    }

    #[test]
    fn rejects_empty_and_invalid_png_input() {
        assert_eq!(
            TextureAsset::from_png_bytes(&[], TextureColorSpace::Srgb),
            Err(TextureError::EmptyInput)
        );
        assert!(matches!(
            TextureAsset::from_png_bytes(b"not png", TextureColorSpace::Linear),
            Err(TextureError::Decode { .. })
        ));
    }

    #[test]
    fn validates_raw_rgba8_dimensions() {
        assert!(TextureAsset::from_rgba8(2, 1, vec![0; 4], TextureColorSpace::Linear).is_err());
        let texture =
            TextureAsset::from_rgba8(2, 1, vec![0; 8], TextureColorSpace::Linear).unwrap();
        assert_eq!(texture.color_space(), TextureColorSpace::Linear);
    }

    /// The generated terrain detail atlas is uploaded with a mip chain so the
    /// far field in the god view does not shimmer. The chain is a plain box
    /// filter in the texture's stored (sRGB) encoding, includes the base level,
    /// and always terminates at 1x1 even for non-square/odd sizes.
    #[test]
    fn mip_chain_halves_until_one_pixel() {
        let mut rgba = Vec::new();
        for y in 0..4u32 {
            for x in 0..4u32 {
                let value = if (x + y) % 2 == 0 { 0 } else { 255 };
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let levels = mip_chain_rgba8(&rgba, 4, 4);
        let dims: Vec<(u32, u32)> = levels.iter().map(|(w, h, _)| (*w, *h)).collect();
        assert_eq!(dims, vec![(4, 4), (2, 2), (1, 1)]);
        // A 2x2 box of black/white averages to the midpoint at 2x2 and 1x1.
        let level1 = &levels[1].2;
        assert_eq!(level1.len(), 2 * 2 * 4);
        assert!(
            level1
                .iter()
                .step_by(4)
                .all(|value| (*value as i32 - 128).abs() <= 1)
        );
        assert_eq!(&levels[2].2[..], &[128, 128, 128, 255][..]);
    }

    #[test]
    fn mip_chain_handles_odd_and_non_square_sizes() {
        let rgba = vec![7u8; 3 * 5 * 4];
        let levels = mip_chain_rgba8(&rgba, 3, 5);
        assert_eq!(
            levels.iter().map(|(w, h, _)| (*w, *h)).collect::<Vec<_>>(),
            vec![(3, 5), (1, 2), (1, 1)]
        );
        for (width, height, pixels) in &levels {
            assert_eq!(pixels.len() as u32, width * height * 4);
            assert!(pixels.iter().step_by(4).all(|value| *value == 7));
        }
        assert!(mip_chain_rgba8(&[], 0, 0).is_empty());
    }
}
