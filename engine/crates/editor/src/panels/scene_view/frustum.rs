//! 场景相机视锥的几何：只算角点，不碰渲染。
//!
//! 阶段 3 清单「视锥与裁剪」：编辑器在 3D 视图里画**场景相机**（不是编辑器轨道相机）的
//! 视锥线框，让"玩家能看到什么"在视口里直接可见。角点用相机自己的 `position/target/up`
//! 与 `fov_y/near/far` 推，比例取面板当前视口——与渲染成帧用的是同一台相机、同一个比例。

use super::*;

/// 视锥 12 条棱：近平面 4 条、远平面 4 条、连接两侧的 4 条。
pub(crate) const FRUSTUM_EDGES: [(usize, usize); 12] = [
    // 近平面
    (0, 1),
    (1, 2),
    (2, 3),
    (3, 0),
    // 远平面
    (4, 5),
    (5, 6),
    (6, 7),
    (7, 4),
    // 侧棱
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

/// 视锥 8 个角点：前 4 个是近平面（左上、右上、右下、左下），后 4 个是远平面对应位置。
///
/// `aspect` = 视口宽高比（`width / height`），`fov_y` = 竖直视场角（弧度）。
/// 退化输入（`near <= 0`、`far <= near`、fov 不在 (0, π)）返回 `None`：画一个扭曲的
/// 视锥比不画更误导。
pub(crate) fn camera_frustum_corners(camera: &Camera3D, aspect: f32) -> Option<[Vec3; 8]> {
    // 用正向比较 + 有限性判断，避免 `!(a > b)` 这种"否定偏序比较"（clippy 会拦，也确实难读）。
    if !camera.near.is_finite() || camera.near <= 0.0 {
        return None;
    }
    if !camera.far.is_finite() || camera.far <= camera.near {
        return None;
    }
    if !aspect.is_finite() || aspect <= 0.0 {
        return None;
    }
    if !camera.fov_y.is_finite() || camera.fov_y <= 0.0 || camera.fov_y >= std::f32::consts::PI {
        return None;
    }
    let forward = (camera.target - camera.position).normalized().ok()?;
    // up 与 forward 共线时右向量退化，视锥画不出来；退回 `None` 让调用方跳过。
    let right = forward.cross(camera.up).normalized().ok()?;
    let up = right.cross(forward).normalized().ok()?;
    let half_h = (camera.fov_y * 0.5).tan();
    let half_w = half_h * aspect;
    let mut corners = [Vec3::ZERO; 8];
    for (index, distance) in [camera.near, camera.far].into_iter().enumerate() {
        let center = camera.position + forward * distance;
        let (w, h) = (half_w * distance, half_h * distance);
        corners[index * 4] = center - right * w + up * h;
        corners[index * 4 + 1] = center + right * w + up * h;
        corners[index * 4 + 2] = center + right * w - up * h;
        corners[index * 4 + 3] = center - right * w - up * h;
    }
    Some(corners)
}
