# PUBGAutoRec (`alpha0.1`)

> **版本 / Version**: `alpha0.1` (`0.1.0-alpha.1`) · **平台 / Target**: Windows 10 / 11 (x64) 绿色便携版（免安装、免登录、免 VPN） · **更新日志**: [CHANGELOG.md](./CHANGELOG.md)

**PUBGAutoRec** 是一款专为绝地求生（PUBG）网吧与本地环境设计的**纯离线、免账号、轻量化**自动录屏与高光/下饭剪辑工作台。它通过官方签名便携版 **OBS Studio `30.2.3`** 后台低损耗录屏，在每局结束后自动解析本地 `Demos` 回放事件完成秒级无损粗剪，并在校验通过后自动清理整局缓存大原片，彻底摆脱 PUBG 仅保留 20 盘回放的限制与网吧磁盘空间压力。

*Offline, login-free portable Windows recorder and Outplayed-style sparse-timeline highlight/fail clip editor for PUBG, powered by Rust + Tauri v2 + React 19 + slimmed portable OBS `30.2.3` + FFmpeg.*

---

## 下载说明（3 个便携包版本）

前往 GitHub Releases 按需下载对应压缩包：

| 文件名 | 包含内容 | 适用场景 |
| :--- | :--- | :--- |
| `PUBGAutoRec-alpha0.1-win-x64-portable-full.zip` | 主程序 + FFmpeg + 精简 OBS `30.2.3` | 首次使用 / 网吧一步解压即用（推荐） |
| `PUBGAutoRec-alpha0.1-win-x64-portable-lite.zip` | 主程序 + FFmpeg（不含 OBS） | 已有精简 OBS / 后续版本轻量覆盖升级 / 或自带 OBS 连接 `127.0.0.1:44551` |
| `PUBGAutoRec-obs-30.2.3-slim-win-x64.zip` | 本项目精简预配置版 OBS `30.2.3`（顶层 `obs-portable/`） | 与轻量包解压至同一目录即可合并为完整便携环境，无需重复下载 |

- **合并使用**：将 `portable-lite` 与 `obs-30.2.3-slim` 解压到**同一个文件夹**即可得到与 `portable-full` 完全一致的目录结构；后续升级主程序时只需覆盖 `portable-lite`，无需重复下载 OBS。
- **完整性校验（`SHA256SUMS.txt`）**：每次发布均附带 `SHA256SUMS.txt`（标准小写 `<sha256>  <filename>` 格式）。下载后可在 PowerShell 中核对哈希值：
  ```powershell
  Get-FileHash .\PUBGAutoRec-alpha0.1-win-x64-portable-full.zip -Algorithm SHA256
  ```

---

## 核心特性 / Key Features

- **纯离线绿色便携**：免账号、免 VPN，解压至 U 盘或本地目录即用；配置全部保存在根目录 `config.json`，换机遇到盘符或水印图失效时自动回退默认路径，不崩溃。
- **高光 + 下饭事件全覆盖**：自动解析 `%LocalAppData%\TslGame\Saved\Demos`，捕获击倒（`knockout`）、击杀（`kill`）、被击倒（`knocked`，含自伤）、阵亡（`death`，含自雷/摔死/毒死）；支持全局热键 **`F8`** 手动标记，局前 TDM/街机打的 `F8` 也会单独归档为 `*_Manual_0K` 不丢失。
- **秒级无损粗剪与零破坏清理**：基于 `ffmpeg -c copy` 与 `1s` 关键帧间隔无损粗剪，事件持久化到独立 `events.json`；仅当全部片段均存在、非空且写入成功后才清理缓存原片，并提供 45 分钟空闲缓存分段滚动保护。
- **Outplayed 风格稀疏时间轴 & 跨局合集**：无素材区变黑不可操作、有素材区高亮可缩放筛选与拖动精剪；「合集」页支持跨局排序与独立精剪草稿（`_montage_draft.json`），不修改原对局；「文件夹」页支持快捷管理目录与预览已导出成片。
- **自定义水印与硬件加速导出**：支持文字水印（自动探测系统中文字体防乱码）或 PNG/WebP 图片水印（实时预览 + 可一键复制至 `./assets/` 随身携带），导出优先 `h264_nvenc` 并无缝回退 `libx264`。
- **反作弊合规**：绝不读取 `TslGame.exe` 内存、绝不自研注入 DLL；仅读取本地 `Demos` 文件，录屏完全交给官方签名的 OBS Studio `30.2.3`。

---

## 网吧便携快速上手 / Portable Quick Start

1. **下载并解压**：首次使用推荐下载 `PUBGAutoRec-alpha0.1-win-x64-portable-full.zip` 解压到 U 盘或本地硬盘任意目录（或将 `portable-lite` 与 `obs-30.2.3-slim` 解压到同一目录）。
2. **开启游戏回放**：启动 PUBG，在游戏设置中确认已开启 **回放录制（Replay）**。
3. **运行主程序**：双击 `PUBGAutoRec.exe`：
   - 程序会自动以便携隔离模式静默拉起内置精简 OBS `30.2.3`（`--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 端口 `127.0.0.1:44551`，`1s` 关键帧），按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动选编码器。
   - 检测到 `TslGame.exe` 运行即自动开录，也可点击左侧栏 **OBS 状态点** 手动启停；游戏中随时按 **`F8`**（可在设置中修改）手动标记瞬间。
   - 若个别机器游戏捕获黑屏，在「设置 → 录制与热键」中切换为 **显示器捕获（Display Capture）** 即可。
4. **筛选与导出**：每局结束后约 2–5 秒自动无损粗剪入库；下机前在「素材库」或「合集」中勾选片段、微调起止时间与水印，点击 **合成导出 MP4** 输出到 `./exports/`。

---

## 便携包目录结构 / Directory Layout

```text
PUBGAutoRec/
├── PUBGAutoRec.exe              # 主程序 (Tauri v2, ~6-8 MB)
├── config.json                  # 便携配置文件（首次启动自动生成）
├── bin/
│   └── ffmpeg.exe               # 单文件 FFmpeg（粗剪 / 拼接 / 水印 / 探测）
├── obs-portable/                # 精简 OBS Studio 30.2.3 便携运行时（lite 包不含，obs 包顶层即为此目录）
│   ├── portable_mode.txt        # 强制 OBS 便携隔离模式标记
│   ├── bin/64bit/obs64.exe
│   └── config/obs-studio/
│       ├── global.ini
│       ├── basic/profiles/PUBGAutoRec/basic.ini
│       ├── basic/scenes/PUBGAutoRec.json
│       └── plugin_config/obs-websocket/config.json
├── cache/                       # 整局缓存原片（粗剪校验通过后自动清理）
├── clips/                       # 按对局归档的粗剪 MP4、events.json 与 _montage_draft.json
├── exports/                     # 最终合成导出的 MP4 成片
└── assets/                      # （可选）复制到便携目录的自定义图片水印
```

---

## 本地开发与打包 / Local Development & Packaging

### 环境要求

- **Rust** `>= 1.85` (stable)
- **Node.js** `22` & **pnpm** `12`
- **FFmpeg**（Linux 上运行 `ffmpeg` 集成测试需要；Windows 打包脚本会自动下载）
- **Windows 10 (1903+) / 11 x64**（编译和运行桌面端，依赖系统内置 Edge WebView2）

### 常用开发与测试命令

```bash
# 安装前端依赖
pnpm install

# 运行跨平台 Rust 核心引擎测试（Linux & Windows）
cargo test -p pubgautorec-core

# 运行前端单元测试、类型检查与生产构建
pnpm test
pnpm exec tsc --noEmit
pnpm build

# 启动本地 Tauri 桌面开发模式（Windows）
pnpm tauri dev

# Windows: 运行完整 Rust workspace 测试并编译无安装包 Release 可执行文件
cargo test --workspace
pnpm exec tauri build --no-bundle
```

### Windows 便携打包命令

使用 `scripts/package-portable.ps1` 按 `-Variant` 参数生成对应便携包与 `SHA256SUMS.txt`（支持 `all`、`full`、`lite`、`obs`，默认为 `all`；可选 `-OutputDir` 指定输出目录）：

```powershell
# 一次生成全部 3 个便携包 + SHA256SUMS.txt
pwsh -File scripts/package-portable.ps1 -Version alpha0.1 -Variant all

# 仅生成全量便携包 (PUBGAutoRec-alpha0.1-win-x64-portable-full.zip)
pwsh -File scripts/package-portable.ps1 -Version alpha0.1 -Variant full

# 仅生成无 OBS 轻量包 (PUBGAutoRec-alpha0.1-win-x64-portable-lite.zip，跳过 OBS 下载)
pwsh -File scripts/package-portable.ps1 -Version alpha0.1 -Variant lite

# 仅生成独立精简 OBS 30.2.3 包 (PUBGAutoRec-obs-30.2.3-slim-win-x64.zip，跳过主程序与 FFmpeg)
pwsh -File scripts/package-portable.ps1 -Version alpha0.1 -Variant obs
```

### GitHub Actions CI

[`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) 在推送到 `main`、发起 PR、手动触发或推送 `v*` / `alpha*` 标签时自动运行：
1. **`test` (`ubuntu-latest`)**：执行 `cargo test -p pubgautorec-core` 与 `pnpm test && pnpm exec tsc --noEmit && pnpm build`。
2. **`build-windows-portable` (`windows-latest`)**：编译 `PUBGAutoRec.exe`，运行 `scripts/package-portable.ps1 -Variant all` 生成 3 个便携包与 `SHA256SUMS.txt` 并上传 Artifact；推送 `v*` / `alpha*` 标签时自动创建并附加至 GitHub Release。

---

## 更新日志 / Changelog

完整的版本变更记录请参阅 [CHANGELOG.md](./CHANGELOG.md)。
