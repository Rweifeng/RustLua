// 半分辨率 SSR-lite：从深度重建世界坐标与法线，沿反射方向做 10 步定长推进，
// 命中后取 HDR 场景颜色并按菲涅耳衰减。输出 Rgba16Float（rgb=反射，a=命中）。
struct Params {
    inverse_view_projection: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    camera_position: vec4<f32>,
    // P3-R176：xyz = 指向太阳的单位向量，w = 太阳项强度（0 ⇒ 天空回退整段关闭）
    sky: vec4<f32>,
    // P3-R178：x = 云量（0..1）、y = 云速、z = 时间、w = 云底高度（世界 y）
    clouds: vec4<f32>,
    // P3-R310：x = 场景里有地形时为 1（启用「朝天面不进 SSR」的拒绝），yzw 预留。
    flags: vec4<f32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var depth_texture: texture_depth_2d;
@group(0) @binding(3) var<uniform> params: Params;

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
    // GL/WebGL2：深度纹理不能 textureLoad ⇒ SSR 读不到场景深度，整段反射失效（默认也关闭）。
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

// 命中与天空回退共用的反射权重：掠射角菲涅耳，正对观察时只有一层很弱的底噪。
//
// P3-R310：掠射角淡出。视线几乎平行于表面时，反射线只会贴着地表滑行——10 步定长推进的
// 命中步数是离散的，反射内容按步数成段跳变，屏幕上就是大片条带（远地面看起来像镜面）。
// `facing`（N·V）≤ 0.06 完全不要，≥ 0.40 不衰减。
const GRAZING_DROP: f32 = 0.06;
const GRAZING_FULL: f32 = 0.40;
// 朝天面（地形/地面）在场景含地形时整体拒绝：粗糙的横平面本来就不该有屏幕空间反射。
const GROUND_NORMAL_Y: f32 = 0.86;

// P3-R310：命中窗用**视空间米**换算到 NDC。
//
// 旧的常数窗 `delta ∈ (0.0015, 0.05)` 是 NDC 单位：透视深度里 `dz/dd = far·near/((far−near)·d²)`，
// near=0.1 时 0.05 在 20 m 处约等于 200 m 厚度、0.0015 在 10 m 处约等于 1.5 m —— 远处几乎
// 每一步都「命中」，反射内容随步数成段跳变，掠射时就是整片条带。改成 3 cm 偏置 + 1.5 m
// 厚度，按当前步的视空间深度换算；命中后再做 4 步二分细化。
const HIT_BIAS: f32 = 0.03;
const RAY_THICKNESS: f32 = 1.5;

/// 该视空间深度处「1 米」对应多少 NDC 深度：`dz/dd = far·near/((far−near)·d²)`。
fn ndc_per_meter(view_depth: f32) -> f32 {
    let near = max(params.flags.y, 1e-3);
    let far = max(params.flags.z, near + 1e-3);
    return (far * near / (far - near)) / max(view_depth * view_depth, 1e-6);
}

fn reflection_weight(normal: vec3<f32>, view: vec3<f32>) -> f32 {
    let facing = clamp(dot(normal, view), 0.0, 1.0);
    let fresnel = pow(1.0 - facing, 3.0);
    let grazing = smoothstep(GRAZING_DROP, GRAZING_FULL, facing);
    return (0.12 + 0.88 * fresnel) * grazing;
}

// P3-R176：未命中/出屏的方向回退。此前两条未命中路径都返回零，反射只能是黑的；
// 这里按反射方向取程序化天空的同一组渐变常量（天顶 0.055/0.14/0.34、地平线
// 0.55/0.68/0.80、指数 0.55、地平线以下 0.34/0.38/0.41，与 Tonemap 的 `sky_color` 一致），
// 太阳项复用 `params.sky.w`（宿主在天空关闭时写 0，整段回退随之失效）。
// 不含体积云与云遮挡：半分辨率 + 3×3 双边之后看不出来，是这一档明写的代价。
// P3-R177：反射里的太阳项上限（乘 `params.sky.w` 之前）。1400 次幂的盘心只有几像素宽，
// 半分辨率 + 3×3 双边会把它摊成一大片白；夹到 0.25 后整条太阳项 ≤ 0.25×2.4 = 0.6，
// 乘 `reflection_weight` 与 Tonemap 的 0.45 后仍打不饱和 LDR —— 日晕与盘心提示都在，
// 代价是反射里的太阳盘比 Tonemap 直出的暗。
const SUN_REFLECTION_CAP: f32 = 0.25;

// P3-R178：与 Tonemap 的体积云同一片噪声、同一覆盖率/云速/云底（函数体逐字相同，
// 只改了名字前缀）。反射的天空里没有云就会与直出天空对不上：同一个方向，抬头是云、
// 低头看水面/地面反而一片干净渐变。
fn ssr_hash31(p_in: vec3<f32>) -> f32 {
    var p = fract(p_in * 0.1031);
    p = p + dot(p, p.yzx + vec3<f32>(33.33));
    return fract((p.x + p.y) * p.z);
}

fn ssr_value_noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n000 = ssr_hash31(i);
    let n100 = ssr_hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = ssr_hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = ssr_hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = ssr_hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = ssr_hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = ssr_hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = ssr_hash31(i + vec3<f32>(1.0, 1.0, 1.0));
    let x00 = mix(n000, n100, u.x);
    let x10 = mix(n010, n110, u.x);
    let x01 = mix(n001, n101, u.x);
    let x11 = mix(n011, n111, u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

fn ssr_cloud_density(p: vec3<f32>, time: f32, coverage: f32, speed: f32) -> f32 {
    let drift = vec3<f32>(time * speed * 0.35, 0.0, time * speed * 0.12);
    let q = (p + drift) * 0.010;
    let n = ssr_value_noise3(q) * 0.55
        + ssr_value_noise3(q * 2.1 + vec3<f32>(7.1, 3.7, 1.3)) * 0.30
        + ssr_value_noise3(q * 4.3 + vec3<f32>(1.7, 9.2, 4.1)) * 0.15;
    let height = clamp((p.y - 90.0) / 140.0, 0.0, 1.0);
    let bias = (clamp(coverage, 0.0, 1.0) - 0.5) * 0.20;
    return smoothstep(0.46 - bias, 0.72 - bias, n)
        * smoothstep(0.0, 0.18, height)
        * (1.0 - smoothstep(0.62, 1.0, height) * 0.35);
}

fn sky_reflection(
    normal: vec3<f32>,
    view: vec3<f32>,
    direction: vec3<f32>,
    world: vec3<f32>,
) -> vec4<f32> {
    if params.sky.w <= 0.0 || direction.y <= 0.0 {
        return vec4<f32>(0.0);
    }
    let height = clamp(direction.y, 0.0, 1.0);
    let zenith = vec3<f32>(0.055, 0.14, 0.34);
    let horizon = vec3<f32>(0.55, 0.68, 0.80);
    var color = mix(horizon, zenith, pow(height, 0.55));
    color = mix(vec3<f32>(0.34, 0.38, 0.41), color, smoothstep(-0.18, 0.01, direction.y));
    let to_sun = params.sky.xyz / max(length(params.sky.xyz), 1e-6);
    let sun = max(dot(direction, to_sun), 0.0);
    let sun_term = pow(sun, 1400.0) * 6.0 + pow(sun, 24.0) * 0.10;
    color = color
        + vec3<f32>(1.0, 0.82, 0.58) * min(sun_term, SUN_REFLECTION_CAP) * params.sky.w;
    // 云遮挡只采一次云底平面（不是 Tonemap 的 8 步体积积分）+ 只做透射衰减，不加云自身
    // 散射色：半分辨率 + 3×3 双边之后多步积分看不出差别。
    if (params.clouds.x > 0.001 && direction.y > 0.02) {
        let t = (clamp(params.clouds.w, 40.0, 200.0) - world.y) / direction.y;
        if (t > 0.0) {
            let density = ssr_cloud_density(
                world + direction * t,
                params.clouds.z,
                params.clouds.x,
                params.clouds.y,
            );
            // 一次散射的相位近似：朝向太阳的云顶亮且偏暖，背光面是冷灰（天光）。
            // 吸收掉的能量按 0.14 权重换回云自己的受光色（P3-R179）——只变暗会让深云区
            // 变成一块比周围更「蓝」的洞，而真实的云顶会把太阳的暖色回射进反射。权重
            // 刻意低于遮挡的 0.85：净能量仍要随云量下降，回射只是把「蓝洞」染暖。
            let light = clamp(0.30 + 0.70 * max(dot(direction, to_sun), 0.0), 0.0, 1.0);
            let cloud_lit = mix(
                vec3<f32>(0.46, 0.50, 0.60),
                vec3<f32>(1.0, 0.94, 0.82),
                light,
            );
            color = color * (1.0 - density * 0.85) + cloud_lit * density * 0.14;
        }
    }
    // alpha 仍表示「几何命中权重」：天空回退不是命中，写 0。
    return vec4<f32>(color * reflection_weight(normal, view), 0.0);
}

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let clip = positions[index];
    var out: Out;
    out.position = vec4<f32>(clip, 0.0, 1.0);
    // 这个 pass 的目标是半分辨率：`@builtin(position)` 是半分辨率像素坐标，拿深度图尺寸
    // （全分辨率）去除会把 UV 压到左上四分之一，整屏反射都在采样错的像素。UV 只能由顶点
    // 插值给出，与目标尺寸无关。
    out.uv = vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
    return out;
}

@fragment
fn fs_main(input: Out) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let center_depth = depth_at(uv);
    if center_depth >= 0.9999 {
        return vec4<f32>(0.0);
    }
    let world = world_from_depth(uv, center_depth);
    var normal = world_normal(uv, world);
    let view = normalize(params.camera_position.xyz - world);
    if dot(normal, view) < 0.0 {
        normal = -normal;
    }
    // P3-R310：场景里有地形时拒绝朝天面。地形是粗糙的低频表面，屏幕空间反射在它上面只会
    // 变成「整片地面照镜子」；竖直/倾斜面（墙、水面之外的平滑面）仍照常反射。
    if params.flags.x > 0.5 && normal.y > GROUND_NORMAL_Y {
        return vec4<f32>(0.0);
    }
    let reflected = reflect(-view, normal);
    let origin = world + normal * 0.02;
    var previous = origin;
    var hit = false;
    var hit_point = origin;
    var done = false;
    for (var step: i32 = 1; step <= 10; step = step + 1) {
        if (!done) {
            let travel = 0.18 * f32(step) * f32(step);
            let sample = origin + reflected * travel;
            let clip = params.view_projection * vec4<f32>(sample, 1.0);
            let ndc = clip.xyz / max(clip.w, 1e-4);
            let sample_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            let outside = clip.w <= 1e-4
                || sample_uv.x < 0.0 || sample_uv.x > 1.0
                || sample_uv.y < 0.0 || sample_uv.y > 1.0;
            if (outside) {
                done = true;
            } else {
                let scene_depth = depth_at(sample_uv);
                if (scene_depth < 0.9999) {
                    let scale = ndc_per_meter(clip.w);
                    let delta = ndc.z - scene_depth;
                    if (delta > HIT_BIAS * scale && delta < RAY_THICKNESS * scale) {
                        hit = true;
                        hit_point = sample;
                        done = true;
                    }
                }
            }
            if (!done) {
                previous = sample;
            }
        }
    }
    if (hit) {
        // 二分细化：把命中点从「第 i 步的采样点」收敛到交界面。不做这一步，命中距离按步长
        // 量化，反射颜色就会一格一格跳（条带的另一半来源）。
        var lo = previous;
        var hi = hit_point;
        for (var refine: i32 = 0; refine < 4; refine = refine + 1) {
            let mid = (lo + hi) * 0.5;
            let clip = params.view_projection * vec4<f32>(mid, 1.0);
            let ndc = clip.xyz / max(clip.w, 1e-4);
            let sample_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            let inside = clip.w > 1e-4
                && sample_uv.x >= 0.0 && sample_uv.x <= 1.0
                && sample_uv.y >= 0.0 && sample_uv.y <= 1.0;
            var blocked = false;
            if (inside) {
                let scene_depth = depth_at(sample_uv);
                if (scene_depth < 0.9999) {
                    blocked = ndc.z - scene_depth > HIT_BIAS * ndc_per_meter(clip.w);
                }
            }
            if (blocked) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let clip = params.view_projection * vec4<f32>(hi, 1.0);
        let ndc = clip.xyz / max(clip.w, 1e-4);
        let sample_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        let reflected_color = textureSampleLevel(source, source_sampler, sample_uv, 0.0).rgb;
        return vec4<f32>(reflected_color * reflection_weight(normal, view), 1.0);
    }
    return sky_reflection(normal, view, reflected, world);
}
