# PUBGAutoRec (`alpha0.3`)

> **版本 / Version**: `alpha0.3` (`0.3.0-alpha.3`) · **平台 / Target**: Windows 10 / 11 (x64) 绿色便携版（免安装、核心免登录、免 VPN） · **插件协议**: [PLUGIN_PROTOCOL.md](./docs/PLUGIN_PROTOCOL.md) · **更新日志**: [CHANGELOG.md](./CHANGELOG.md)

**PUBGAutoRec** 是一款专为绝地求生（PUBG）网吧与本地环境设计的**纯离线本体、免账号、轻量化**自动录屏与高光/下饭剪辑工作台。它通过官方签名便携版 **OBS Studio `30.2.3`** 后台低损耗多音轨录屏，启动时自动检查并开启 PUBG 回放录制，在每局结束后自动解析本地 `Demos` 回放事件完成秒级无损粗剪，并在校验通过后自动清理整局缓存大原片，彻底摆脱 PUBG 仅保留 20 盘回放的限制与网吧磁盘空间压力；同时支持 Windows 系统托盘后台驻留、导出剔除麦克风/开黑语音音轨、可选开放外置上传插件，以及支持国内加速镜像的一键安全在线更新。

*Offline-first, login-free portable Windows recorder and Outplayed-style sparse-timeline highlight/fail clip editor for PUBG — with multi-track audio exclusion, PUBG Replay auto-check, system tray residency, mirror-aware in-app self-updater, and an optional JSONL upload plugin ecosystem — powered by Rust + Tauri v2 + React 19 + slimmed portable OBS `30.2.3` + FFmpeg.*

---

## 下载说明（4 个便携包 + 独立单文件 `.exe`）

前往 GitHub Releases 按需下载对应文件：

| 文件名 | 包含内容 | 适用场景 |
| :--- | :--- | :--- |
| `PUBGAutoRec-alpha0.3-win-x64-portable-full.zip` | 主程序 + FFmpeg + 精简 OBS `30.2.3`（预置空 `plugins/` 目录） | 首次使用 / 网吧一步解压即用（推荐） |
| `PUBGAutoRec-alpha0.3-win-x64-portable-lite.zip` | 主程序 + FFmpeg（不含 OBS 与插件） | 已有精简 OBS / 手动轻量覆盖升级 / 或自带 OBS 连接 `127.0.0.1:44551` |
| `PUBGAutoRec-obs-30.2.3-slim-win-x64.zip` | 本项目精简预配置版 OBS `30.2.3`（顶层 `obs-portable/`） | 与轻量包解压至同一目录即可合并为完整便携环境，无需重复下载 |
| `PUBGAutoRec-plugins-alpha0.3-win-x64.zip` | 4 个官方原生上传插件（顶层 `plugins/`：`webdav`、`pan115`、`bilibili`、`douyin-assist`） | （可选）需要导出后一键上传网盘或投稿时，与 `full` 或 `lite` 解压至同一目录合并使用 |
| `PUBGAutoRec-alpha0.3-win-x64.exe` | 独立单文件主程序（~6–8 MB） | 供应用内「设置 → 关于 → 一键更新」下载校验，也可直接覆盖旧版 `PUBGAutoRec.exe` 升级 |

- **合并使用与后续一键升级**：将 `portable-lite` 与 `obs-30.2.3-slim` 解压到**同一个文件夹**即可得到与 `portable-full` 完全一致的目录结构；如需上传功能，再将 `PUBGAutoRec-plugins-alpha0.3-win-x64.zip` 解压到**同一个文件夹**即可自动合并至 `./plugins/`。自 `alpha0.3` 起，后续版本可直接在软件内 **「设置 → 关于 → 一键更新并重启」** 仅下载 ~6–8 MB 独立 `.exe` 完成升级（支持 GitHub 官方与国内加速镜像），无需重新下载 OBS、FFmpeg 或重新配置插件。
- **完整性校验（`SHA256SUMS.txt`）**：每次发布均附带 `SHA256SUMS.txt`（覆盖全部 4 个便携 ZIP 与独立 `.exe` 共 5 项，标准小写 `<sha256>  <filename>` 格式）。下载后可在 PowerShell 中核对哈希值：
  ```powershell
  Get-FileHash .\PUBGAutoRec-alpha0.3-win-x64-portable-full.zip -Algorithm SHA256
  ```

---

## 核心特性 / Key Features

- **纯离线绿色便携**：主程序本身免账号、免 VPN，解压至 U 盘或本地目录即用；配置全部保存在根目录 `config.json`（向后兼容 `alpha0.1` / `alpha0.2`），换机遇到盘符、音频设备或水印图失效时自动温和回退默认路径/设备，不崩溃。
- **PUBG 回放（Demo）启动自动检测与无损开启**：启动时自动检查 `GameUserSettings.ini` 中的 `bUseClientReplay`；若处于关闭且游戏未运行，外科手术式单行改写为 `bUseClientReplay=True`（原样保留编码、换行、重复键与超长键位串，首次备份 `.pubgautorec.bak` 并自动临时解除/恢复只读属性）并弹出明确提示；若游戏已在运行则绝不写盘，而是弹窗 + 常驻警示条提醒在游戏内「设置 → 游戏玩法 → 功能 → 回放」开启，退游后也会自动复检补齐。
- **多模式捕获热切换 + 独立音频设备 & 多音轨导出剔除**：
  - 支持「游戏窗口 / 全屏游戏 / 显示器捕获」免重启即时热切换（已修复 PUBG 窗口冒号转义 `#3A` 与画布缩放黑屏问题）；
  - 在「设置 → 录制与热键」通过 `obs-websocket` 直接枚举并分别指定「电脑音频设备」与「麦克风设备」，轻松适配虚拟声卡；
  - 默认多音轨 MP4 录制（Track 1 全混音预览、Track 2 纯电脑声不含麦、Track 3 纯麦、可选 Win11 Track 4 纯 PUBG 游戏原声不含开黑队友语音），无损粗剪完整保留全部音轨；单局与合集导出支持按需选择 **「保留全部声音 / 剔除麦克风 / 纯游戏原声 / 静音」**（老版本单音轨素材自动回退不报错）。
- **高光 + 下饭事件全覆盖 & 持久化粗剪队列**：自动解析 `%LocalAppData%\TslGame\Saved\Demos`，捕获击倒（`knockout`）、击杀（`kill`）、被击倒（`knocked`，含自伤）、阵亡（`death`，含自雷/摔死/毒死）；支持全局热键 **`F8`** 手动标记与局前 TDM/街机归档。内置 `moov` 落盘等待与退游 15 秒尾部宽限期，素材库顶部提供磁盘持久化（`_rough_cut_queue.json`）的**粗剪进度与队列**面板，实时展示进度、失败原因与跨重启一键重试，并严格保持“校验通过才清缓存原片”与 45 分钟分段保护。
- **Windows 系统托盘后台驻留 & 全任务退出保护**：点击窗口 `×` 默认最小化到系统托盘继续录屏、粗剪与上传（可在设置切换）；双击托盘唤出窗口，右键 6 项菜单直观查看 PUBG 进程与录制状态并快捷启停；顶栏实时显示 **PUBG 进程状态** 与 **OBS 状态按钮**；真正退出或更新重启前统一拦截检查录屏、粗剪、导出、上传 4 类活跃任务，并优雅关闭托管便携 `obs64.exe` 释放 U 盘文件占用锁（绝不干扰用户自备外置 OBS）。
- **Outplayed 风格稀疏时间轴 & 跨局合集 & 自定义水印**：无素材区变黑不可操作、有素材区高亮可缩放筛选与拖动精剪；「合集」页支持跨局排序与独立精剪草稿（`_montage_draft.json`）；支持文字/PNG/WebP 图片水印与 `h264_nvenc` / `libx264` 硬件加速导出。
- **支持国内加速镜像的应用内安全自更新（「关于」页）**：在「设置 → 关于」可切换 GitHub 官方或国内加速镜像（`gh-proxy.com`、`ghfast.top` 或自定义 `https://` 前缀），通过固定浮动标签 `latest-manifest` 的 `latest.json` 检查更新（免 API 限流，离线网吧静默跳过不弹窗）；发现新版本时左栏「设置」与「关于」标签亮起红点，一键更新仅下载 ~6–8 MB 独立 `.exe` 并强制 SHA-256 校验，**待新版 `PUBGAutoRec_<ver>.exe` 启动成功后再安全删除旧 `.exe`**，零变砖且绝不覆盖用户数据。
- **可选外置上传插件生态 & 反作弊合规**：不装插件时零体积膨胀，装入后支持后台非阻塞扫码直传与网吧「下机即焚」临时凭证隔离；绝不读取 `TslGame.exe` 内存、绝不注入自研 DLL，录屏完全交给官方签名的 OBS Studio `30.2.3`。

---

## 可选上传插件生态 / Optional Upload Plugins

`alpha0.3` 同步提供独立的官方插件便携包 `PUBGAutoRec-plugins-alpha0.3-win-x64.zip`（解压到主程序根目录 `./plugins/` 即可使用），内置 **4 个轻量单文件原生 Rust 插件**（单个约 2–4 MB，零运行时依赖）：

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

1. **下载并解压**：首次使用推荐下载 `PUBGAutoRec-alpha0.3-win-x64-portable-full.zip` 解压到 U 盘或本地硬盘任意目录（或将 `portable-lite` 与 `obs-30.2.3-slim` 解压到同一目录）；如需一键上传网盘/投稿，再将 `PUBGAutoRec-plugins-alpha0.3-win-x64.zip` 解压到同一目录合并至 `./plugins/`。
2. **启动主程序与自动检查回放**：双击 `PUBGAutoRec.exe`：
   - 软件会自动检查 PUBG `GameUserSettings.ini` 的回放录制开关：若此前关闭且游戏尚未启动，会自动为你无损开启并弹窗告知；若游戏已在运行，请按弹窗提示在游戏内 **「设置 → 游戏玩法 → 功能 → 回放」** 中开启。
   - 程序会自动以便携隔离模式静默拉起内置精简 OBS `30.2.3`（`--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 端口 `127.0.0.1:44551`，`1s` 关键帧、多音轨 MP4），按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动选编码器。
3. **后台录屏与多声卡/托盘控制**：
   - 顶栏左侧实时显示 **PUBG 进程状态**，检测到 `TslGame.exe` 运行即自动开录；也可点击顶栏右侧 **OBS 状态按钮** 或系统托盘右键菜单手动启停，局中随时按 **`F8`**（可在设置修改）手动标记高光/下饭瞬间。
   - 若电脑有虚拟声卡或需要切换捕获模式，在 **「设置 → 录制与热键」** 直接选择电脑音频/麦克风设备，或热切换 **游戏窗口 / 全屏游戏 / 显示器捕获**，无需重启 OBS；点击窗口右上角 `×` 默认最小化到系统托盘后台继续工作，下机前通过托盘右键 **「退出」** 安全释放 U 盘文件锁。
4. **粗剪、音轨剔除导出、可选上传与在线更新**：每局结束后可在素材库顶部队列实时查看粗剪进度（失败支持一键重试）；在「素材库」或「合集」勾选片段、微调起止时间与水印，按需选择导出音轨（`保留全部声音` / `剔除麦克风` / `纯游戏原声` / `静音`）后合成输出至 `./exports/`；若已安装插件可一键上传（网吧建议开启「下机即焚」）；后续升级前往 **「设置 → 关于」** 切换国内镜像即可一键更新。

---

## 便携包目录结构 / Directory Layout

```text
PUBGAutoRec/
├── PUBGAutoRec.exe              # 主程序 (Tauri v2, ~6-8 MB；应用内更新后为 PUBGAutoRec_<ver>.exe)
├── config.json                  # 便携配置文件（首次启动自动生成，兼容 alpha0.1 / alpha0.2）
├── bin/
│   └── ffmpeg.exe               # 单文件 FFmpeg（多音轨无损粗剪 / 音轨剔除拼接 / 水印 / 探测 / 封面抽帧）
├── obs-portable/                # 精简 OBS Studio 30.2.3 便携运行时（lite 包不含，obs 包顶层即为此目录）
│   ├── portable_mode.txt        # 强制 OBS 便携隔离模式标记
│   ├── bin/64bit/obs64.exe
│   └── config/obs-studio/
│       ├── global.ini
│       ├── basic/profiles/PUBGAutoRec/basic.ini
│       ├── basic/scenes/PUBGAutoRec.json
│       └── plugin_config/obs-websocket/config.json
├── plugins/                     # （可选）外置上传插件目录（主包默认为空；plugins 包解压即合并至此）
│   ├── webdav/                  # WebDAV / OpenList 插件 (plugin.json + webdav-uploader.exe)
│   ├── pan115/                  # 115 网盘插件 (plugin.json + pan115-uploader.exe)
│   ├── bilibili/                # B 站投稿插件 (plugin.json + bilibili-uploader.exe)
│   └── douyin-assist/           # 抖音发布助手 (plugin.json + douyin-assist.exe)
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
- **Windows 10 (1903+) / 11 x64**（编译和运行桌面端，依赖系统内置 Edge WebView2）

### 常用开发与测试命令

```bash
# 安装前端依赖
pnpm install

# 运行跨平台 Rust 核心引擎、插件 SDK 与 4 个官方插件测试（Linux & Windows）
cargo test --workspace --exclude pubgautorec

# 校验 4 个官方插件清单与 OBS 场景模板 JSON 语法
jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null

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

使用 `scripts/package-portable.ps1` 按 `-Variant` 参数生成对应便携包、独立 `.exe` 与 `SHA256SUMS.txt`（支持 `all`、`full`、`lite`、`obs`、`plugins`，默认为 `all`；凡包含主程序的 `all`/`full`/`lite` 均会同时输出 `PUBGAutoRec-<Version>-win-x64.exe` 并纳入校验和；可选 `-OutputDir` 指定输出目录）：

```powershell
# 一次生成全部 4 个便携包 + 独立 .exe + SHA256SUMS.txt（5 项校验和）
pwsh -File scripts/package-portable.ps1 -Version alpha0.3 -Variant all

# 仅生成全量便携包 + 独立 .exe (PUBGAutoRec-alpha0.3-win-x64-portable-full.zip)
pwsh -File scripts/package-portable.ps1 -Version alpha0.3 -Variant full

# 仅生成无 OBS 轻量包 + 独立 .exe (PUBGAutoRec-alpha0.3-win-x64-portable-lite.zip，跳过 OBS 下载)
pwsh -File scripts/package-portable.ps1 -Version alpha0.3 -Variant lite

# 仅生成独立精简 OBS 30.2.3 包 (PUBGAutoRec-obs-30.2.3-slim-win-x64.zip，跳过主程序与 FFmpeg)
pwsh -File scripts/package-portable.ps1 -Version alpha0.3 -Variant obs

# 仅生成独立官方上传插件包 (PUBGAutoRec-plugins-alpha0.3-win-x64.zip，跳过主程序、OBS 与 FFmpeg)
pwsh -File scripts/package-portable.ps1 -Version alpha0.3 -Variant plugins
```

### GitHub Actions CI

[`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) 在推送到 `main`、发起 PR、手动触发或推送 `v*` / `alpha*` / `beta*` / `rc*` 标签时自动运行：
1. **`test` (`ubuntu-latest`)**：执行 `cargo test --workspace --exclude pubgautorec`、`cargo clippy --workspace --exclude pubgautorec --all-targets -- -D warnings`、`jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null` 与 `pnpm test && pnpm exec tsc --noEmit && pnpm build`。
2. **`build-windows-portable` (`windows-latest`)**：运行完整 `cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings`，编译 `PUBGAutoRec.exe` 与全部 4 个官方插件二进制，运行 `scripts/package-portable.ps1 -Version "$env:RELEASE_VERSION" -Variant all` 生成 4 个便携包、独立单文件 `.exe` 与 `SHA256SUMS.txt`（共 6 个文件）并上传 Artifact；推送 `v*` / `alpha*` / `beta*` / `rc*` 标签时自动创建并附加至 GitHub Release，同时自动生成校验通过的 `latest.json` 并覆写发布至非预发布浮动 Release 标签 `latest-manifest`（`--latest=false`，发布测试版时保留既有 `stable` 记录）供应用内一键更新拉取。

---

## 更新日志 / Changelog

完整的版本变更记录请参阅 [CHANGELOG.md](./CHANGELOG.md)。
