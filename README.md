# PUBGAutoRec (`alpha0.4`)

> **版本 / Version**: `alpha0.4` (`0.4.0-alpha.4`) · **平台 / Target**: Windows 10 (2004+) / 11 (x64) 绿色便携版（免安装、核心免登录、免 VPN，支持台式机、网吧与双显卡 Optimus/MUX 游戏本） · **插件协议**: [PLUGIN_PROTOCOL.md](./docs/PLUGIN_PROTOCOL.md) · **更新日志**: [CHANGELOG.md](./CHANGELOG.md)

**PUBGAutoRec** 是一款专为绝地求生（PUBG）网吧、台式机与双显卡游戏本设计的**纯离线本体、免账号、轻量化**自动录屏与高光/下饭剪辑工作台。它通过官方签名便携版 **OBS Studio `30.2.3`** 后台低损耗多音轨录屏（4 种捕获模式含 WGC 无注入、真实 DXGI + OBS 原生硬件编码器探测、零 CUDA 3D 竞争预设与显式双显卡独显偏好），启动时自动检查并开启 PUBG 回放录制，全面兼容 **PUBG `2612.x`** 本地 `Demos` 回放解析并内置防误删缓存铁律，每局结束后完成秒级无损粗剪并自动清理整局缓存大原片，彻底摆脱 PUBG 仅保留 20 盘回放的限制与磁盘空间压力；同时支持 Windows 系统托盘后台驻留、导出剔除麦克风/开黑语音音轨、一键导出内置 `agent.md` 的脱敏 `.zip` 诊断包、可选开放外置上传插件，以及支持国内加速镜像的一键安全在线更新。

*Offline-first, login-free portable Windows recorder and Outplayed-style sparse-timeline highlight/fail clip editor for PUBG — featuring 4 OBS capture modes (incl. injection-free WGC), real DXGI + OBS native hardware encoder probing with opt-in hybrid-GPU (Optimus) tuning, PUBG `2612.x` replay compatibility with anti-data-loss cache protection, multi-track audio exclusion, 1-click redacted Diagnostic ZIP export (`agent.md`), system tray residency, mirror-aware in-app self-updater, and an optional JSONL upload plugin ecosystem — powered by Rust + Tauri v2 + React 19 + slimmed portable OBS `30.2.3` + FFmpeg.*

---

## 下载说明（4 个便携包 + 独立单文件 `.exe`）

前往 GitHub Releases 按需下载对应文件：

| 文件名 | 包含内容 | 适用场景 |
| :--- | :--- | :--- |
| `PUBGAutoRec-alpha0.4-win-x64-portable-full.zip` | 主程序 + FFmpeg + 精简 OBS `30.2.3`（含 WGC/硬件探测/捕获钩子校验，预置空 `plugins/` 目录） | 首次使用 / 网吧一步解压即用（推荐） |
| `PUBGAutoRec-alpha0.4-win-x64-portable-lite.zip` | 主程序 + FFmpeg（不含 OBS 与插件） | 已有精简 OBS / 手动轻量覆盖升级 / 或自带 OBS 连接 `127.0.0.1:44551` |
| `PUBGAutoRec-obs-30.2.3-slim-win-x64.zip` | 本项目精简预配置版 OBS `30.2.3`（顶层 `obs-portable/`） | 与轻量包解压至同一目录即可合并为完整便携环境，无需重复下载 |
| `PUBGAutoRec-plugins-alpha0.4-win-x64.zip` | 4 个官方原生上传插件（顶层 `plugins/`：`webdav`、`pan115`、`bilibili`、`douyin-assist`） | （可选）需要导出后一键上传网盘或投稿时，与 `full` 或 `lite` 解压至同一目录合并使用 |
| `PUBGAutoRec-alpha0.4-win-x64.exe` | 独立单文件主程序（~6–8 MB） | 供应用内「设置 → 关于 → 一键更新」下载校验，也可直接覆盖旧版 `PUBGAutoRec.exe` 升级 |

- **合并使用与后续一键升级**：将 `portable-lite` 与 `obs-30.2.3-slim` 解压到**同一个文件夹**即可得到与 `portable-full` 完全一致的目录结构；如需上传功能，再将 `PUBGAutoRec-plugins-alpha0.4-win-x64.zip` 解压到**同一个文件夹**即可自动合并至 `./plugins/`。自 `alpha0.3` 起，后续版本可直接在软件内 **「设置 → 关于 → 一键更新并重启」** 仅下载 ~6–8 MB 独立 `.exe` 完成升级（支持 GitHub 官方与国内加速镜像），无需重新下载 OBS、FFmpeg 或重新配置插件。
- **完整性校验（`SHA256SUMS.txt`）**：每次发布均附带 `SHA256SUMS.txt`（覆盖全部 4 个便携 ZIP 与独立 `.exe` 共 5 项，标准小写 `<sha256>  <filename>` 格式）。下载后可在 PowerShell 中核对哈希值：
  ```powershell
  Get-FileHash .\PUBGAutoRec-alpha0.4-win-x64-portable-full.zip -Algorithm SHA256
  ```

---

## 核心特性 / Key Features

- **纯离线绿色便携**：主程序本身免账号、免 VPN，解压至 U 盘或本地目录即用；配置全部保存在根目录 `config.json`（向后兼容 `alpha0.1` – `alpha0.3`），换机遇到盘符、音频设备或水印图失效时自动温和回退默认路径/设备，不崩溃。
- **4 种 OBS 捕获模式免重启热切换 + 动态窗口/主屏发现**：
  - 支持 **游戏窗口（`Game`） / 全屏游戏（`GameFullscreen`） / 窗口捕获 · WGC 无注入（`WindowWgc`） / 显示器捕获（`Display`）** 4 种模式在同一场景内即切即用（非激活源自动隐藏零闲置开销）；
  - 经 `obs-websocket` v5 自动发现实时 PUBG 游戏窗口（兼容真实尾部空格、英文/中文客户端并自动清零启动期 `error_acquiring`）与主显示器 `monitor_id`（优先匹配原点 `@ 0,0` / 主显示器，彻底杜绝黑屏）；
  - 在「设置 → 录制与热键」直接枚举并分别指定「电脑音频设备」与「麦克风设备」，支持多音轨 MP4 录制（Track 1 全混音预览、Track 2 纯电脑声不含麦、Track 3 纯麦、可选 Win11 Track 4 纯 PUBG 游戏原声不含开黑队友语音），无损粗剪完整保留全部音轨，单局与合集导出按需选择 **「保留全部声音 / 剔除麦克风 / 纯游戏原声 / 静音」**。
- **真实 DXGI + OBS 原生硬件编码器探测、零 3D 竞争预设 & 双显卡（Optimus/MUX）优化**：
  - 通过 Windows DXGI 适配器枚举 + OBS `30.2.3` 原生探测程序（`obs-nvenc-test.exe` / `obs-amf-test.exe` / `obs-qsv-test.exe`）+ NVENC 黑名单，按 **`jim_nvenc -> h264_texture_amf -> obs_qsv11_v2 -> obs_x264`** 精准匹配真实硬件编码器；
  - 默认启用零 CUDA 3D 引擎竞争录制预设（NVENC `CQP 22`、`preset2: p3`、`multipass: disabled`、`psycho_aq: false`、`lookahead: false`、`bf: 0`、`keyint_sec: 2`）、`game_capture` `limit_framerate: true` 与 `PreviewEnabled=false`，大幅降低 1440p60 录制对游戏帧率的占用；
  - 双显卡游戏本自动只读诊断核显错配与 `NV_ENC_ERR_UNSUPPORTED_DEVICE` CUDA 软读回退，并提供绝不静默写注册表的显式一键独显偏好管理。
- **PUBG `2612.x` 回放全兼容、启动自检开启 & 防误删缓存铁律**：
  - 启动自动检查 `GameUserSettings.ini` 中的 `bUseClientReplay` 并无损开启（保留编码、换行、重复键与超长键位串，首次备份 `.pubgautorec.bak`；游戏中绝不写盘而是弹窗提醒并在退游后复检）；
  - 两阶段自然数值排序解析器全面兼容 PUBG `2612.x` 回放：择优终局 `ReplaySummary*`（解决 `ReplaySummary0` 全零存根锁死 `0K`）、支持 `DBNO*` / `groggy*` / `kill*` 与 Base64 明文/`-1` 移位混合编码，采用 **`NetId` → `MD5(NetId)` → 去战队标签 `[CLAN] ` 昵称** 三级身份匹配，修复组排团灭 `bAllDeadOrWin` 误判 `#1` 与 4ms 落盘竞态；
  - **防误删缓存铁律**：只要回放摘要记载本局有击杀（`kills > 0`）但匹配到的战斗事件为 `0`，严禁按零事件删除缓存原片，必须保留原片并在持久化粗剪队列（`_rough_cut_queue.json`）标为可重试失败；同时延续 `F8` 手动标记、局前 TDM 归档、`moov` 落盘等待、退游 15 秒尾部宽限期与 45 分钟分段保护。
- **一键脱敏诊断包导出（`.zip` + 内置 `agent.md`）**：Windows 正式版自动在内存环形缓冲与 `./logs/latest.log`（防崩溃轮转 `prev.log`）记录全链路运行日志与 `SessionJournal`（含 OBS `GetStats` 段基线丢帧采样与 7 类自动异常检测）；在 **「设置 → 关于」** 一键导出严格脱敏的 `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`，可直接发给 AI 或开发者快速定位黑屏、掉帧或解析问题。
- **Windows 系统托盘后台驻留 & 全任务退出保护**：点击窗口 `×` 默认最小化到系统托盘继续录屏、粗剪与上传；顶栏右侧统一呈现 `[缓存 · 素材] → [PUBG 状态] → [OBS 状态]`；设置页 6 标签栏在任意视口高度下均无多余竖向滚动条；真正退出或更新重启前统一拦截检查录屏、粗剪、导出、上传 4 类活跃任务并优雅关闭托管便携 `obs64.exe` 释放 U 盘文件锁（绝不干扰用户自备外置 OBS）。
- **Outplayed 风格稀疏时间轴、跨局合集、自定义水印与国内镜像自更新**：无素材区变黑不可操作、有素材区高亮可缩放精剪；「合集」页支持跨局排序与独立草稿（`_montage_draft.json`）；支持文字/图片水印与硬件加速导出；在「设置 → 关于」支持切换 GitHub 官方或国内镜像一键下载 ~6–8 MB 独立 `.exe` 完成 SHA-256 校验安全自更新。
- **可选外置上传插件生态 & 反作弊合规**：不装插件时零体积膨胀，装入后支持后台非阻塞扫码直传与网吧「下机即焚」临时凭证隔离；绝不读取 `TslGame.exe` 内存、绝不注入自研 DLL，录屏完全交给官方签名的 OBS Studio `30.2.3`。

---

## 捕获模式、双显卡（Optimus）与诊断包使用指南

### 1. 4 种 OBS 捕获模式选择建议

在 **「设置 → 录制与热键」** 中可免重启即时热切换 4 种捕获模式：

| 模式 | OBS 捕获源 | 推荐场景与特点 |
| :--- | :--- | :--- |
| **游戏窗口** (`game`，默认) | `PUBG Game Capture` (`window`) | 锁定 PUBG 游戏渲染窗口，零拷贝且 Alt-Tab 切出不录桌面隐私；**推荐全屏与无边框玩家首选** |
| **全屏游戏** (`game_fullscreen`) | `PUBG Game Capture` (`any_fullscreen`) | 捕获任意独占全屏游戏，同样走零拷贝共享纹理；**适合独占全屏高帧率玩家** |
| **窗口捕获 (WGC 无注入)** (`window_wgc`) | `PUBG Window Capture` (`METHOD_WGC`) | 走 Windows Graphics Capture **零 DLL 注入**，无反作弊/覆盖层冲突、跨双显卡可用（Win11 自动隐藏黄框）；**推荐无边框窗口 / 窗口化玩家使用**（独占全屏请优先使用「游戏窗口」或「全屏游戏」） |
| **显示器捕获** (`display`) | `PUBG Display Capture` (`monitor_capture`) | 捕获主显示器全屏画面，自动发现主屏 `monitor_id`；双显卡下默认走 WGC 跨 GPU 采集，作为万能兜底模式 |

### 2. 双显卡笔记本（Optimus / MUX）优化指引（显式授权，绝不静默污染注册表）

在 RTX 4070 Laptop 等「核显 + 独显」双显卡游戏本上，Windows 电源/图形调度可能将便携 `obs64.exe` 分配到核显（iGPU）运行，导致 `game_capture` 共享内存回读或 NVENC 触发 `NV_ENC_ERR_UNSUPPORTED_DEVICE` 软读回退，影响 1440p60 录制帧率。

- **只读自动检测**：程序启动与连接托管便携 OBS 后，会自动结合 DXGI 适配器列表、Windows 图形首选项与本次托管 OBS 的 D3D11 日志进行只读诊断；若检测到 OBS 实际运行在核显上，会在 **「设置 → 录制与热键 → 显卡与编码器状态」** 显示琥珀黄提示。
- **显式一键优化与还原**：为严格尊重网吧/U 盘便携性，软件**绝不会在启动时静默修改 Windows 注册表**。在双显卡托管便携 OBS 场景下，你可按需手动点击：
  - **「锁定便携 OBS 使用高性能独显」**：仅向当前用户 `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` 写入当前便携 `obs64.exe` 规范化路径的 `GpuPreference=2;`，并优雅重启托管 OBS 生效（同时显示器捕获默认使用 WGC 跨 GPU 捕获，确保 4 种模式均可正常采集）；
  - **「移除显卡偏好」**：网吧下机或 U 盘换机前随时一键删除该单条键值并优雅重启还原，零残留。

### 3. 一键导出脱敏诊断包（`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`）

遇到录屏黑屏、游戏掉帧、回放未粗剪或导出/上传报错时，请前往 **「设置 → 关于 → 运行日志与诊断包」**：

- 点击 **「导出诊断包 (.zip)」**（自选保存路径，默认文件名 `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`）或 **「快速导出到 logs 并打开」**（直接落盘至 `./logs/` 并在资源管理器高亮选中）。
- 诊断包默认压缩后仅约 30–120 KB，不包含任何 `.mp4` 原片或 `.demo` 二进制，固定包含：
  - `agent.md`：面向 AI 排查的精简诊断手册、自动检测到的异常标记（如核显错配、CUDA 回退、高丢帧、防误删触发等）与按症状速查指引；
  - `summary.json`：完整脱敏的会话台账（硬件/编码器、OBS 性能采样、录屏段明细、回放粗剪与导出记录）；
  - `config.sanitized.json`、`app.log`、可选 `prev.log`、`rough_cut_queue.json` 与默认勾选的脱敏便携 `obs-logs/*.txt`。
- **严格隐私脱敏红线**：导出管道会对全部文本与 JSON 字符串叶子自动抹除 `obs_ws_password`、Cookie/Token、密码、推流密钥、Webhook URL、JWT 与 `C:\Users\<用户名>\` 系统用户名，且绝不读取 `./plugins/*/data/secrets/` 或临时会话凭证目录；你可以放心将生成的 `.zip` 直接拖给 AI 助手或附在 GitHub Issue 中定位根因。

---

## 可选上传插件生态 / Optional Upload Plugins

`alpha0.4` 同步提供独立的官方插件便携包 `PUBGAutoRec-plugins-alpha0.4-win-x64.zip`（解压到主程序根目录 `./plugins/` 即可使用），内置 **4 个轻量单文件原生 Rust 插件**（单个约 2–4 MB，零运行时依赖）：

| 插件 ID | 名称 | 认证方式 | 能力说明 |
| :--- | :--- | :--- | :--- |
| `webdav` | WebDAV / OpenList | 表单鉴权 | 标准 WebDAV 流式上传（通吃 123云盘、坚果云、群晖/飞牛 NAS、自建 OpenList） |
| `pan115` | 115 网盘 | 扫码 / Cookie | 支持 `alipaymini` 等防互踢终端扫码直连 + `ec115` SHA1 秒传 + 阿里云 OSS 分片直传 |
| `bilibili` | 哔哩哔哩 (B站) | TV 端扫码 | BiliTV 扫码 + `upos` 多线路分片直传 + App 接口投稿（规避网吧公共 IP 极验风控）+ 可选内置 FFmpeg 自动抽帧封面 |
| `douyin-assist` | 抖音发布助手 | 免登录 | 零风控半自动助手：一键复制标题与话题、打开创作者上传页并在资源管理器中高亮定位成片 |

- **网吧安全「下机即焚」模式**：在「设置 → 上传插件」开启「退出软件时自动清空所有插件登录凭证（下机即焚）」后，插件登录态（Cookie / Token / 密码）仅存放在系统临时目录 `%TEMP%\PUBGAutoRec-session-<uuid>\`，**全程永不写入用户 U 盘或 `./plugins/`**；关闭软件时同步清空，且下次启动自动清扫因异常断电/崩溃残留的临时会话目录（服务器地址、默认分区等非敏感配置则仍保留在 `./plugins/<id>/data/`）。
- **开放插件协议 v1（第三方开发）**：任意开发者均可使用 **Rust / Go / Python / Node.js** 在几十行代码内接入自定义网盘或视频平台，完整规范与可运行模板请参阅 **[docs/PLUGIN_PROTOCOL.md](./docs/PLUGIN_PROTOCOL.md)**。

---

## 网吧便携快速上手 / Portable Quick Start

1. **下载并解压**：首次使用推荐下载 `PUBGAutoRec-alpha0.4-win-x64-portable-full.zip` 解压到 U 盘或本地硬盘任意目录（或将 `portable-lite` 与 `obs-30.2.3-slim` 解压到同一目录）；如需一键上传网盘/投稿，再将 `PUBGAutoRec-plugins-alpha0.4-win-x64.zip` 解压到同一目录合并至 `./plugins/`。
2. **启动主程序与自动检查回放**：双击 `PUBGAutoRec.exe`：
   - 软件会自动检查 PUBG `GameUserSettings.ini` 的回放录制开关：若此前关闭且游戏尚未启动，会自动为你无损开启并弹窗告知；若游戏已在运行，请按弹窗提示在游戏内 **「设置 → 游戏玩法 → 功能 → 回放」** 中开启。
   - 程序会自动以便携隔离模式静默拉起内置精简 OBS `30.2.3`（`--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 端口 `127.0.0.1:44551`，`PreviewEnabled=false`、`2s` 关键帧、多音轨 MP4），并通过 DXGI + OBS 原生探测器按 `jim_nvenc -> h264_texture_amf -> obs_qsv11_v2 -> obs_x264` 自动选择零 3D 竞争硬件编码预设。
3. **后台录屏、捕获模式、双显卡状态与托盘控制**：
   - 顶栏右侧统一显示 `[缓存 · 素材] → [PUBG 进程状态] → [OBS 状态按钮]`，检测到 `TslGame.exe` 运行即自动开录并动态锁定真实游戏窗口；也可点击 **OBS 状态按钮** 或系统托盘右键菜单手动启停，局中随时按 **`F8`**（可在设置修改）手动标记高光/下饭瞬间。
   - 在 **「设置 → 录制与热键」** 可免重启热切换 **游戏窗口 / 全屏游戏 / 窗口捕获 (WGC 无注入) / 显示器捕获**、独立指定电脑音频与麦克风设备，并查看「显卡与编码器状态」（双显卡笔记本可按需一键锁定/移除便携 OBS 独显偏好）；点击窗口右上角 `×` 默认最小化到系统托盘后台继续工作，下机前通过托盘右键 **「退出」** 安全释放 U 盘文件锁。
4. **粗剪、音轨剔除导出、可选上传、在线更新与诊断包**：每局结束后兼容 PUBG `2612.x` 自动解析 `Demos` 并在素材库顶部队列实时展示粗剪进度（失败支持一键重试，绝不因异常误删有击杀的缓存原片）；在「素材库」或「合集」勾选片段、微调起止时间与水印，按需选择导出音轨（`保留全部声音` / `剔除麦克风` / `纯游戏原声` / `静音`）输出至 `./exports/`；若已安装插件可一键上传（网吧建议开启「下机即焚」）；后续升级或排查问题可前往 **「设置 → 关于」** 一键镜像更新或导出脱敏诊断 `.zip`。

---

## 便携包目录结构 / Directory Layout

```text
PUBGAutoRec/
├── PUBGAutoRec.exe              # 主程序 (Tauri v2, ~6-8 MB；应用内更新后为 PUBGAutoRec_<ver>.exe)
├── config.json                  # 便携配置文件（首次启动自动生成，兼容 alpha0.1 – alpha0.3）
├── bin/
│   └── ffmpeg.exe               # 单文件 FFmpeg（多音轨无损粗剪 / 音轨剔除拼接 / 水印 / 探测 / 封面抽帧）
├── obs-portable/                # 精简 OBS Studio 30.2.3 便携运行时（lite 包不含，obs 包顶层即为此目录）
│   ├── portable_mode.txt        # 强制 OBS 便携隔离模式标记
│   ├── bin/64bit/               # obs64.exe、libobs-winrt.dll 及 obs-{nvenc,amf,qsv}-test.exe 硬件探测器
│   ├── data/obs-plugins/win-capture/  # graphics-hook64.dll / inject-helper64.exe / get-graphics-offsets64.exe
│   └── config/obs-studio/
│       ├── global.ini           # 含 PreviewEnabled=false 关闭隐性预览开销
│       ├── basic/profiles/PUBGAutoRec/basic.ini
│       ├── basic/scenes/PUBGAutoRec.json  # 预置 Game / Window(WGC) / Display 三视频源
│       └── plugin_config/obs-websocket/config.json
├── plugins/                     # （可选）外置上传插件目录（主包默认为空；plugins 包解压即合并至此）
│   ├── webdav/                  # WebDAV / OpenList 插件 (plugin.json + webdav-uploader.exe)
│   ├── pan115/                  # 115 网盘插件 (plugin.json + pan115-uploader.exe)
│   ├── bilibili/                # B 站投稿插件 (plugin.json + bilibili-uploader.exe)
│   └── douyin-assist/           # 抖音发布助手 (plugin.json + douyin-assist.exe)
├── logs/                        # 运行日志（latest.log / prev.log）与快速导出的脱敏诊断包 PUBGAutoRec-diag-*.zip
├── cache/                       # 整局缓存原片（粗剪校验通过后自动清理）与持久化队列 _rough_cut_queue.json
├── clips/                       # 按对局归档的多音轨粗剪 MP4、events.json 与 _montage_draft.json
├── exports/                     # 最终合成导出的 MP4 成片及旁路元信息 _export_meta.json
├── assets/                      # （可选）复制到便携目录的自定义图片水印
└── updates/                     # （临时）应用内更新下载与脚本目录，新版启动校验完成后自动清理
```

---

## 本地开发与打包 / Local Development & Packaging

### 环境要求

- **Rust** `>= 1.85` (stable)
- **Node.js** `22` & **pnpm** `12`
- **FFmpeg**（Linux 上运行 `ffmpeg` 集成测试需要；Windows 打包脚本会自动下载）
- **Windows 10 (2004+) / 11 x64**（编译和运行桌面端，依赖系统内置 Edge WebView2 与 WGC）

### 常用开发与测试命令

```bash
# 安装前端依赖
pnpm install

# 运行跨平台 Rust 核心引擎、插件 SDK 与 4 个官方插件测试（Linux & Windows）
cargo test --workspace --exclude pubgautorec

# 校验 4 个官方插件清单、OBS 场景模板 JSON 及关键配置项
jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null
grep -q "PreviewEnabled=false" obs-templates/global.ini
grep -q "PUBG Window Capture" obs-templates/scene-template.json

# 运行前端单元测试、类型检查与生产构建
pnpm test
pnpm exec tsc --noEmit
pnpm build

# 启动本地 Tauri 桌面开发模式（Windows）
pnpm tauri dev

# Windows: 运行完整 Rust workspace 测试并编译主程序与 4 个官方插件 Release 可执行文件
cargo test --workspace
cargo build --release -p webdav-uploader -p pan115-uploader -p bilibili-uploader -p douyin-assist
pnpm exec tauri build --no-bundle
```

### Windows 便携打包命令

使用 `scripts/package-portable.ps1` 按 `-Variant` 参数生成对应便携包、独立 `.exe` 与 `SHA256SUMS.txt`（支持 `all`、`full`、`lite`、`obs`、`plugins`，默认为 `all`；凡包含主程序的 `all`/`full`/`lite` 均会同时输出 `PUBGAutoRec-<Version>-win-x64.exe` 并纳入校验和；内置对 OBS `30.2.3` `libobs-winrt.dll`、硬件编码器探测程序与 `win-capture` 注入钩子的完整性校验；可选 `-OutputDir` 指定输出目录）：

```powershell
# 一次生成全部 4 个便携包 + 独立 .exe + SHA256SUMS.txt（5 项校验和）
pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant all

# 仅生成全量便携包 + 独立 .exe (PUBGAutoRec-alpha0.4-win-x64-portable-full.zip)
pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant full

# 仅生成无 OBS 轻量包 + 独立 .exe (PUBGAutoRec-alpha0.4-win-x64-portable-lite.zip，跳过 OBS 下载)
pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant lite

# 仅生成独立精简 OBS 30.2.3 包 (PUBGAutoRec-obs-30.2.3-slim-win-x64.zip，跳过主程序与 FFmpeg)
pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant obs

# 仅生成独立官方上传插件包 (PUBGAutoRec-plugins-alpha0.4-win-x64.zip，跳过主程序、OBS 与 FFmpeg)
pwsh -File scripts/package-portable.ps1 -Version alpha0.4 -Variant plugins
```

### GitHub Actions CI

[`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) 在推送到 `main`、发起 PR、手动触发或推送 `v*` / `alpha*` / `beta*` / `rc*` 标签时自动运行：
1. **`test` (`ubuntu-latest`)**：执行 `cargo test --workspace --exclude pubgautorec`、`cargo clippy --workspace --exclude pubgautorec --all-targets -- -D warnings`、`jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null`、`grep -q "PreviewEnabled=false" obs-templates/global.ini`、`grep -q "PUBG Window Capture" obs-templates/scene-template.json` 与 `pnpm test && pnpm exec tsc --noEmit && pnpm build`。
2. **`build-windows-portable` (`windows-latest`)**：运行完整 `cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings`，编译 `PUBGAutoRec.exe` 与全部 4 个官方插件二进制，运行 `scripts/package-portable.ps1 -Version "$env:RELEASE_VERSION" -Variant all` 生成 4 个便携包、独立单文件 `.exe` 与 `SHA256SUMS.txt`（共 6 个文件，并自动校验 OBS `30.2.3` WGC / 硬件探测器 / 游戏捕获钩子与独立 `.exe` 体积门禁）并上传 Artifact；推送 `v*` / `alpha*` / `beta*` / `rc*` 标签时自动创建并附加至 GitHub Release，同时自动生成校验通过的 `latest.json` 并覆写发布至非预发布浮动 Release 标签 `latest-manifest`（`--latest=false`，发布测试版时保留既有 `stable` 记录）供应用内一键更新拉取。

---

## 更新日志 / Changelog

完整的版本变更记录请参阅 [CHANGELOG.md](./CHANGELOG.md)。
