//! 透明区 RGB 清理（G07）。
//!
//! 线性过滤采样透明像素时，若其 RGB 残留底色（美术导出常见瑕疵），底色会以
//! `(1 - a)` 权重渗进不透明边缘，形成可见色框。直通 alpha 混合下这些像素的
//! RGB 对最终画面没有贡献，所以在进入 GPU 之前把它们的 RGB 清零：
//! 零每帧成本、不改 alpha、不改可见半透明像素，所有工程一致受益。
//!
//! 导入期（PNG 缓存产物、图集页）与运行期加载兜底共用本函数，避免两处阈值漂移。

/// 判定「透明区」的 alpha 上界（不含）：`alpha < 8` 的像素 RGB 清零。
///
/// 覆盖全透明（0）与近透明的脏边（1..=7）；alpha >= 8 的像素保留原色，
/// 避免削弱可见的半透明边缘。
pub const TRANSPARENT_ALPHA_THRESHOLD: u8 = 8;

/// 原地清理 RGBA8 像素中透明/近透明区域的 RGB，返回被清理的像素数。
///
/// `pixels` 应为长度等于 `4 * width * height` 的 RGBA8 字节流；尾部不足 4 字节
/// 的残片被忽略，不会越界或 panic。
pub fn clear_transparent_rgb(pixels: &mut [u8]) -> usize {
    let mut cleared = 0;
    for rgba in pixels.chunks_exact_mut(4) {
        if rgba[3] < TRANSPARENT_ALPHA_THRESHOLD && (rgba[0] != 0 || rgba[1] != 0 || rgba[2] != 0) {
            rgba[0] = 0;
            rgba[1] = 0;
            rgba[2] = 0;
            cleared += 1;
        }
    }
    cleared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_only_transparent_and_near_transparent_rgb() {
        let mut pixels = vec![
            255, 128, 0, 0, // alpha=0：脏橙色底色 → 清零
            255, 128, 0, 7, // alpha=7：近透明脏边 → 清零
            255, 128, 0, 8, // alpha=8：阈值边界 → 保留
            255, 128, 0, 128, // 半透明 → 保留
            255, 128, 0, 255, // 不透明 → 保留
            0, 0, 0, 0, // 已干净 → 不计入清理数
        ];
        assert_eq!(clear_transparent_rgb(&mut pixels), 2);
        assert_eq!(
            pixels,
            vec![
                0, 0, 0, 0, //
                0, 0, 0, 7, //
                255, 128, 0, 8, //
                255, 128, 0, 128, //
                255, 128, 0, 255, //
                0, 0, 0, 0, //
            ]
        );
    }

    #[test]
    fn handles_empty_and_trailing_partial_bytes() {
        let mut empty: [u8; 0] = [];
        assert_eq!(clear_transparent_rgb(&mut empty), 0);
        let mut partial = [255, 128, 0, 0, 7, 7];
        assert_eq!(clear_transparent_rgb(&mut partial), 1);
        assert_eq!(partial, [0, 0, 0, 0, 7, 7]);
    }
}
