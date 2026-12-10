# RUSTLUA 启动画面：配色、字体与 icon 底板

这组方案重做三件事：**背景底板、字体系统、icon 底板**。齿轮 + 月亮图形本身保留，但 icon 不再固定用原来的深蓝底，而是按每个方向重新配色，并加入轻微渐变和顶部高光。

## 文件

- `board.png` — 五版总览（1760 × 1710）
- `icons-tinted.png` — 原版 icon + 五版新 icon 底板对照（1760 × 560）
- `01-type-options.png` — 01 的四个字体加强方向（1760 × 1710）
- `engine-splash-preview.png` — 引擎横竖两版总览（1600 × 900）
- `preview/01_nocturne.png` … `preview/05_bordeaux.png` — 1280 × 720 预览
- `out/01_nocturne.png` … `out/05_bordeaux.png` — 2560 × 1440 母版
- `preview/type/01a…01d` — 01 字体备选的 1280 × 720 预览
- `out/type/01a…01d` — 01 字体备选的 2560 × 1440 母版
- `preview/engine/` / `out/engine/` — 引擎横竖版的预览与竖版 2× 母版
- `generate.py` — 可复现的生成脚本（含 icon 重上色）
- `make_board.py` — 总览板生成脚本
- `make_icons.py` — icon 底板对照板生成脚本
- `make_type_study.py` — 01 字体备选生成脚本
- `make_type_board.py` — 01 字体对照板生成脚本
- `make_engine_splash.py` — 引擎横竖版安装与 `--check`
- `make_engine_board.py` — 引擎横竖版总览板生成脚本
- `palettes.json` — 色值摘要

## Icon 底板

| # | 方向 | icon 底板渐变 | 顶部高光 |
|---|------|---------------|----------|
| 01 | **Nocturne** | `#2B1C13 → #180F0A` 烟草棕黑 | `#C07A4C` 铜 |
| 02 | **Alabaster** | `#3A2A20 → #271C15` 深可可 | `#D9B892` 香槟 |
| 03 | **Verdigris** | `#18342A → #0C1D17` 深墨绿 | `#C38B59` 黄铜 |
| 04 | **Graphite** | `#22282D → #121619` 深石墨 | `#A7B2B8` 钢灰 |
| 05 | **Bordeaux** | `#301519 → #190A0D` 黑酒红 | `#C48A58` 古铜 |

做法不是给 icon 盖一个色块：原图只有三种实色（深蓝底、橙色齿轮、奶油月牙），脚本把前景从旧底里解混出来，再重新合成到新底板上。所以齿轮和月牙的边缘、圆角、比例都没有变，只有底板颜色和材质变了。顶部高光只走图标上缘约 58% 并向下渐隐，像一道很薄的漆面反光，不是描边。

## 五个方向

| # | 方向 | 背景 | 主字 | 强调色 | 适合场景 |
|---|------|------|------|--------|----------|
| 01 | **Nocturne** | `#17120F → #060505` 暖黑 | `#F2E8D9` 象牙白 / Bodoni Moda | `#C07A4C` 铜 | 默认启动页、偏电影感 |
| 02 | **Alabaster** | `#FAF5EC → #E7DCCB` 象牙纸 | `#211B15` 深墨 / Bodoni Moda | `#B76B40` 赤陶 | 浅色界面、印刷/编辑感 |
| 03 | **Verdigris** | `#18271F → #070E0B` 墨绿 | `#EDE3D1` 香槟白 / Cormorant Garamond | `#C38B59` 黄铜 | RPG、奇幻、世界观叙事 |
| 04 | **Graphite** | `#1B2024 → #090B0D` 石墨 | `#F2F2EE` 铂金白 / Manrope | `#C9875D` 铜 | 现代、工具感、技术品牌 |
| 05 | **Bordeaux** | `#2A171B → #10090B` 酒红 | `#EBDCCA` 香槟 / Cinzel | `#C48A58` 古铜 | 剧情向、发布会、收藏感 |

## 01 字体加强版

01 的配色和 icon 保留，只把主字从原来的 `Bodoni Moda 450 / 84px / 字距 .14` 换成四个更清楚的方向。主字颜色统一提到 `#F7EFE3`，副标题同步加到 `12px / 600 / #B3A18C`。

| 编号 | 字体 | 字号 / 字重 | 字距 | 特点 |
|------|------|-------------|------|------|
| A | Bodoni Moda | 86px / 600 | .10 | 最接近原方向，只把细线加厚、字距收紧 |
| B | Cormorant Garamond | 96px / 600 | .09 | **推荐**：更实、更清楚，仍保留古典温度 |
| C | Cinzel | 78px / 500 | .16 | 最强、最有权威感，像电影片头 |
| D | Manrope | 80px / 300 | .25 | 笔画最均匀，远距离最清楚，最现代 |

实际对比看 `01-type-options.png`。左上角 `00` 是当前版本，右上角开始是 A–D。推荐 **B**：它既解决了“字太虚”的问题，又没有把 01 的暖黑/铜色气质破坏掉。若想更强势选 C；若想保留原来的 Didone 气质选 A；若想最现代选 D。

## 引擎接入

01B 已替换进引擎内置启动图：

- `engine/assets/engine_splash.png` — 1280 × 720 横版
- `engine/assets/engine_splash_portrait.png` — 720 × 1280 竖版

`engine/crates/game/src/splash.rs` 按设计尺寸方向二选一，再按 contain 几何缩放到实际窗口，所以两张都按精确设计尺寸输出，不裁切。`make_engine_splash.py` 负责安装，`--check` 会复算并逐字节校验两张图。

`engine/tools/gen_engine_icon.py` 现在只负责 icon/ICO/预览，不再生成 splash，避免重跑图标脚本时把 01B 覆盖回旧版。

窗口/任务栏图标也已同步为 01B 烟草棕黑底板：

- `engine/assets/engine_icon.png` — 256 × 256 窗口图标
- `engine/assets/engine_icon.ico` — 16/24/32/48/256 多尺寸文件图标
- `engine/assets/engine_icon_preview.png` — 明暗底 × 五档尺寸目验表

`gen_engine_icon.py --check` 三张图标逐字节通过；`check_exe_icon.py` 也从 `game.exe` 里读回 `RT_GROUP_ICON` 并对上了新的 ICO。

## 设计逻辑

- **统一锚点**：齿轮的橙色和月牙的奶油色不变；每个方向只改 icon 底板，并让底板顶部高光与页面细线用同一支铜/黄铜/钢灰色。
- **背景不是纯色**：每版都有低对比径向光、暗角和非常细的胶片颗粒，放大看有材质，缩小看仍是干净的整块色。
- **icon 不是贴上去的**：底色会根据背景深浅决定明度。Nocturne / Graphite 的底板比背景略深或略亮，Alabaster 用深可可压住画面，Verdigris / Bordeaux 用同色系深底把 icon 收进画面。
- **字体分层**：两版 Didone（Bodoni Moda）负责“时装/编辑”的高级感；Cormorant 负责古典温度；Manrope 负责克制的现代感；Cinzel 负责仪式感。主字实际使用 Bodoni Moda 450 / 500、Cormorant Garamond 300、Manrope 200、Cinzel 400。
- **字距**：`RUSTLUA` 全部做了大字距处理，`GAME ENGINE` 用更小字号 + 更宽字距，形成主次层级。
- **Bordeaux 的断线**：短横线中间留了 18px 缺口，主字整体左移 6px，避免和 icon 底部齿、T 字竖笔形成一条“假竖线”的视觉错觉。

## 推荐

- 如果只选一版做默认启动页：**01 Nocturne**，最稳，暖黑 + 烟草棕黑 icon 底板和橙色齿轮最协调。
- 如果想要更“贵”的浅色版本：**02 Alabaster**，深可可 icon 底板 + 香槟高光，在象牙纸上很像实体徽章。
- 如果 RUSTLUA 的调性偏奇幻/世界观：**03 Verdigris**。
- 如果想要更现代、去装饰：**04 Graphite**。
- 如果想要更强的仪式感：**05 Bordeaux**。

## 字体授权

页面使用的四款字体均来自 Google Fonts，采用 SIL Open Font License：

- [Bodoni Moda](https://fonts.google.com/specimen/Bodoni+Moda)
- [Cormorant Garamond](https://fonts.google.com/specimen/Cormorant+Garamond)
- [Manrope](https://fonts.google.com/specimen/Manrope)
- [Cinzel](https://fonts.google.com/specimen/Cinzel)

授权文件在 `fonts/*-OFL.txt`。

## 重新生成

```powershell
python design/splash/generate.py
python design/splash/make_board.py
python design/splash/make_icons.py
python design/splash/make_type_study.py
python design/splash/make_type_board.py
python design/splash/make_engine_splash.py
python design/splash/make_engine_splash.py --check
python design/splash/make_engine_board.py
```

`generate.py` 直接读取 `icon-source.png`，输出 2× 母版和 1280 × 720 预览；如果以后要调色，只需要改 `CFG` 里的 `bg`、`tile`、字号或字体。
