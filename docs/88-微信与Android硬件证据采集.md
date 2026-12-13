# 微信与 Android 硬件证据采集手册（M90-02）

本文给出现有硬件证据链的**真实设备采集步骤**。在设备、系统版本、工具版本、产物哈希与原始报告齐备之前，`metrics/mobile-evidence.json` 必须保持 `blocked`；不得用软件渲染、模拟器或静态闭包冒充真机通过。

> **分档与到期**：平台结论以 [docs/89](89-平台证据矩阵与真机分档.md) 和
> `metrics/platform-evidence.json` 为准。E0–E4 分别是产物存在、静态闭包、软件启动、
> 硬件呈现、真机交互；`devtools-simulator`/`software-adapter` 的 scope 上限是 E2，
> 只有 `physical-device` 才能到 E4。微信按用户 2026-12-13 裁定采用 DevTools 模拟器口径，
> 因此登记 `status=ok` 但 `tier=E2`；这不是物理真机通过。Android 仍 `blocked`/E0。

## 1. 通用规则

1. **先固定产物**：记录发布包/APK 的 SHA256，后续截图、日志、报告都对应同一份哈希。
2. **记录环境**：设备型号、OS 版本、微信版本或 Android API Level、构建工具版本、采集日期与操作者。
3. **保留原始证据**：日志、截图、录屏与运行时报告保存在 `artifacts/logs/mobile/<平台>-<日期>/`，不要只留结论文字。
4. **覆盖行为**：至少验证 boot、场景切换、输入、绘制、存档；每一步都要有可核对读数。
5. **更新登记**：只有证据齐全后才把对应平台改为 `ok`；`blocked` 也必须保留至少一条静态/环境证据路径。
6. **本地复核**：持有原始证据的机器上运行 `node scripts/verify/check-hardware-evidence-paths.mjs`，核对登记路径与实际文件、Web bundle/截图 SHA256 一致；`--self-test` 用正反两例证明缺文件/哈希不符会判红。

## 2. 微信真机

### 2.1 构建与哈希

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/package.ps1 -ProjectRoot examples/game_api -Platform wechat-minigame -SelfTest
Get-FileHash -Algorithm SHA256 examples/game_api/builds/wechat-minigame/launcher/pack-wasm/game_web_bg.wasm
```

同时记录 `launcher/` 的代码包文件清单与 `pack.json`，确保真机加载的是同一份发布产物。

### 2.2 真机步骤

1. 在微信开发者工具中导入 `launcher/`，选择真实 iOS/Android 设备。
2. 记录设备型号、系统版本、微信版本与开发者工具版本。
3. 启动游戏，确认 boot 完成、首屏有真实绘制；保存启动日志与截图。
4. 至少完成一次场景切换、一次键盘/触摸输入、一次绘制变化、一次存档写入与重读。
5. 保存调试日志、关键截图或录屏，以及每一步的运行时读数。

### 2.3 登记字段

`metrics/mobile-evidence.json` 的 `wechat.evidence` 必须包含：

- `device`
- `os`
- `wechat_version`
- `bundle_sha256`
- `runtime_report`

## 3. Android 真机

### 3.1 安装工具链并构建

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/install-android-toolchain.ps1 -InstallRoot D:/tools/android -AcceptAndroidLicenses
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/package-android.ps1 -ProjectRoot examples/game_api -ApplicationId com.rustlua.game
```

构建完成后记录 APK 路径与 SHA256：

```powershell
Get-FileHash -Algorithm SHA256 <导出的 APK>
```

### 3.2 真机步骤

1. 用 USB 连接 Android 设备，执行 `adb devices` 确认设备已授权。
2. 安装 APK：`adb install -r <导出的 APK>`。
3. 启动应用，记录设备型号、Android 版本/API Level 与 APK 哈希。
4. 验证 boot、场景切换、触摸输入、绘制与存档；保存 `adb logcat`、截图或录屏。
5. 将原始报告放进 `artifacts/logs/mobile/android-<日期>/`。

### 3.3 登记字段

`metrics/mobile-evidence.json` 的 `android.evidence` 必须包含：

- `device`
- `os`
- `apk_sha256`
- `install_run_report`

## 4. 登记示例（占位符，不可直接提交）

```json
{
  "wechat": {
    "status": "ok",
    "required_evidence": ["device", "os", "wechat_version", "bundle_sha256", "runtime_report"],
    "evidence": {
      "device": "<设备型号>",
      "os": "<系统版本>",
      "wechat_version": "<微信版本>",
      "bundle_sha256": "<64 位 SHA256>",
      "runtime_report": "artifacts/logs/mobile/wechat-<日期>/runtime-report.md"
    }
  },
  "android": {
    "status": "ok",
    "required_evidence": ["device", "os", "apk_sha256", "install_run_report"],
    "evidence": {
      "device": "<设备型号>",
      "os": "Android <版本/API Level>",
      "apk_sha256": "<64 位 SHA256>",
      "install_run_report": "artifacts/logs/mobile/android-<日期>/install-run-report.md"
    }
  }
}
```

只有占位符全部替换为真实值、原始报告可打开且本地路径/哈希审计通过后，才能把对应平台改为 `ok`。

## 5. 当前状态

- WebGL2：已登记 E3（本机 headless Edge 159 / Intel Iris Xe 的 boot、`gpu=presented`、
  `draws=3 tris=2948` 与截图），见 `metrics/web-evidence.json`；CI 托管 runner 仍需
  自托管 GPU runner 复跑，软件适配器不算硬件证据。
- 微信：按用户 2026-12-13 裁定采用 DevTools 模拟器口径，`metrics/mobile-evidence.json`
  为 `ok`、矩阵为 `tier=E2`（`scope=devtools-simulator`）。2026-12-13 23:12 用本机
  微信开发者工具 2.02.2608070 / 基础库 2.32.3 复验：boot 到 API Showcase，点击 `2D Core`
  完成场景切换与绘制，DevTools Console 读数 `0 errors / 8 warnings`（warning 已原样登记）；
  wasm 哈希 `ac08f1…17d5` 与发布包一致。物理真机的触摸、存档/音频路由、设备性能与分包配额
  仍未验证，因此**不是** E3/E4。
- Android：按用户 2026-12-13 要求本轮先跳过；缺 SDK/NDK/Gradle/cargo-ndk 与连接设备，
  保持 `blocked`/E0、`review_by=2027-03-31`，不把“跳过”写成通过。
- Windows 桌面：本机 RTX 3060 Laptop / Vulkan 已取得 E3（boot/present/2D 与 3D 截图），
  见 `metrics/desktop-evidence.json`；物理输入与存档（E4）未取证。
