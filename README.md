# PUBGAutoRec (`alpha0.1`)

> **版本 / Version**: `alpha0.1` (`0.1.0-alpha.1`) · **平台 / Target**: Windows 10 / 11 (x64) 绿色便携版（解压即用、免登录、免 VPN）

**PUBGAutoRec** 是一款专为绝地求生（PUBG）网吧与本地环境设计的**纯离线、免账号、轻量化**自动录屏与高光/下饭剪辑工作台。它通过官方签名便携版 **OBS Studio `30.2.3`** 后台低损耗录屏，在每局结束后自动解析本地 `Demos` 回放事件完成秒级无损粗剪，并在校验成功后立刻清理整局缓存大原片，彻底摆脱 PUBG 仅保留 20 盘回放的限制与网吧磁盘空间压力。

**PUBGAutoRec** is a lightweight, 100% offline, login-free portable Windows recorder and Outplayed-style sparse-timeline highlight/fail clip editor for PUBG. Built with Rust + Tauri v2 + React 19, it pairs a slimmed portable **OBS Studio `30.2.3`** with FFmpeg for automatic post-match lossless rough-cutting, verified cache cleanup, cross-match montages, and custom text/image watermarks.

---

## 核心特性 / Key Features

- **100% 纯离线绿色便携 / Fully Offline & Portable**：无需登录账号、无需 VPN，解压至 U 盘或网吧本地目录即可运行；全部配置保存在程序根目录 `config.json`。当上次配置的绝对目录或水印图在新机器盘符不存在时自动回退至程序根目录默认路径，不崩溃。
- **高光 + 下饭事件全覆盖 / Highlight & Fail Coverage**：自动解析 `%LocalAppData%\TslGame\Saved\Demos`，捕获自己击倒（`knockout`）、击杀（`kill`）、被击倒（`knocked`，含自伤）、阵亡（`death`，含自雷/摔死/毒死），并支持全局热键 **`F8`** 手动标记喜剧瞬间（局前 TDM/街机打的 `F8` 也会单独归档为 `*_Manual_0K` 不丢失）。
- **秒级无损粗剪与安全清理 / Lossless Rough-Cut & Verified Cleanup**：使用 `ffmpeg -c copy` 配合 `1s` 关键帧间隔无损粗剪，写入独立 `events.json`；**仅当全部片段均非空且校验通过后**才删除整局缓存原片，并提供 45 分钟空闲缓存分段滚动保护。
- **Outplayed 风格稀疏时间轴 & 跨局合集 / Sparse Timeline & Cross-Match Montage**：无素材区变黑不可操作、有素材区高亮可拖动微调精剪与事件筛选；「合集」页支持跨局排序与独立精剪草稿（`_montage_draft.json`），不污染原对局。
- **自定义水印与硬件加速导出 / Custom Watermark & HW Export**：支持文字水印（自动探测系统中文字体）或 PNG/WebP 图片水印（实时预览 + 可复制到 `./assets/` 随身携带），导出优先 `h264_nvenc` 并自动回退 `libx264`。
- **绝对反作弊合规 / Anti-Cheat Safe**：绝不读取 `TslGame.exe` 内存、绝不自研注入 DLL；仅读取本地 `Demos` 磁盘文件，录屏完全交给官方签名的 OBS Studio `30.2.3`。

---

## 网吧便携快速上手 / Portable Quick Start

1. 从 GitHub Releases 下载 **`PUBGAutoRec-alpha0.1-win-x64-portable.zip`**（约 110–140 MB），解压到 U 盘或本地硬盘任意目录（无需安装）。
2. 启动 PUBG，在游戏设置中确认已开启 **回放录制（Replay）**。
3. 双击运行 **`PUBGAutoRec.exe`**：
   - 程序会自动以便携隔离模式静默拉起内置精简版 **OBS Studio `30.2.3`**（启动参数 `--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 监听独立端口 `127.0.0.1:44551`，关键帧间隔 `1s`），并按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动选择最佳编码器。
   - 检测到 `TslGame.exe` 运行后自动开始录屏；也可点击左下角或顶栏的 **OBS 状态点** 手动启停录制。
   - 游戏过程中按 **`F8`**（可在设置中修改）可随时手动标记精彩或下饭操作。
   - 若遇到个别网吧系统游戏捕获黑屏，在「设置 → 录制与热键」中将捕获模式切换为 **显示器捕获（Display Capture）** 即可。
4. 每局结束后约 2–5 秒自动完成无损粗剪并入库；下机前在「素材库」或「合集」中勾选片段、微调起止时间，点击 **合成导出 MP4** 输出至 `./exports/`。

---

## 便携包目录结构 / Portable Directory Layout

```text
PUBGAutoRec/
├── PUBGAutoRec.exe              # 主程序 (Tauri v2, ~6-8 MB)
├── config.json                  # 便携配置文件（首次启动自动生成）
├── bin/
│   └── ffmpeg.exe               # 单文件 FFmpeg（粗剪 / 拼接 / 水印 / 媒体探测）
├── obs-portable/                # 精简官方 OBS Studio 30.2.3 便携运行时
│   ├── portable_mode.txt        # 强制 OBS 便携隔离模式标记
│   ├── bin/64bit/obs64.exe
│   └── config/obs-studio/
│       ├── global.ini
│       ├── basic/profiles/PUBGAutoRec/basic.ini
│       ├── basic/scenes/PUBGAutoRec.json
│       └── plugin_config/obs-websocket/config.json
├── cache/                       # 整局缓存原片（粗剪校验成功后自动清理）
├── clips/                       # 按对局归档的粗剪 MP4、events.json 及 _montage_draft.json
├── exports/                     # 最终合成导出的 MP4 成片
└── assets/                      # （可选）复制到便携目录的自定义图片水印
```

---

## 本地开发与构建 / Local Development & Build

### 环境要求 / Prerequisites

- **Rust** `>= 1.85` (stable)
- **Node.js** `22` & **pnpm** `12`
- **FFmpeg**（Linux 上用于运行 `ffmpeg` 集成测试；Windows 打包脚本会自动下载）
- **Windows 10 (1903+) / 11 x64**（编译与运行 Windows 桌面端；依赖系统内置 Edge WebView2）

### 常用命令 / Commands

```bash
# 安装前端依赖 / Install frontend dependencies
pnpm install

# 运行纯 Rust 核心引擎测试 / Run platform-independent Rust core tests (Linux & Windows)
cargo test -p pubgautorec-core

# 运行前端单元测试、类型检查与生产构建 / Run frontend tests, typecheck & build
pnpm test
pnpm exec tsc --noEmit
pnpm build

# 启动本地 Tauri 开发窗口 / Start Tauri desktop dev mode
pnpm tauri dev

# Windows: 运行完整 Rust workspace 测试并编译无安装包 Release 程序
cargo test --workspace
pnpm exec tauri build --no-bundle

# Windows: 打包绿色便携版 ZIP (下载并精简 OBS 30.2.3 + 单文件 ffmpeg.exe)
pwsh -File scripts/package-portable.ps1 -Version alpha0.1
# 产物 / Output: PUBGAutoRec-alpha0.1-win-x64-portable.zip (< 180 MB)
```

### 自动化构建 / GitHub Actions CI

[`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) 在每次推送到 `main`、发起 PR、手动触发或推送 `v*` / `alpha*` 标签时自动执行：
1. **`test` (`ubuntu-latest`)**：运行 `cargo test -p pubgautorec-core` 与 `pnpm test && pnpm exec tsc --noEmit && pnpm build`。
2. **`build-windows-portable` (`windows-latest`)**：编译 `PUBGAutoRec.exe`，执行 `scripts/package-portable.ps1 -Version alpha0.1` 生成并上传 `PUBGAutoRec-alpha0.1-win-x64-portable.zip` Artifact；当推送 `v*` 或 `alpha*` 标签时自动发布并附加到 GitHub Release。
