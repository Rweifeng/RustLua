// 半分辨率 SSAO：从全分辨率深度重建世界坐标与法线，做 3 圈 × 4 方向半球采样，
// 再加 8 方向深度断层回退。输出 R8Unorm AO，由 Tonemap 双线性升采样 + 5 抽头。
//
// 两处坐标/阈值口径（P3-R310）：
// * **UV 只能由目标尺寸反算**：这个 pass 的目标是半分辨率，`position.xy` 是半分辨率像素
//   坐标；深度图仍是全分辨率。除以深度图尺寸会把整屏 AO 压进左上四分之一，再被 Tonemap
//   当全屏拉伸（SSR 早先踩过同一个坑，见 `ssr.wgsl` 的 UV 注释）。
// * **遮挡阈值用视空间线性深度（米）**：深度纹理存的是 NDC z，它的世界尺度随距离平方增长
//   （`0.0015` 在 10 m 处 ≈ 1.5 m、20 m 处 ≈ 6 m），常数阈值会让「多远算遮挡」随距离漂移，
//   在平坦地形上就是按距离分层的条带。`view_depth` 把两端都换算成米再比。
struct Params {
    inverse_view_projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    camera_position: vec4<f32>,
    // x = near、y = far、z = 1/半分辨率宽、w = 1/半分辨率高（P3-R310）。
    frame: vec4<f32>,
};

// 遮挡判定（米）：3 cm 以内算自遮挡噪声，超过 0.6 m 的几何是别人的遮挡。
const OCCLUSION_BIAS: f32 = 0.03;
const OCCLUSION_RANGE: f32 = 0.6;
// 深度断层回退（米）：比中心近 5 cm 以上才压暗。
const EDGE_BIAS: f32 = 0.05;

/// NDC 深度 → 视空间线性深度（米）。与 `Camera3D::projection_matrix` 的 [0,1] 深度口径一致：
/// `z = far/(far−near)·(1 − near/d)` ⇒ `d = near·far / (far − z·(far−near))`。
fn view_depth(ndc_z: f32) -> f32 {
    let near = params.frame.x;
    let far = params.frame.y;
    return near * far / max(far - ndc_z * (far - near), 1e-6);
}

@group(0) @binding(0) var depth_texture: texture_depth_2d;
@group(0) @binding(1) var<uniform> params: Params;

fn depth_at(uv: vec2<f32>) -> f32 {
//#if DEPTH_TEXTURE_LOAD
    let dimensions = vec2<i32>(textureDimensions(depth_texture));
    let last = max(dimensions - vec2<i32>(1, 1), vec2<i32>(0, 0));
    let coord = clamp(
        vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(dimensions)),
        vec2<i32>(0, 0),
        last,
    );
    return textureLoad(depth_texture, coord, 0);
//#else
    // GL/WebGL2：深度纹理不能 textureLoad ⇒ 读不到场景深度，SSAO 输出全白（关掉 AO）。
    return 1.0;
//#endif
}

fn world_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
    let homogeneous = params.inverse_view_projection * vec4<f32>(ndc, 1.0);
    return homogeneous.xyz / max(homogeneous.w, 1e-6);
}

fn world_normal(uv: vec2<f32>, world: vec3<f32>) -> vec3<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(depth_texture));
    let right_uv = clamp(uv + vec2<f32>(texel.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
    let up_uv = clamp(uv + vec2<f32>(0.0, texel.y), vec2<f32>(0.0), vec2<f32>(1.0));
    let right = world_from_depth(right_uv, depth_at(right_uv));
    let up = world_from_depth(up_uv, depth_at(up_uv));
    return normalize(cross(right - world, up - world));
}

fn hash12(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(positions[index], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(depth_texture));
    // 目标尺寸（半分辨率）而不是深度图尺寸：见文件头第一条。
    let uv = position.xy * params.frame.zw;
    let depth = depth_at(uv);
    if depth >= 0.9999 {
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }
    let center_linear = view_depth(depth);
    let world = world_from_depth(uv, depth);
    var normal = world_normal(uv, world);
    let to_camera = normalize(params.camera_position.xyz - world);
    if dot(normal, to_camera) < 0.0 {
        normal = -normal;
    }
    let reference = select(
        vec3<f32>(0.0, 1.0, 0.0),
        vec3<f32>(1.0, 0.0, 0.0),
        abs(normal.y) > 0.9,
    );
    let tangent = normalize(cross(reference, normal));
    let bitangent = cross(normal, tangent);
    let angle_offset = hash12(uv * vec2<f32>(1920.0, 1080.0)) * 6.2831853;
    var occlusion = 0.0;
    for (var i: i32 = 0; i < 12; i = i + 1) {
        let ring = f32(i / 4);
        let angle = angle_offset + f32(i % 4) * 1.5707963;
        let lift = 0.25 + ring * 0.25;
        let dir = normalize(tangent * cos(angle) + bitangent * sin(angle) + normal * lift);
        let sample = world + dir * (0.18 + ring * 0.12);
        let clip = params.view_projection * vec4<f32>(sample, 1.0);
        if clip.w > 1e-4 {
            let ndc = clip.xyz / clip.w;
            let sample_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            let inside = sample_uv.x >= 0.0 && sample_uv.x <= 1.0
                && sample_uv.y >= 0.0 && sample_uv.y <= 1.0;
            if inside {
                let scene_depth = depth_at(sample_uv);
                // 连续权重：整数计数会把 AO 切成 7.5% 一档的等值线（地形条带的主因）。
                let delta = view_depth(ndc.z) - view_depth(scene_depth);
                if delta > OCCLUSION_BIAS {
                    occlusion = occlusion
                        + smoothstep(OCCLUSION_BIAS, OCCLUSION_BIAS * 4.0, delta)
                            * (1.0 - smoothstep(OCCLUSION_RANGE, OCCLUSION_RANGE * 2.0, delta));
                }
            }
        }
    }
    let radius = 36.0 / dimensions.y;
    let edge_dirs = array<vec2<f32>, 8>(
        vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(0.0, -1.0),
        vec2<f32>(0.707, 0.707), vec2<f32>(-0.707, 0.707),
        vec2<f32>(0.707, -0.707), vec2<f32>(-0.707, -0.707),
    );
    var edge = 0.0;
    for (var j: i32 = 0; j < 8; j = j + 1) {
        let sample_uv = uv + edge_dirs[j] * radius;
        if sample_uv.x >= 0.0 && sample_uv.x <= 1.0
            && sample_uv.y >= 0.0 && sample_uv.y <= 1.0 {
            let sample_depth = depth_at(sample_uv);
            if sample_depth < 0.9999 {
                let delta = center_linear - view_depth(sample_depth);
                if delta > EDGE_BIAS {
                    edge = edge + smoothstep(EDGE_BIAS, EDGE_BIAS * 4.0, delta);
                }
            }
        }
    }
    occlusion = occlusion + edge;
    // 强度上限 0.62：最多压暗 38%。原来的 0.52（48%）在连续权重下会把地形的低频阴影
    // 压得太狠，反而把 AO 自己的台阶变成画面里最显眼的部分。
    let ao = clamp(1.0 - occlusion * 0.075, 0.62, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}
