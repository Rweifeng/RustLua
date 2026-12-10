//! WGSL shader sources embedded at compile time (renderer-only).
//!
//! P3-R04-1：源码放在 `engine/crates/rustlua-gpu/shaders/*.wgsl`，`include_str!` 在**编译期**嵌回二进制——运行
//! 时不读文件，打包/部署也不需要额外路径。搬运逐字节保真（只去掉了字符串字面量开头的空行），
//! 管线、绑定与像素行为不变。
//!
//! [`ShaderSource`] 给每份源一个稳定身份（名字 + 仓库内路径 + 64 位 FNV-1a），供后续变体
//! 缓存 / 热重载判断"这份源有没有变"；旧的 `*_SHADER` 常量保留为别名，调用点不用改。

/// 一份内嵌 WGSL 源的身份。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShaderSource {
    /// 稳定短名（变体键 / 日志 / Profiler 共用）。
    pub name: &'static str,
    /// 仓库内路径，相对仓库根（报错与文档用）。
    pub path: &'static str,
    /// 源文本的 64 位 FNV-1a，构建期算好。
    pub hash: u64,
    /// 源文本（`include_str!` 嵌入二进制）。
    pub source: &'static str,
}

impl ShaderSource {
    const fn new(name: &'static str, path: &'static str, source: &'static str) -> Self {
        Self {
            name,
            path,
            hash: fnv1a64(source.as_bytes()),
            source,
        }
    }
}

/// FNV-1a 64：只用于"源变没变"的身份，不是密码学哈希。
///
/// `pub(crate)`：P3-R05 的覆盖目录源用同一个函数算哈希，内置/覆盖两条路径的哈希口径必须一致，
/// 否则"同一内容不重复编译"会在切换来源时失效。
pub(crate) const fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        index += 1;
    }
    hash
}

pub const VECTOR_TEXT: ShaderSource = ShaderSource::new(
    "vector_text",
    "engine/crates/rustlua-gpu/shaders/vector_text.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/vector_text.wgsl"
    )),
);

pub const TEXTURED: ShaderSource = ShaderSource::new(
    "textured",
    "engine/crates/rustlua-gpu/shaders/textured.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/textured.wgsl"
    )),
);

/// WP6 世界 Sprite 通道：顶点是**世界坐标** `(x, y, z)`，投影由顶点着色器用 2D 相机的
/// `view_projection` 完成（`Camera2D::view_projection`，与 CPU 侧 `world_to_screen` 同源）。
/// 片元与 [`TEXTURED`] 的普通纹理分支一致（采样 × 顶点色），因此世界路径与 overlay
/// 路径在颜色上不会分叉；两者的差异只有"投影在哪算"和"是否参与深度测试"。
pub const WORLD_SPRITE: ShaderSource = ShaderSource::new(
    "world_sprite",
    "engine/crates/rustlua-gpu/shaders/world_sprite.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/world_sprite.wgsl"
    )),
);

pub const MESH3D: ShaderSource = ShaderSource::new(
    "mesh3d",
    "engine/crates/rustlua-gpu/shaders/mesh3d.wgsl",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/mesh3d.wgsl")),
);

/// P3-R02：Cook-Torrance PBR 网格着色（`RenderSettings.pbr=off` 时不编译、不使用）。
///
/// 与 [`MESH3D`] 共用顶点输入、实例矩阵与阴影采样；差异只在片元：法线走 CPU 算好的
/// 逆转置矩阵、视线取相机世界位置、光照换成 GGX/Smith/Schlick。保留独立文件而不是
/// `//#if PBR`，是为了让回滚档的源与管线**一个字节都不变**。
pub const MESH3D_PBR: ShaderSource = ShaderSource::new(
    "mesh3d_pbr",
    "engine/crates/rustlua-gpu/shaders/mesh3d_pbr.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/mesh3d_pbr.wgsl"
    )),
);

pub const SHADOW: ShaderSource = ShaderSource::new(
    "shadow",
    "engine/crates/rustlua-gpu/shaders/shadow.wgsl",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/shadow.wgsl")),
);

/// docs/54 §4.3：后处理通道的全屏 pass。
///
/// 顶点从 `@builtin(vertex_index)` 生成一个覆盖全屏的三角形（不需要顶点缓冲），片元采样场景
/// 颜色纹理后施加曝光、色调与暗角。`uv` 的 y 需要翻转：纹理坐标原点在左上，而 NDC 的 +y 朝上。
///
/// P3-R01：曝光增益是 `exposure * 2^exposure_ev`——LDR 模式没有 Tonemap pass，EV 必须在这里
/// 生效；HDR 模式由渲染器把 `exposure_ev` 置 0 再上传（曝光已归 Tonemap）。
pub const POST_PROCESS: ShaderSource = ShaderSource::new(
    "post_process",
    "engine/crates/rustlua-gpu/shaders/post_process.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/post_process.wgsl"
    )),
);

/// P3-R01：HDR 场景颜色 → LDR 的 Tonemap 全屏 pass。
///
/// 输入是**线性** `Rgba16Float`（可以 > 1），输出写 8 位 sRGB 目标（硬件负责线性→sRGB 编码）。
/// 曝光先于曲线：`linear * 2^exposure_ev`，再走 ACES（Narkowicz 拟合）或 Reinhard，最后夹到
/// `0..=1`。曲线公式必须与 [`rustlua_render::post_process::Tonemap::apply_rgb`] 逐行对应。
pub const TONEMAP: ShaderSource = ShaderSource::new(
    "tonemap",
    "engine/crates/rustlua-gpu/shaders/tonemap.wgsl",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/tonemap.wgsl")),
);

/// 方向光 ESM 的生成 pass：把 4 级 2048² 深度图写成 `exp(depth*10)`（与主着色器
/// `exp(-10*receiver)` 同一常数）。
pub const ESM: ShaderSource = ShaderSource::new(
    "esm_shadow",
    "engine/crates/rustlua-gpu/shaders/esm_shadow.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/esm_shadow.wgsl"
    )),
);

/// 半分辨率 SSAO 生成 pass。
pub const SSAO: ShaderSource = ShaderSource::new(
    "ssao",
    "engine/crates/rustlua-gpu/shaders/ssao.wgsl",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/ssao.wgsl")),
);

/// SSAO 双边 3×3 模糊。
pub const SSAO_BLUR: ShaderSource = ShaderSource::new(
    "ssao_blur",
    "engine/crates/rustlua-gpu/shaders/ssao_blur.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/ssao_blur.wgsl"
    )),
);

/// 半分辨率 SSR。
pub const SSR: ShaderSource = ShaderSource::new(
    "ssr",
    "engine/crates/rustlua-gpu/shaders/ssr.wgsl",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/ssr.wgsl")),
);

/// SSR 双边 3×3 去噪。
pub const SSR_BLUR: ShaderSource = ShaderSource::new(
    "ssr_blur",
    "engine/crates/rustlua-gpu/shaders/ssr_blur.wgsl",
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/shaders/ssr_blur.wgsl"
    )),
);

/// 全部内嵌 shader（顺序稳定；新增 shader 必须同时进这里，测试会断言数量）。
pub const ALL_SHADERS: [&ShaderSource; 13] = [
    &VECTOR_TEXT,
    &TEXTURED,
    &WORLD_SPRITE,
    &MESH3D,
    &MESH3D_PBR,
    &SHADOW,
    &POST_PROCESS,
    &TONEMAP,
    &ESM,
    &SSAO,
    &SSAO_BLUR,
    &SSR,
    &SSR_BLUR,
];

/// 按稳定短名查找。
#[must_use]
pub fn find(name: &str) -> Option<&'static ShaderSource> {
    ALL_SHADERS
        .iter()
        .copied()
        .find(|shader| shader.name == name)
}

pub const VECTOR_TEXT_SHADER: &str = VECTOR_TEXT.source;
pub const TEXTURED_SHADER: &str = TEXTURED.source;
pub const WORLD_SPRITE_SHADER: &str = WORLD_SPRITE.source;
pub const MESH3D_SHADER: &str = MESH3D.source;
pub const MESH3D_PBR_SHADER: &str = MESH3D_PBR.source;
pub const SHADOW_SHADER: &str = SHADOW.source;
pub const POST_PROCESS_SHADER: &str = POST_PROCESS.source;
pub const TONEMAP_SHADER: &str = TONEMAP.source;

#[cfg(test)]
mod tests {
    use super::*;

    /// 注册表必须覆盖全部内嵌 shader，名字/路径唯一，哈希与源一致。
    #[test]
    fn registry_is_unique_and_hashes_match_sources() {
        assert_eq!(ALL_SHADERS.len(), 13, "新增 shader 必须同步注册表与别名");
        for (index, shader) in ALL_SHADERS.iter().enumerate() {
            assert!(!shader.name.is_empty(), "{shader:?}");
            assert!(
                shader
                    .path
                    .starts_with("engine/crates/rustlua-gpu/shaders/")
                    && shader.path.ends_with(".wgsl"),
                "路径口径必须是仓库根相对：{}",
                shader.path
            );
            assert_eq!(
                shader.hash,
                fnv1a64(shader.source.as_bytes()),
                "{} 的哈希与源不一致",
                shader.name
            );
            assert!(
                shader.source.contains("@vertex"),
                "{} 缺少顶点入口",
                shader.name
            );
            for other in &ALL_SHADERS[index + 1..] {
                assert_ne!(shader.name, other.name, "稳定短名重复");
                assert_ne!(shader.path, other.path, "路径重复");
                assert_ne!(shader.hash, other.hash, "不同源的哈希不应相同");
            }
        }
    }

    /// CPU 点光上限与两份网格 WGSL 的数组/循环必须同源；PBR 已改而 legacy 漏改时，
    /// 像素门只能在特定场景发现，文本门让漂移当场报出。
    #[test]
    fn both_mesh_shaders_declare_the_cpu_point_light_limit() {
        let limit = rustlua_render::light::MAX_POINT_LIGHTS;
        let array = format!("array<PointLight, {limit}>");
        let loop_limit = format!("min(u32(light.params.x), {limit}u)");
        for shader in [&MESH3D, &MESH3D_PBR] {
            assert!(
                shader.source.contains(&array),
                "{} 的点光数组不是 CPU 上限 {limit}",
                shader.path
            );
            assert!(
                shader.source.contains(&loop_limit),
                "{} 的点光循环不是 CPU 上限 {limit}",
                shader.path
            );
        }
    }

    /// 旧常量必须与注册表里的源逐字节相同（调用点继续用别名）。
    #[test]
    fn legacy_constants_match_the_registry() {
        for (constant, shader) in [
            (VECTOR_TEXT_SHADER, &VECTOR_TEXT),
            (TEXTURED_SHADER, &TEXTURED),
            (WORLD_SPRITE_SHADER, &WORLD_SPRITE),
            (MESH3D_SHADER, &MESH3D),
            (MESH3D_PBR_SHADER, &MESH3D_PBR),
            (SHADOW_SHADER, &SHADOW),
            (POST_PROCESS_SHADER, &POST_PROCESS),
            (TONEMAP_SHADER, &TONEMAP),
        ] {
            assert_eq!(constant, shader.source, "{} 的旧常量已漂移", shader.name);
        }
    }

    /// `find` 覆盖命中与未命中；未知名字返回 `None`（调用方据此报错，而不是静默用错源）。
    #[test]
    fn find_by_stable_name() {
        assert_eq!(
            find("mesh3d").map(|shader| shader.path),
            Some("engine/crates/rustlua-gpu/shaders/mesh3d.wgsl")
        );
        assert_eq!(
            find("tonemap").map(|shader| shader.hash),
            Some(TONEMAP.hash)
        );
        assert!(find("Mesh3D").is_none(), "短名区分大小写");
        assert!(find("").is_none());
    }

    /// 源文件真的被搬出 Rust 字符串：源里不应再有 WGSL 正文的返回类型声明之外的东西。
    /// 这里只钉住"文件化后内容非空且带入口"；像素行为由旧 golden 复核。
    #[test]
    fn sources_are_non_empty_and_end_with_newline() {
        for shader in ALL_SHADERS {
            assert!(
                shader.source.ends_with('\n'),
                "{} 应以换行结尾（diff 友好）",
                shader.path
            );
            assert!(
                !shader.source.starts_with('\n'),
                "{} 不应以空行开头（搬运时已去掉）",
                shader.path
            );
        }
    }

    /// 内嵌 PBR WGSL 至少要在 naga 里解析通过：着色器语法错误不该等到
    /// 打开 PBR 那一帧才在 `create_shader_module` 里崩。四个 feature 组合都覆盖。
    ///
    /// `known` 必须覆盖源码里出现的**每一个** `//#if <FEATURE>`：预处理器对未知
    /// feature 是报错而不是走 `#else`，所以漏登记会让本测试红（而不是静默少跑分支）。
    /// 2026-12 工作树给 PBR 加了 `CUBE_ARRAY_SHADOWS`/`VERTEX_TANGENT`/`DEPTH_TEXTURE_LOAD`
    /// 三条平台分支，而这里的清单没跟着涨——本测试因此曾经恒红。
    #[test]
    fn mesh3d_pbr_parses_with_every_feature_combination() {
        use crate::shader_preprocess::{PreprocessOptions, preprocess};
        let known = [
            "STORAGE_INSTANCES",
            "SKIN",
            "IBL_DIFFUSE",
            "IBL_SPECULAR",
            "CUBE_ARRAY_SHADOWS",
            "VERTEX_TANGENT",
            "DEPTH_TEXTURE_LOAD",
        ];
        for feature in declared_features(MESH3D_PBR.source) {
            assert!(
                known.contains(&feature.as_str()),
                "{} 里的 `{feature}` 没进 known 清单：预处理会直接报错",
                MESH3D_PBR.path
            );
        }
        for features in [
            &[][..],
            &["SKIN"][..],
            &["STORAGE_INSTANCES"][..],
            &["SKIN", "IBL_DIFFUSE", "IBL_SPECULAR"][..],
            &["STORAGE_INSTANCES", "CUBE_ARRAY_SHADOWS", "VERTEX_TANGENT"][..],
            &[
                "SKIN",
                "DEPTH_TEXTURE_LOAD",
                "CUBE_ARRAY_SHADOWS",
                "VERTEX_TANGENT",
            ][..],
        ] {
            let processed = preprocess(
                MESH3D_PBR.path,
                MESH3D_PBR.source,
                PreprocessOptions {
                    features,
                    known_features: &known,
                    ..PreprocessOptions::default()
                },
            )
            .unwrap_or_else(|error| panic!("{features:?} 预处理失败：{error}"));
            naga::front::wgsl::parse_str(processed.source())
                .unwrap_or_else(|error| panic!("{features:?} WGSL 解析失败：{error}"));
        }
    }

    /// 从 WGSL 源里抽出 `//#if <FEATURE>` / `//#elif <FEATURE>` 的 feature 名。
    fn declared_features(source: &str) -> Vec<String> {
        let mut features = Vec::new();
        for line in source.lines() {
            let line = line.trim();
            let Some(rest) = line
                .strip_prefix("//#if ")
                .or_else(|| line.strip_prefix("//#elif "))
            else {
                continue;
            };
            let feature = rest
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            if !feature.is_empty() && !features.contains(&feature) {
                features.push(feature);
            }
        }
        features
    }

    /// P3-R166：Tonemap 的剖面封口分支（裁剪平面求交 + 高度图解码）也必须先在
    /// CPU 侧通过 naga 的完整校验，不能等到打开 HDR 那一帧才在 `create_shader_module` 崩。
    #[test]
    fn tonemap_validates_with_naga() {
        crate::shader_reload::validate_module(TONEMAP.path, TONEMAP.source)
            .unwrap_or_else(|error| panic!("tonemap WGSL 校验失败：{error}"));
    }

    /// P3-R166：按 WGSL `struct Params` 的字段顺序重算 uniform 偏移，和 Rust 侧的
    /// `TONEMAP_UNIFORM_FLOATS` / 绑定布局字节数钉死。少写/错位一个槽不会编译失败，
    /// 剖面封口只会静默读到零，所以这里把源码当唯一事实源逐项累加。
    #[test]
    fn tonemap_uniform_layout_matches_the_wgsl_struct() {
        const MARKER: &str = "struct Params {";
        let source = TONEMAP.source;
        let start = source
            .find(MARKER)
            .unwrap_or_else(|| panic!("{} 缺少 `{MARKER}`", TONEMAP.path));
        let body = &source[start + MARKER.len()..];
        let end = body.find('}').expect("struct Params 没有闭合");
        let mut offset = 0usize;
        let mut fields = 0usize;
        for line in body[..end].lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let (_, ty) = line.split_once(':').unwrap_or_else(|| {
                panic!("`struct Params` 里有无法解析的字段行：{line}");
            });
            let ty = ty.trim().trim_end_matches(',');
            let (align, size) = match ty {
                "f32" => (4, 4),
                "vec4<f32>" => (16, 16),
                "mat4x4<f32>" => (16, 64),
                other => panic!("`struct Params` 出现未登记的类型：{other}"),
            };
            offset = offset.div_ceil(align) * align;
            offset += size;
            fields += 1;
        }
        let struct_bytes = offset.div_ceil(16) * 16;
        assert!(
            fields > 0,
            "没解析出任何字段：WGSL 结构体写法变了，门必须跟着改"
        );
        assert_eq!(
            struct_bytes,
            crate::renderer::TONEMAP_UNIFORM_BYTES as usize,
            "WGSL `struct Params` 的 uniform 字节数与 Rust 常量不一致"
        );
        assert_eq!(
            crate::renderer::TONEMAP_UNIFORM_FLOATS * 4,
            struct_bytes,
            "`TONEMAP_UNIFORM_FLOATS` 必须等于 WGSL 结构的字节数"
        );
    }
}
