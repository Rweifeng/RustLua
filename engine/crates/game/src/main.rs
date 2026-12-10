// Windows: this is a GUI app; do not spawn a console window when launched directly.
#![cfg_attr(windows, windows_subsystem = "windows")]

/// 运行器线程栈大小。
///
/// 为什么需要它：Windows 的**主线程**栈默认只有 1 MiB，而 wgpu 27 的 DX12 后端在设备/管线创建期
/// 会走较深的递归（着色器校验、绑定组推导等）。同一台机器上 `examples/game_api` 与本工程都会
/// 在"窗口已建、启动画面已画、GPU 初始化"这一步直接 `has overflowed its stack`，且没有任何 Rust
/// panic 日志——这是栈空间不足，不是代码里真有 panic。
///
/// 修法：在**非 Apple 平台**（winit 只要求 macOS/iOS/Android 的 EventLoop 在主线程）把运行器放到
/// 64 MiB 栈的线程上执行；Apple 平台保持原来的主线程路径。`RUSTLUA_GAME_STACK_MB` 可覆盖档位，
/// 便于把"需要多大栈"做成可复现的读数而不是拍脑袋常量。
const DEFAULT_STACK_MEGABYTES: usize = 64;

fn stack_megabytes() -> usize {
    std::env::var("RUSTLUA_GAME_STACK_MB")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| (1..=1024).contains(value))
        .unwrap_or(DEFAULT_STACK_MEGABYTES)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // winit 0.30 只在 macOS / iOS / Android 上要求 EventLoop 在主线程创建；其余平台可以放到
    // 自建线程上，从而使用我们指定的栈大小。
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
    {
        game::run_desktop()
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
    {
        let stack_bytes = stack_megabytes().saturating_mul(1024 * 1024);
        let runner = std::thread::Builder::new()
            .name("rustlua-game".to_owned())
            .stack_size(stack_bytes)
            // `Box<dyn Error>` 不是 Send：线程内先把错误转成字符串，跨线程后再装箱重建。
            .spawn(|| game::run_desktop().map_err(|error| error.to_string()))?;
        match runner.join() {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => {
                Err(Box::new(std::io::Error::other(message)) as Box<dyn std::error::Error>)
            }
            // 运行器线程 panic：把 payload 重新抛回主线程，保持原有崩溃行为与退出码。
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}
