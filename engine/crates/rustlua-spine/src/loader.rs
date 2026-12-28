//! 从 `.spine` 清单加载 `SpinePlayer`（M92-10 G01）。
//!
//! 这是 `.scene` 装配（`SpineSkeleton` applier）与运行期换骨骼
//! （[`crate::spine_lua`] 的 `spine.set_data`）**唯一**的资源加载实现：
//! 清单解析、骨骼/图集读盘、atlas 页目录解析都只在这里写一次，
//! 避免运行期换骨与场景装配分叉（G02/G10 同源原则的延续）。
//!
//! 本模块是 `rustlua-spine` 里除 `snapshot` 外唯一读工程文件的入口，
//! 统一经 [`rustlua_infra::vfs::read_resource`] 以保证 provider 优先级与解码一致。

use std::path::Path;

use crate::{SpineData, SpineManifest, SpinePlayer, SpineSkeletonComponent};

/// 读一份 UTF-8 文本资源；非 UTF-8 转成带路径的 IO 错误。
fn read_text(path: &Path) -> std::io::Result<String> {
    rustlua_infra::vfs::read_resource(path).and_then(|bytes| {
        String::from_utf8(bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    })
}

/// 从 `.spine` 清单装配一个 `SpinePlayer`。
///
/// 清单（[`SpineManifest`]）引用三样东西：`.skel`/`.json` 骨骼、`.spineatlas`
/// 图集文本、若干页 PNG。骨架与图集在这里读进内存，之后由 `SpineData` 持有不可变数据，
/// 同一份骨架的多个实体共享它、各自持有独立骨架实例。
///
/// 任何一步失败都返回带具体路径的 `Err`，由调用方转成 `api_error` / applier 错误；
/// 绝不用"保留旧骨骼"冒充成功（G01 验收）。
pub fn load_spine_player(
    root: &Path,
    component: &SpineSkeletonComponent,
) -> Result<SpinePlayer, String> {
    let manifest_path = root.join(&component.data);
    let manifest_text = read_text(&manifest_path).map_err(|error| {
        format!(
            "SpineSkeleton failed to read manifest {}: {error}",
            component.data
        )
    })?;
    let manifest = SpineManifest::parse(&manifest_text)
        .map_err(|error| format!("invalid .spine manifest {}: {error}", component.data))?;

    let skeleton_path = root.join(&manifest.skeleton);
    let skeleton_bytes = rustlua_infra::vfs::read_resource(&skeleton_path).map_err(|error| {
        format!(
            "SpineSkeleton failed to read skeleton {}: {error}",
            manifest.skeleton
        )
    })?;
    // `.skel` 是 Spine 的二进制导出，`.json` 是文本导出；两者只有同一份清单里的
    // `skeleton` 字段能区分，因此按扩展名判定而不是嗅探字节。
    let binary = manifest
        .skeleton
        .rsplit('.')
        .next()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("skel"));

    let atlas_path = root.join(&manifest.atlas);
    let atlas_text = read_text(&atlas_path).map_err(|error| {
        format!(
            "SpineSkeleton failed to read atlas {}: {error}",
            manifest.atlas
        )
    })?;

    // atlas 里的页名是相对 atlas 文件的，必须带上它所在目录，否则页会被当成工程根下的
    // 同名文件（恰好存在时静默贴错图）。
    let atlas_dir = Path::new(&manifest.atlas)
        .parent()
        .and_then(|parent| parent.to_str())
        .unwrap_or("");
    let data = SpineData::from_bytes(
        &skeleton_bytes,
        binary,
        &atlas_text,
        &manifest.spine_version,
        atlas_dir,
    )
    .map_err(|error| format!("invalid spine skeleton {}: {error}", manifest.skeleton))?;
    data.instantiate(component)
        .map_err(|error| format!("cannot instantiate {}: {error}", component.data))
}
