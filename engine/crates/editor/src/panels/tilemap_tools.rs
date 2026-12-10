//! Tilemap 生产工具的纯逻辑：矩形/连通区域填充与区域复制/粘贴。
//!
//! 本模块**不依赖 egui**，只负责矩形归一化、越界裁剪与数据生成，便于单元
//! 测试；真正的写回由 `scene_view` 走 `CommandHistory`（一次操作 = 单条 Undo）。
//!
//! 坐标约定与 `Tilemap`/农田一致：0-index、`y` 朝上（row 0 在地图最底），
//! 索引 = `y * width + x`。

use rustlua_ecs::tilemap::Tilemap;

/// 归一化的格矩形（**含**边界；`min <= max` 恒成立）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellRect {
    pub min_x: usize,
    pub min_y: usize,
    pub max_x: usize,
    pub max_y: usize,
}

impl CellRect {
    /// 由任意两个角点构造（顺序无关：反向拖拽得到同一矩形）。
    pub(crate) fn normalize(a: (usize, usize), b: (usize, usize)) -> Self {
        Self {
            min_x: a.0.min(b.0),
            min_y: a.1.min(b.1),
            max_x: a.0.max(b.0),
            max_y: a.1.max(b.1),
        }
    }

    pub(crate) fn width(self) -> usize {
        self.max_x - self.min_x + 1
    }

    pub(crate) fn height(self) -> usize {
        self.max_y - self.min_y + 1
    }

    pub(crate) fn cell_count(self) -> usize {
        self.width() * self.height()
    }

    /// 裁剪到 `width × height` 的网格；完全越界时返回 `None`。
    pub(crate) fn clipped(self, width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 || self.min_x >= width || self.min_y >= height {
            return None;
        }
        Some(Self {
            min_x: self.min_x,
            min_y: self.min_y,
            max_x: self.max_x.min(width - 1),
            max_y: self.max_y.min(height - 1),
        })
    }
}

/// 一次矩形填充的写入目标：`None` 表示不改该项。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TileFill {
    /// 写入的 tile 值（`0` = 空；画笔值必须先过 [`clamp_brush`]）。
    pub value: Option<u8>,
    /// 写入的 solid 位。
    pub solid: Option<bool>,
}

/// 画笔值的上界由**地图的图集布局**决定（M72-01/02）：
///
/// * 直接寻址（没开 autotile、`variant_count == 1`）→ 格子里存的就是图集条目号，
///   上界 = `atlas_cols × atlas_rows`；
/// * 逻辑瓦模式（开了 autotile 或变体）→ 格子里存的是「逻辑瓦 id」（草/土/石…），
///   上界 = `tile_kinds`。
///
/// 旧实现把上界写死成 `6`，那是 `TILE_PALETTE` 充当列数真源时代的产物；现在它是
/// 「美术只能刷前 6 列第一行」的隐性牢笼，而且**会把 autotile 的 kind id 悄悄截掉**
/// （刷第 7 号逻辑瓦变成 6 号 = 错误的地形）。
#[must_use]
pub(crate) fn max_brush(tilemap: &Tilemap) -> u8 {
    tilemap.max_tile_id().min(u8::MAX as usize) as u8
}

/// 把画笔值收敛到当前布局允许的范围。
#[must_use]
pub(crate) fn clamp_brush(tilemap: &Tilemap, value: u8) -> u8 {
    value.min(max_brush(tilemap))
}

/// 矩形填充：把裁剪后的矩形内所有格写成目标值。
///
/// 返回是否产生**净改动**（`false` = 越界/空矩形/全部已是目标值），调用方据此
/// 决定是否提交历史（避免空 Undo）。
pub(crate) fn fill_rect(tilemap: &mut Tilemap, rect: CellRect, fill: TileFill) -> bool {
    let Some(rect) = rect.clipped(tilemap.width, tilemap.height) else {
        return false;
    };
    let mut changed = false;
    for y in rect.min_y..=rect.max_y {
        for x in rect.min_x..=rect.max_x {
            changed |= apply_fill_at(tilemap, x, y, fill);
        }
    }
    changed
}

/// 按四邻接规则填充与起点同值的连通区域。
///
/// 视觉层与碰撞层可以独立填充：`fill.value` / `fill.solid` 为 `None` 的通道既不参与
/// 连通性判定，也不被写入。这样在「画碰撞层」模式下，材质变化不会把一个连续的
/// 碰撞区域切碎；反过来，视觉桶填充也不会受碰撞位影响。
pub(crate) fn fill_connected(
    tilemap: &mut Tilemap,
    origin: (usize, usize),
    fill: TileFill,
) -> usize {
    if origin.0 >= tilemap.width
        || origin.1 >= tilemap.height
        || (fill.value.is_none() && fill.solid.is_none())
    {
        return 0;
    }

    let origin_index = origin.1 * tilemap.width + origin.0;
    let source_value = fill.value.map(|_| tilemap.tiles[origin_index]);
    let source_solid = fill.solid.map(|_| tilemap.solid[origin_index]);
    if source_value == fill.value && source_solid == fill.solid {
        return 0;
    }

    let mut stack = vec![origin];
    let mut visited = vec![false; tilemap.width * tilemap.height];
    let mut changed = 0;
    while let Some((x, y)) = stack.pop() {
        let index = y * tilemap.width + x;
        if visited[index] {
            continue;
        }
        visited[index] = true;
        if source_value.is_some_and(|value| tilemap.tiles[index] != value)
            || source_solid.is_some_and(|solid| tilemap.solid[index] != solid)
        {
            continue;
        }

        if apply_fill_at(tilemap, x, y, fill) {
            changed += 1;
        }
        if x > 0 {
            stack.push((x - 1, y));
        }
        if x + 1 < tilemap.width {
            stack.push((x + 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if y + 1 < tilemap.height {
            stack.push((x, y + 1));
        }
    }
    changed
}

fn apply_fill_at(tilemap: &mut Tilemap, x: usize, y: usize, fill: TileFill) -> bool {
    let index = y * tilemap.width + x;
    let mut changed = false;
    if let Some(value) = fill.value
        && tilemap.tiles[index] != value
    {
        tilemap.tiles[index] = value;
        changed = true;
    }
    if let Some(solid) = fill.solid
        && tilemap.solid[index] != solid
    {
        tilemap.solid[index] = solid;
        changed = true;
    }
    changed
}

/// 复制出的区域内容（行优先，索引 = `y * width + x`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TileRegion {
    pub width: usize,
    pub height: usize,
    pub tiles: Vec<u8>,
    pub solid: Vec<bool>,
}

impl TileRegion {
    pub(crate) fn label(&self) -> String {
        format!("{}×{}", self.width, self.height)
    }
}

/// 复制矩形内的 tile 值与 solid 位（矩形按网格裁剪）。空矩形返回 `None`。
pub(crate) fn copy_region(tilemap: &Tilemap, rect: CellRect) -> Option<TileRegion> {
    let rect = rect.clipped(tilemap.width, tilemap.height)?;
    let width = rect.width();
    let height = rect.height();
    let mut tiles = Vec::with_capacity(width * height);
    let mut solid = Vec::with_capacity(width * height);
    for y in rect.min_y..=rect.max_y {
        for x in rect.min_x..=rect.max_x {
            let index = y * tilemap.width + x;
            tiles.push(tilemap.tiles[index]);
            solid.push(tilemap.solid[index]);
        }
    }
    Some(TileRegion {
        width,
        height,
        tiles,
        solid,
    })
}

/// 从 Tileset 网格选区提取图章。alpha 是 tileset 每个像素的不透明度。
pub(crate) fn tileset_region_with_alpha(
    atlas_cols: usize,
    atlas_rows: usize,
    rect: CellRect,
    alpha: &[u8],
    pixel_width: usize,
    pixel_height: usize,
) -> Option<TileRegion> {
    if pixel_width == 0
        || pixel_height == 0
        || alpha.len() != pixel_width.checked_mul(pixel_height)?
    {
        return None;
    }
    let mut region = tileset_stamp_region(atlas_cols, atlas_rows, rect)?;
    let clipped = rect.clipped(atlas_cols, atlas_rows)?;
    let cell_width = pixel_width as f32 / atlas_cols as f32;
    let cell_height = pixel_height as f32 / atlas_rows as f32;
    for y in 0..region.height {
        for x in 0..region.width {
            let atlas_col = clipped.min_x + x;
            let atlas_row = clipped.max_y - y;
            let left = (atlas_col as f32 * cell_width).floor() as usize;
            let right = (((atlas_col + 1) as f32 * cell_width).ceil() as usize).min(pixel_width);
            let top = (atlas_row as f32 * cell_height).floor() as usize;
            let bottom = (((atlas_row + 1) as f32 * cell_height).ceil() as usize).min(pixel_height);
            let mut alpha_sum = 0_u64;
            let mut samples = 0_u64;
            for py in top..bottom {
                for px in left..right {
                    alpha_sum += u64::from(alpha[py * pixel_width + px]);
                    samples += 1;
                }
            }
            if samples > 0 && alpha_sum == 0 {
                region.tiles[y * region.width + x] = 0;
            }
        }
    }
    Some(region)
}

/// 计算图章从 `origin` 开始实际能落入地图的格数。
///
/// Scene View 的悬停预览用这条语义显示裁剪后的覆盖范围；粘贴仍以自身循环为权威写入路径。
#[must_use]
pub(crate) fn visible_stamp_cell_count(
    tilemap: &Tilemap,
    region: &TileRegion,
    origin: (usize, usize),
) -> usize {
    if origin.0 >= tilemap.width || origin.1 >= tilemap.height {
        return 0;
    }
    let width = region.width.min(tilemap.width - origin.0);
    let height = region.height.min(tilemap.height - origin.1);
    width * height
}

/// 从 Tileset 网格选区生成图章。Tileset 视觉行从上到下，而 Tilemap 的存储 y 从下到上，
/// 因此复制时反转行序，保证图章落在画布后的上下朝向与源 Tileset 一致。
pub(crate) fn tileset_stamp_region(
    atlas_cols: usize,
    atlas_rows: usize,
    rect: CellRect,
) -> Option<TileRegion> {
    let rect = rect.clipped(atlas_cols, atlas_rows)?;
    let width = rect.width();
    let height = rect.height();
    let mut tiles = Vec::with_capacity(width * height);
    for map_y in 0..height {
        let atlas_y = rect.max_y - map_y;
        for atlas_x in rect.min_x..=rect.max_x {
            let entry = atlas_y
                .checked_mul(atlas_cols)?
                .checked_add(atlas_x)?
                .checked_add(1)?;
            tiles.push(u8::try_from(entry).ok()?);
        }
    }
    Some(TileRegion {
        width,
        height,
        tiles,
        solid: vec![false; width * height],
    })
}

/// 粘贴区域：`origin` 为区域左上角（允许负值，越界部分按网格裁剪）。
///
/// 返回是否产生净改动（全部越界/内容相同 → `false`）。
pub(crate) fn paste_region(
    tilemap: &mut Tilemap,
    region: &TileRegion,
    origin_x: isize,
    origin_y: isize,
) -> bool {
    let mut changed = false;
    for y in 0..region.height {
        let Some(target_y) = offset_index(origin_y, y, tilemap.height) else {
            continue;
        };
        for x in 0..region.width {
            let Some(target_x) = offset_index(origin_x, x, tilemap.width) else {
                continue;
            };
            let source = y * region.width + x;
            let target = target_y * tilemap.width + target_x;
            if tilemap.tiles[target] != region.tiles[source] {
                tilemap.tiles[target] = region.tiles[source];
                changed = true;
            }
            if tilemap.solid[target] != region.solid[source] {
                tilemap.solid[target] = region.solid[source];
                changed = true;
            }
        }
    }
    changed
}

/// 区域坐标 + 偏移 → 网格内索引；越界返回 `None`。
fn offset_index(origin: isize, offset: usize, limit: usize) -> Option<usize> {
    let value = origin.checked_add(offset as isize)?;
    if value < 0 || value as usize >= limit {
        return None;
    }
    Some(value as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlua_ecs::transform::Vec2;

    fn map(width: usize, height: usize) -> Tilemap {
        Tilemap::new(Vec2::new(32.0, 32.0), width, height).expect("tilemap")
    }

    #[test]
    fn normalize_handles_reverse_drag_and_single_cell() {
        let forward = CellRect::normalize((1, 2), (4, 5));
        let reverse = CellRect::normalize((4, 5), (1, 2));
        assert_eq!(forward, reverse, "反向拖拽必须归一化到同一矩形");
        assert_eq!((forward.width(), forward.height()), (4, 4));
        assert_eq!(CellRect::normalize((3, 3), (3, 3)).cell_count(), 1);
        assert_eq!(CellRect::normalize((7, 7), (7, 7)).cell_count(), 1);
    }

    #[test]
    fn fill_rect_clips_out_of_bounds_and_reports_noop() {
        let mut tilemap = map(4, 3);
        // 矩形从 (2,1) 伸到 (9,9)：应裁剪到网格内 (2..3, 1..2)。
        let rect = CellRect::normalize((2, 1), (9, 9));
        assert!(fill_rect(
            &mut tilemap,
            rect,
            TileFill {
                value: Some(5),
                solid: Some(true),
            }
        ));
        let width = tilemap.width;
        let index = |x: usize, y: usize| y * width + x;
        assert_eq!(tilemap.tiles[index(2, 1)], 5);
        assert_eq!(tilemap.tiles[index(3, 2)], 5);
        assert!(tilemap.solid[index(3, 2)]);
        // 未覆盖的格子保持不变。
        assert_eq!(tilemap.tiles[0], 0);
        assert!(!tilemap.solid[0]);
        // 再次写入相同值 → 无净改动。
        assert!(!fill_rect(
            &mut tilemap,
            rect,
            TileFill {
                value: Some(5),
                solid: Some(true),
            }
        ));
        // 完全越界 → 无改动。
        assert!(!fill_rect(
            &mut tilemap,
            CellRect::normalize((8, 8), (9, 9)),
            TileFill {
                value: Some(1),
                solid: None,
            }
        ));
    }

    #[test]
    fn fill_rect_can_target_tiles_solid_or_both_and_erase() {
        let mut tilemap = map(2, 2);
        fill_rect(
            &mut tilemap,
            CellRect::normalize((0, 0), (1, 1)),
            TileFill {
                value: Some(3),
                solid: None,
            },
        );
        assert!(tilemap.tiles.iter().all(|value| *value == 3));
        assert!(
            tilemap.solid.iter().all(|value| !*value),
            "solid 位未被要求"
        );
        fill_rect(
            &mut tilemap,
            CellRect::normalize((0, 0), (1, 1)),
            TileFill {
                value: None,
                solid: Some(true),
            },
        );
        assert!(tilemap.solid.iter().all(|value| *value));
        // 擦除：tile 值 0 + solid false。
        fill_rect(
            &mut tilemap,
            CellRect::normalize((0, 0), (1, 1)),
            TileFill {
                value: Some(0),
                solid: Some(false),
            },
        );
        assert!(tilemap.tiles.iter().all(|value| *value == 0));
        assert!(tilemap.solid.iter().all(|value| !*value));
    }

    #[test]
    fn connected_fill_only_crosses_matching_four_neighbors() {
        let mut tilemap = map(5, 4);
        let width = tilemap.width;
        let index = |x: usize, y: usize| y * width + x;
        // 2x2 的 1 号岛与右侧单格岛被 2 号墙隔开；对角相邻不算连通。
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1), (3, 2)] {
            tilemap.tiles[index(x, y)] = 1;
        }
        tilemap.tiles[index(2, 0)] = 2;
        tilemap.tiles[index(2, 1)] = 2;
        assert_eq!(
            fill_connected(
                &mut tilemap,
                (0, 0),
                TileFill {
                    value: Some(7),
                    solid: None,
                },
            ),
            4
        );
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            assert_eq!(tilemap.tiles[index(x, y)], 7);
        }
        assert_eq!(tilemap.tiles[index(3, 2)], 1, "对角或隔墙区域不得被填充");
        assert_eq!(tilemap.tiles[index(2, 0)], 2);
        assert_eq!(
            fill_connected(
                &mut tilemap,
                (0, 0),
                TileFill {
                    value: Some(7),
                    solid: None,
                },
            ),
            0,
            "同值填充不得产生空 Undo"
        );
    }

    #[test]
    fn connected_fill_keeps_visual_and_collision_layers_independent() {
        let mut tilemap = map(3, 2);
        let width = tilemap.width;
        let index = |x: usize, y: usize| y * width + x;
        tilemap.tiles.fill(4);
        tilemap.solid[index(1, 0)] = true;
        tilemap.solid[index(1, 1)] = true;
        assert_eq!(
            fill_connected(
                &mut tilemap,
                (1, 0),
                TileFill {
                    value: None,
                    solid: Some(false),
                },
            ),
            2
        );
        assert!(tilemap.solid.iter().all(|solid| !solid));
        assert!(tilemap.tiles.iter().all(|tile| *tile == 4));
    }

    #[test]
    fn copy_region_reads_values_and_solid_bits() {
        let mut tilemap = map(4, 4);
        fill_rect(
            &mut tilemap,
            CellRect::normalize((1, 1), (2, 2)),
            TileFill {
                value: Some(4),
                solid: Some(true),
            },
        );
        let region = copy_region(&tilemap, CellRect::normalize((1, 1), (2, 2))).expect("region");
        assert_eq!((region.width, region.height), (2, 2));
        assert_eq!(region.label(), "2×2");
        assert!(region.tiles.iter().all(|value| *value == 4));
        assert!(region.solid.iter().all(|value| *value));
        // 越界复制按网格裁剪，完全越界返回 None。
        let clipped = copy_region(&tilemap, CellRect::normalize((3, 3), (9, 9))).expect("clipped");
        assert_eq!((clipped.width, clipped.height), (1, 1));
        assert!(copy_region(&tilemap, CellRect::normalize((8, 8), (9, 9))).is_none());
    }

    #[test]
    fn paste_region_clips_overflow_and_is_a_noop_when_identical() {
        let mut source = map(2, 2);
        fill_rect(
            &mut source,
            CellRect::normalize((0, 0), (1, 1)),
            TileFill {
                value: Some(6),
                solid: Some(true),
            },
        );
        let region = copy_region(&source, CellRect::normalize((0, 0), (1, 1))).expect("region");

        let mut target = map(4, 4);
        // 粘贴到 (3,3)：仅原区左上角落在网格内，其余溢出被裁剪。
        assert!(paste_region(&mut target, &region, 3, 3));
        assert_eq!(target.tiles[3 * 4 + 3], 6);
        assert!(target.solid[3 * 4 + 3]);
        assert_eq!(target.tiles[0], 0, "越界部分不得写入");
        // 相同内容再贴 → 无净改动。
        assert!(!paste_region(&mut target, &region, 3, 3));
        // 负原点同样按裁剪处理（只写入落在网格内的行/列）。
        let mut negative = map(4, 4);
        assert!(paste_region(&mut negative, &region, -1, -1));
        let written: Vec<usize> = negative
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, value)| **value == 6)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(written, vec![0], "只有区域右下角落在 (0,0)");
        // 完全越界 → 无改动。
        assert!(!paste_region(&mut negative, &region, 9, 9));
        assert!(!paste_region(&mut negative, &region, -9, -9));
    }

    #[test]
    fn tileset_selection_preserves_atlas_ids_and_transparent_cells() {
        let mut alpha = vec![255; 16];
        for y in 0..2 {
            for x in 0..2 {
                alpha[y * 4 + x] = 0;
            }
        }
        let region =
            tileset_region_with_alpha(2, 2, CellRect::normalize((0, 0), (1, 1)), &alpha, 4, 4)
                .expect("tileset selection");
        assert_eq!((region.width, region.height), (2, 2));
        assert_eq!(region.tiles, vec![3, 4, 0, 2]);
        assert_eq!(region.solid, vec![false; 4]);
    }

    #[test]
    fn stamp_preview_count_matches_the_paste_clipping_boundary() {
        let map = map(5, 3);
        let stamp = TileRegion {
            width: 3,
            height: 2,
            tiles: vec![1; 6],
            solid: vec![false; 6],
        };
        assert_eq!(visible_stamp_cell_count(&map, &stamp, (0, 0)), 6);
        assert_eq!(visible_stamp_cell_count(&map, &stamp, (3, 2)), 2);
        assert_eq!(visible_stamp_cell_count(&map, &stamp, (4, 2)), 1);
        assert_eq!(visible_stamp_cell_count(&map, &stamp, (5, 0)), 0);
        assert_eq!(visible_stamp_cell_count(&map, &stamp, (0, 3)), 0);
    }

    #[test]
    fn repeated_stamp_pastes_can_overlap_without_corrupting_the_pattern() {
        let mut source = map(2, 2);
        source.tiles = vec![1, 2, 3, 4];
        source.solid = vec![false, true, true, false];
        let stamp = copy_region(&source, CellRect::normalize((0, 0), (1, 1))).expect("stamp");

        let mut target = map(5, 3);
        assert!(paste_region(&mut target, &stamp, 0, 0));
        assert!(paste_region(&mut target, &stamp, 1, 0));
        let index = |x: usize, y: usize| y * target.width + x;
        assert_eq!(
            [
                target.tiles[index(0, 0)],
                target.tiles[index(1, 0)],
                target.tiles[index(2, 0)],
                target.tiles[index(0, 1)],
                target.tiles[index(1, 1)],
                target.tiles[index(2, 1)],
            ],
            [1, 1, 2, 3, 3, 4],
            "后一次图章只覆盖重叠列，保留两个完整图案的边界"
        );
        assert!(!target.solid[index(1, 0)], "重叠列应由后一次图章的左列覆盖");
        assert!(target.solid[index(2, 0)], "第二枚图章的右上碰撞位必须保留");
        assert!(target.solid[index(1, 1)], "第二枚图章的左下碰撞位必须保留");
    }

    #[test]
    fn copy_then_paste_round_trips_a_region() {
        let mut tilemap = map(5, 5);
        fill_rect(
            &mut tilemap,
            CellRect::normalize((0, 0), (1, 2)),
            TileFill {
                value: Some(2),
                solid: Some(false),
            },
        );
        fill_rect(
            &mut tilemap,
            CellRect::normalize((1, 2), (1, 2)),
            TileFill {
                value: Some(5),
                solid: Some(true),
            },
        );
        let before = copy_region(&tilemap, CellRect::normalize((0, 0), (1, 2))).expect("region");
        assert!(paste_region(&mut tilemap, &before, 3, 2));
        let after = copy_region(&tilemap, CellRect::normalize((3, 2), (4, 4))).expect("pasted");
        assert_eq!(before, after, "粘贴结果应与复制内容逐格一致");
    }

    #[test]
    fn brush_bounds_follow_the_atlas_layout_not_the_six_color_palette() {
        // 旧实现把上界写死 6（= TILE_PALETTE 的色数）。M72-01 后 12×8 图集能寻址 96 格，
        // 再 clamp 到 6 等于把新图集的第 2 行以后全锁死在编辑器里。
        let mut tilemap = map(4, 4);
        tilemap.atlas_cols = 12;
        tilemap.atlas_rows = 8;
        assert_eq!(max_brush(&tilemap), 96);
        assert_eq!(max_brush(&tilemap) as usize + 1, 97);
        assert_eq!(clamp_brush(&tilemap, 200), 96);
        // 越界请求按布局收敛，矩形填充真的能把第 2 行以后的条目刷进去。
        let painted = clamp_brush(&tilemap, 97);
        assert!(fill_rect(
            &mut tilemap,
            CellRect::normalize((0, 0), (0, 0)),
            TileFill {
                value: Some(painted),
                solid: None,
            }
        ));
        assert_eq!(tilemap.tiles[0], 96);
    }

    #[test]
    fn brush_is_bounded_by_kind_count_in_logical_tile_mode() {
        // autotile/变体模式下格子存 kind，画笔必须只到 kind 数：刷到图集条目号会
        // 让美术绕过 autotile 手工摆变体（M72-02 §风险 3），这里把牢笼换成护栏。
        let mut tilemap = map(4, 4);
        tilemap.atlas_cols = 16;
        tilemap.atlas_rows = 8;
        tilemap.tile_kinds = 5;
        tilemap.variant_count = 2;
        tilemap.autotile = true;
        tilemap.validate_layout().expect("layout");
        assert_eq!(max_brush(&tilemap), 5);
        assert_eq!(clamp_brush(&tilemap, 12), 5);
        // 越界 kind 写不进地图（引擎侧同一道上界）。
        assert!(tilemap.set_cell(0, 0, 6).is_err());
    }
}
