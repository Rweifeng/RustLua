struct Params {
    exposure: f32,
    vignette: f32,
    exposure_ev: f32,
    // P3-R312：颗粒强度（0..=1）。原为未读的 `_pad0`，布局保持 32 字节不变。
    grain: f32,
    tint: vec4<f32>,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = positions[index];
    var out: Out;
    out.position = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    return out;
}

@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let sampled = textureSample(source, source_sampler, uv);
    let gain = params.exposure * exp2(params.exposure_ev);
    let tinted = sampled.rgb * gain * params.tint.rgb;
    let centered = uv - vec2<f32>(0.5, 0.5);
    let falloff = 1.0 - params.vignette * clamp(dot(centered, centered) * 4.0, 0.0, 1.0);
    // 颗粒：与像素位置相关的确定性哈希噪声（同一帧同一像素结果稳定，便于像素门）。
    // grain == 0 时 `noise` 项整体乘 0 ⇒ 与旧路径逐字节一致。
    let cell = floor(uv * 1024.0);
    let hashed = fract(sin(dot(cell, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let noise = (hashed - 0.5) * 2.0 * params.grain * 0.06;
    return vec4<f32>(tinted * falloff + vec3<f32>(noise), sampled.a * params.tint.a);
}
