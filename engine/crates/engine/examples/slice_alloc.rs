//! M92-07：垂直切片 `examples/game_slice` 的**每帧分配**基线。
//!
//! 用计数分配器把真实工程（arena 场景 + 玩家/守卫实体脚本 + 动态 HUD）跑起来，
//! 逐步统计 `run_script_steps(1)` 期间的分配次数/字节数。它覆盖 Lua → 物理 →
//! 动画 → 提取准备（含 `on_frame` 画 HUD）这一段；**不含** GPU 提交/驱动内部分配，
//! 那部分由 `--frame-profile` 的 host 分项记录。
//!
//! ```powershell
//! cargo run -p engine --example slice_alloc --release
//! slice_alloc_ok frames=600 warmup=120 alloc_count_per_frame mean=… max=… \
//!   alloc_bytes_per_frame mean=… max=… live_after_warmup_mb=… peak_mb=…
//! ```

use std::{
    alloc::{GlobalAlloc, Layout, System},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

struct CountingAllocator;

static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PEAK_BYTES: AtomicU64 = AtomicU64::new(0);

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
            let live = LIVE_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed)
                + layout.size() as u64;
            PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(pointer, layout, new_size) };
        if !next.is_null() {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
            let live = LIVE_BYTES.load(Ordering::Relaxed);
            let adjusted = live.saturating_sub(layout.size() as u64) + new_size as u64;
            LIVE_BYTES.store(adjusted, Ordering::Relaxed);
            PEAK_BYTES.fetch_max(adjusted, Ordering::Relaxed);
        }
        next
    }
}

fn project_root() -> PathBuf {
    rustlua_infra::games_dir()
        .join("examples")
        .join("game_slice")
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = project_root();
    let scene = rustlua_scene::scene::Scene::load(root.join("scenes/arena.scene"))?;
    let mut runtime = engine::host::RuntimeScene::from_scene(Some(&root), scene)?;
    let input = rustlua_input::input::InputSnapshot::default();
    let dt = 1.0 / 60.0;

    // 预热：资源装载、shader/字体缓存、首帧脚本初始化都不该算进"每帧分配"。
    for _ in 0..120 {
        runtime.run_script_steps(1, dt, &input)?;
    }
    let live_after_warmup = LIVE_BYTES.load(Ordering::Relaxed);

    const FRAMES: u64 = 600;
    let mut count_sum = 0_u64;
    let mut count_max = 0_u64;
    let mut bytes_sum = 0_u64;
    let mut bytes_max = 0_u64;
    let started = Instant::now();
    for _ in 0..FRAMES {
        let count_before = ALLOC_COUNT.load(Ordering::Relaxed);
        let bytes_before = ALLOC_BYTES.load(Ordering::Relaxed);
        runtime.run_script_steps(1, dt, &input)?;
        let count = ALLOC_COUNT.load(Ordering::Relaxed) - count_before;
        let bytes = ALLOC_BYTES.load(Ordering::Relaxed) - bytes_before;
        count_sum += count;
        count_max = count_max.max(count);
        bytes_sum += bytes;
        bytes_max = bytes_max.max(bytes);
    }
    let elapsed = started.elapsed().as_secs_f64();
    let count_mean = count_sum / FRAMES;
    let bytes_mean = bytes_sum / FRAMES;
    println!(
        "slice_alloc_ok frames={FRAMES} warmup=120 \
         alloc_count_per_frame mean={count_mean} max={count_max} \
         alloc_bytes_per_frame mean={bytes_mean} max={bytes_max} \
         live_after_warmup_mb={:.2} peak_mb={:.2} \
         runtime_frame_ms_mean={:.3}",
        live_after_warmup as f64 / (1024.0 * 1024.0),
        PEAK_BYTES.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0),
        elapsed * 1000.0 / FRAMES as f64,
    );
    Ok(())
}
