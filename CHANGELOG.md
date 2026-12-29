# 更新日志 (Changelog)

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 规范记录重要变更。

> **版本号映射规范**：对外展示的里程碑版本号与软件内部 SemVer 一一对应，例如 `alpha0.4` = `0.4.0-alpha.4`、`alpha0.3` = `0.3.0-alpha.3`、`alpha0.2` = `0.2.0-alpha.2`、`alpha0.1` = `0.1.0-alpha.1`（统一同步于 Rust `Cargo.toml`、`package.json`、`tauri.conf.json` 与发布产物）。

---

## [alpha0.4] (0.4.0-alpha.4) - 2026-12-29

针对 `alpha0.3` 在 Windows 11 双显卡游戏本（RTX 4070 Laptop 1440p60 全屏）与 PUBG `2612.x` 真实回放中暴露的 4 类核心问题完成全面重构：根治 OBS「游戏窗口」「显示器捕获」黑屏并新增第 4 模式 **「窗口捕获 (WGC 无注入)」**，以真实 DXGI + OBS 原生硬件编码器探测、零 CUDA 3D 竞争预设与显式双显卡（Optimus/MUX）独显偏好大幅降低录屏开销，升级两阶段回放解析器兼容 `2612.x` `DBNO*`/战队前缀/`ReplaySummary0` 全零存根并加装缓存防误删铁律，修复顶栏与设置页标签栏布局，同时为 Windows 正式版补齐运行日志与内置 `agent.md` 的一键脱敏 `.zip` 诊断包导出。

### 缺陷修复 (Fixed)

- **OBS「游戏窗口」与「显示器捕获」黑屏根因修复 + 动态窗口/主屏发现**：
  - 将 `PUBG_OBS_WINDOW` 更新为带真实尾部空格的 `PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe`，并将默认匹配优先级改为 `priority: 0`（`WINDOW_PRIORITY_CLASS`），同步修复 `PUBG Game Capture` 与 Track 4 `PUBG Game Audio` 因 `WINDOW_PRIORITY_EXE` 忽略窗口类名而误锁辅助无画面窗口的问题；
  - 为 `PUBG Display Capture`（`monitor_capture`）补齐静态兜底 `"monitor_id": "\\\\.\\DISPLAY1"`（杜绝 OBS `30.2.3` 默认 `"DUMMY"` 永久黑屏），并新增 `obs-websocket` v5 `GetInputPropertiesListPropertyItems` 动态主显示器发现（优先匹配 `@ 0,0` / `(Primary Monitor)` / `主显示器`）；
  - 新增动态 PUBG 窗口发现（OBS 连接成功、PUBG 启动后 3s/8s/15s 延迟探测及模式切换时自动触发），自动兼容英文/中文客户端实时窗口标题，并通过 `SetInputSettings` 同步清零 `game_capture` 启动期 `error_acquiring` 标志。
- **PUBG `2612.x` 真实回放解析 `0K / 0 片段` 根因修复与防误删缓存保护**：
  - `pubg_demo.rs` 升级为两阶段自然数值排序解析器：Pass 1 汇聚全部 `ReplaySummary*` 并按 `(is_populated, time1_ms, numeric_suffix)` 择优终局快照，修复 `ReplaySummary0` 开局全零存根锁死 `kills = 0` 以及 `>= 10` 份摘要字典序错乱；
  - 兼容 `2612.x` 击倒事件更名为 `DBNO*`（同步兼容 `groggy*`、`"group": "DBNO"` 与内层 `"bDBNO": true`）以及 `events/*.data` Base64 解码后明文 JSON 与 `-1` 移位 JSON 混合编码；
  - 建立 **`NetId` → `MD5(NetId)`（校验 `PUBG.replayinfo.RecordUserId`）→ 去除首部 `[CLAN] ` 战队标签前缀的昵称** 三级身份匹配体系（严格保持 `player_nickname_override` 仅在 `RecordUserNickName` 为空时兜底），解决战队前缀击穿精确昵称匹配的问题；
  - 修正组排团灭 `bAllDeadOrWin: true` 误判吃鸡 `#1`（仅在单排、无 `summary_rank`、有本人事件且无本人阵亡时才允许推断 `#1`），并在 `poll_demos` 中为 `PUBG.replayinfo` 4ms 落盘窗口补充重试保护；
  - **`recorder_loop.rs` 防误删缓存铁律**：只要 `ReplaySummary` 明确报告 `kills > 0` 而匹配到的战斗事件为 `0`，严禁按「零事件对局」删除整局缓存原片，必须转为 `PreserveCacheError` 保留缓存、将粗剪队列标为可重试失败并引导导出诊断包排查。
- **TopBar 布局与 SettingsModal 标签栏滚动条修复**：
  - 将顶栏 **PUBG 进程状态胶囊**（`topbar-pubg-status`）从左侧品牌区移至右侧「缓存/素材统计」与「OBS 状态胶囊」之间，统一 `text-[12px]`、`whitespace-nowrap` 与视觉基线；
  - 修复设置弹窗 Flexbox 收缩链（`Header` / `TabBar` / `Tab` / `Footer` 补齐 `shrink-0`，`TabBar` 增加 `overflow-y-hidden`，`TabBody` 增加 `min-h-0`），根治 WebView2 下 6 标签栏被压缩出现多余竖向滚动条与底部裁切的问题。

### 新增功能 (Added)

- **新增第 4 种捕获模式「窗口捕获 (WGC 无注入)」(`WindowWgc`)**：场景模板与运行期同步预置 `PUBG Window Capture`（`window_capture`、`method: 2` / `METHOD_WGC`、`priority: 0`、`cursor: true`、`client_area: true`），通过 Windows Graphics Capture 零 DLL 注入捕获 PUBG 窗口，无反作弊/覆盖层冲突且跨双显卡可用（Win11 自动隐藏黄框），非激活视频源置为 `visible: false` 零闲置开销；附着至缺少该源的旧外置 OBS 时不强杀/重启并给出清晰提示。
- **真实 Windows DXGI + OBS 原生硬件编码器探测、零 3D 竞争低开销预设与双显卡（Optimus/MUX）优化（`gpu_probe.rs`）**：
  - 废除虚假 `ffmpeg -encoders` 检测，改为动态加载 `dxgi.dll` 枚举真实 GPU 适配器并确定性分类独显/核显与双显卡笔记本（`is_hybrid_laptop`），联合 OBS `30.2.3` 原生探测程序（`obs-nvenc-test.exe` / `obs-amf-test.exe` / `obs-qsv-test.exe`，`lite` 包回退 DLL 加载校验）及 NVENC 黑名单（GT 1030 / MX 系列等），按 **`jim_nvenc -> h264_texture_amf -> obs_qsv11_v2 -> obs_x264`** 精准选择编码器，修复原 `"amd_amf_h264"` 不存在与 `"obs_qsv11"` 已废弃的问题；
  - 录制预设全面升级为零 CUDA 3D 竞争低开销配置：`jim_nvenc` 使用 `CQP 22`、`preset2: "p3"`、`multipass: "disabled"`、`psycho_aq: false`、`lookahead: false`、`bf: 0`、`keyint_sec: 2`；同步优化 `h264_texture_amf`（`CQP 22 / speed / bf: 0`）、`obs_qsv11_v2`（`ICQ 22 / TU6 / bframes: 0`）与 `obs_x264`（`CRF 23 / superfast`）；启用 `game_capture` `limit_framerate: true` 消除 120Hz 双倍频拷贝，并在 `obs-templates/global.ini` 与运行期同步写入 `PreviewEnabled=false` 关闭隐性画布预览；
  - 双显卡游戏本支持只读三源诊断（DXGI + `UserGpuPreferences` + 本次托管 OBS 新生成的 D3D11 日志），精准识别 OBS 核显错配与 `NV_ENC_ERR_UNSUPPORTED_DEVICE` CUDA 软读回退；在「设置 → 录制与热键」新增 **「显卡与编码器状态」** 卡片，托管便携 OBS 双显卡环境下提供显式 **「锁定便携 OBS 使用高性能独显」** 与 **「移除显卡偏好」**（仅写入/删除当前用户 `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` 下规范化 Win32 路径单条键值，绝不静默污染网吧注册表，操作后对称优雅重启托管 OBS 并在重连后自动刷新状态）；双显卡下 `monitor_capture` 默认启用 `METHOD_WGC` 确保 4 种模式均可正常采集。
- **Windows Release 全链路运行日志与一键脱敏 `.zip` 诊断包（`diagnostics.rs`）**：
  - 升级 `init_tracing()` 为容错三路输出：优先写入内存 3,000 行环形缓冲 `TracingRingBuffer` 与防崩溃滚动文件 `<app_root>/logs/latest.log`（启动轮转至 `prev.log`，单会话 5 MB 硬上限不覆写上次崩溃日志），末位容错输出至 `stdout`，彻底解决 Windows 无控制台正式版日志丢失问题；
  - 新增结构化会话台账 `SessionJournal`（环境硬件快照、OBS 生命周期与 `GetStats` 段起止基线丢帧采样、录屏段时长/体积/停止原因/处置、回放解析与粗剪明细、剪辑/导出/上传记录）与 7 类自动异常识别（`OBS_RUNNING_ON_IGPU`、`NVENC_CUDA_FALLBACK`、`SOFTWARE_X264_FALLBACK`、`HIGH_RENDER_OR_ENCODE_LAG`、`DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED`、`PUBG_REPLAY_DISABLED`、`OBS_DISCONNECTED_DURING_SESSION`）；
  - 在「设置 → 关于」新增 **「运行日志与诊断包」** 卡片，支持「导出诊断包 (`.zip`)」与「快速导出到 `logs` 并打开」，输出 `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`（含精简 AI 排错指引 `agent.md`、`summary.json`、`config.sanitized.json`、`app.log`、可选 `prev.log` / `rough_cut_queue.json` / 脱敏便携 `obs-logs/*.txt`）；所有文本与 JSON 字符串叶子节点统一经过脱敏管道处理，严格抹除密码、Cookie/Token、推流密钥、Webhook URL、JWT 与 Windows 用户名路径，严禁读取插件密钥目录与音视频原片。

### 打包与发布 (Packaging & CI)

- **OBS `30.2.3` WGC / 硬件探测 / 游戏捕获钩子打包完整性校验**：`scripts/package-portable.ps1` 默认版本升级至 `alpha0.4`，在 `$requiredObsFiles` 与 `$obsRequiredEntries` 中新增全部 7 个关键 OBS 组件校验（`bin/64bit/libobs-winrt.dll`、`obs-nvenc-test.exe`、`obs-amf-test.exe`、`obs-qsv-test.exe` 以及 `data/obs-plugins/win-capture/{graphics-hook64.dll,inject-helper64.exe,get-graphics-offsets64.exe}`），继续保留 `obs-transitions.dll`、独立 `.exe`（`2 MB – 30 MB` 门禁）与 5 项 `SHA256SUMS.txt`。
- **CI 模板守卫与版本默认升级**：`.github/workflows/build-windows.yml` 将 `RELEASE_VERSION` 回退默认值更新为 `alpha0.4`，在 Ubuntu `test` 任务新增 `obs-templates/global.ini`（`PreviewEnabled=false`）与 `obs-templates/scene-template.json`（`PUBG Window Capture`）自动校验，同步更新 Release Notes 并保持 `cargo clippy` 与浮动 `latest-manifest` 自动发布流水线完整运行。
- **向后兼容 `alpha0.1` – `alpha0.3`**：`CaptureMode::WindowWgc`（`"window_wgc"`）与 `AppConfig` / `ParsedDemo` / `BootstrapState` 所有新增字段均启用 `#[serde(default)]`，老版本便携配置与素材无缝升级。

---

## [alpha0.3] (0.3.0-alpha.3) - 2026-12-28

针对 `alpha0.2` 实机实战测试暴露的黑屏与粗剪竞态问题完成根因修复，并新增 PUBG 回放（Demo）启动自检与无损自动开启、独立电脑/麦克风设备选择与多音轨录制/导出剔除、磁盘持久化粗剪队列面板、Windows 系统托盘后台驻留与全任务退出保护、顶栏/左栏精简重构以及支持国内加速镜像的方案 A 安全自更新闭环。

### 缺陷修复 (Fixed)

- **OBS 录屏有声音无画面（纯黑屏）根因修复**：遵循 OBS `encode_dstr` 规范将 `game_capture`（及进程音频捕获）的窗口串转义为 `PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe`（同步修复 `obs_controller.rs` 与 `obs-templates/scene-template.json`），并为视频源恢复画布内缩放边界（`bounds_type: 2` / `OBS_BOUNDS_SCALE_INNER`、`bounds_align: 0`、`align: 5`）；新增「游戏窗口 / 全屏游戏 / 显示器捕获」三种模式并在同一场景内经 `obs-websocket` v5 即时热切换，无需重启 OBS。
- **粗剪竞态彻底修复（MP4 `moov` 落盘等待 + 退游 15 秒尾部宽限期）**：
  - 停录收到 `cache_path` 后执行 `wait_for_media_ready`（最长 10 秒轮询文件可读、连续两次体积稳定且 `probe_media_streams` 返回有效时长），杜绝 OBS 仍在回写 MP4 `moov` 时立即探测导致粗剪失败；
  - `TslGame.exe` 退出时若 `Demos` 尚未刷盘完毕，将尾部录屏存入 `pending_tail_recording` 保留 **15 秒**宽限期继续匹配晚到回放，不再提前丢失粗剪；超时无新回放且确认 PUBG 回放关闭时在粗剪队列明确记录原因并保留原片。
- **托管便携 OBS 与外置 OBS 生命周期边界防护**：禁止在托管便携 OBS 运行期间直接覆写 `basic.ini` / `PUBGAutoRec.json`；热参数走 `obs-websocket` 实时生效，结构性参数（分辨率、FPS、Track 4 开关、端口）仅对本程序托管启动的便携 `obs64.exe` 在空闲时优雅重启生效（录屏中推迟至本局结束后）；连接 `lite` 用户自备外置 OBS（活动场景集合非 `PUBGAutoRec`）时绝不修改其场景或终止其进程。

### 新增功能 (Added)

- **PUBG 回放（Demo）录制启动自检与无损外科手术式开启（`pubg_settings.rs`）**：启动自动定位并解析 `GameUserSettings.ini` 中的 `bUseClientReplay`；当处于关闭且游戏未运行时单行无损改写为 `bUseClientReplay=True`（原样保留 UTF-16LE/UTF-8 BOM、CRLF/LF、重复键 `PreloadingMaps` 与超长键位串 `CustomInputSettins`，首次备份 `.pubgautorec.bak` 并自动临时解除/恢复只读属性）并弹窗告知；若游戏已在运行则绝不写盘，改为弹窗 + 常驻警示条提醒在游戏内「设置 → 游戏玩法 → 功能 → 回放」开启，并在退游后自动复检修正（兜底网吧同步云端设置把回放关掉的场景）。
- **独立电脑音频 & 麦克风设备选择 + 多音轨录制与导出音轨剔除**：
  - 通过 `obs-websocket` v5 枚举 OBS 识别的全部物理与虚拟声卡设备，在「设置 → 录制与热键」独立选择「电脑音频设备」与「麦克风设备」并即时热生效（换网吧设备失效时自动回退 `default` 并温和提示）；
  - OBS 升级为多音轨 MP4 录制（`RecTracks=7`：Track 1 全混音预览、Track 2 纯电脑音频不含麦、Track 3 纯麦克风；可选启用 Track 4 `RecTracks=15` `wasapi_process_output_capture` 纯 PUBG 游戏原声且不混入 Track 1 防回声），FFmpeg 无损粗剪通过 `-map 0:v:0 -map 0:a? -c copy` 完整保留全音轨；
  - 单局与合集导出统一新增音轨选择器：**保留全部声音（`all`）** / **剔除麦克风（`exclude_mic`）** / **纯游戏原声（`game_only`）** / **静音（`mute`）**；老版本单音轨素材缺失目标音轨时自动回退 `0:a:0` 并推送温和提示，绝不崩溃。
- **磁盘持久化粗剪队列与素材库进度面板（`<cache_dir>/_rough_cut_queue.json`）**：原子持久化最近 20 条粗剪任务记录与重试上下文，启动自动将异常中断任务恢复为可重试失败项；素材库顶部新增 `RoughCutQueuePanel`，实时展示排队中、等待原片落盘、解析回放、逐段粗剪进度（`第 k/n 段`）与失败原因，提供「重试粗剪」「打开缓存目录」「清除」操作，严格守住“粗剪未全部校验通过绝不删原片”铁律。
- **Windows 系统托盘后台驻留与全任务退出保护**：启用 Tauri `tray-icon`，点击窗口 `×` 默认最小化至托盘继续录屏、粗剪与上传（可在设置切换）；双击托盘唤出主窗口，右键菜单严格包含 6 项（`打开主页面`、`PUBG 进程状态`、`录制状态`、`开始/停止录制`、`打开素材文件夹`、`退出`）；真正退出或更新重启前统一检查 **4 类活跃任务**（后台上传、正在录屏、正在粗剪、正在导出）并弹窗确认，确认后按序停录保 `moov`、取消上传导出并清理「下机即焚」临时凭证、向托管便携 `obs64.exe` 发送 `WM_CLOSE` 释放 U 盘文件占用锁。
- **顶栏与左栏精简重构**：删除左侧边栏底部重复的 OBS 按钮（保留顶栏右侧 OBS 状态按钮）；将顶栏左侧原 `F8 手动标记` 按钮替换为实时可点击的 **PUBG 进程状态胶囊**（`PUBG 运行中` / `PUBG 未运行`，`F8` 全局热键继续后台生效）。
- **「关于」设置页、红点更新提醒与方案 A 国内镜像安全自更新（`updater.rs`）**：
  - 设置页新增第 6 标签页「关于」，集中展示版本信息、更新源切换（GitHub 官方 / 国内加速镜像 `gh-proxy.com`、`ghfast.top` 与自定义 `https://` 前缀）、启动静默检查与预发布通道开关；检测到新版本时左栏「设置」按钮与设置页「关于」标签同步亮起红点；
  - 采用**方案 A**：拉取固定浮动标签 `latest-manifest` 下的 `latest.json`（免 `api.github.com` 限流且兼容预发布通道，404 时降级直连 GitHub API + `SHA256SUMS.txt`），流式下载独立 `.exe`（~6–8 MB）并强制 SHA-256 逐字节校验，经 `apply_update.cmd` 启动 `PUBGAutoRec_<ver>.exe --cleanup-old <old_exe>`，**新版成功初始化后**再严格限定在程序根目录内安全删除旧 `.exe`（零变砖、不覆盖配置与素材）；无网/离线网吧静默跳过不卡顿。

### 打包与发布 (Packaging & CI)

- **独立 `.exe` 产物与 5 项校验和**：`scripts/package-portable.ps1` 默认版本升级至 `alpha0.3`，在构建 `all` / `full` / `lite` 时同步输出独立主程序 `PUBGAutoRec-alpha0.3-win-x64.exe`（强制 `2 MB – 30 MB` 体积门禁）并纳入 `SHA256SUMS.txt`（`-Variant all` 生成 5 条校验记录）。
- **浮动 `latest-manifest` 自动发布流水线与模板校验**：`.github/workflows/build-windows.yml` 在 Ubuntu `test` 任务新增 `obs-templates/scene-template.json` 的 `jq` 校验；Windows 发布流程同步上传全部 6 个文件（4 个便携 ZIP + 独立 `.exe` + `SHA256SUMS.txt`），推送版本标签后自动生成并校验 `latest.json`（发布 `alpha`/`beta`/`rc` 时保留既有 `stable` 记录）覆写上传至非预发布浮动 Release 标签 `latest-manifest`（`--latest=false`，不抢占仓库 Latest 徽章）。
- **向后兼容 `alpha0.1` / `alpha0.2`**：`config.json` 与 `events.json` 所有新增字段均启用 `#[serde(default)]`，老版本便携配置与单音轨素材直接兼容。

---

## [alpha0.2] (0.2.0-alpha.2) - 2026-12-28

在保持主程序「零账号、纯离线、免 VPN、极小体积」定位不变的前提下，新增开放外置上传插件系统（Plugin Protocol v1）、4 个轻量原生 Rust 官方参考插件、网吧「下机即焚」临时凭证隔离与后台非阻塞上传工作流。

### 新增功能 (Added)

- **开放外置上传插件引擎（Plugin Protocol v1）**：主程序扫描 `./plugins/<id>/plugin.json`（不装插件时零网络请求、零登录入口、零体积膨胀），通过语言无关的 UTF-8 JSONL 标准输入/输出驱动子进程，支持 `native` / `python` / `node` 三类白名单运行时，实现同插件串行防冲突、跨插件并发上传。
- **4 个轻量原生 Rust 官方参考插件**（单文件 `.exe`，零运行时依赖）：
  - **`webdav`**：通用 WebDAV / OpenList 流式上传（兼容 123云盘、坚果云、群晖/飞牛 NAS 与 OpenList），支持 `PROPFIND` 鉴权、逐级 `MKCOL` 自动建目录与分块流式 `PUT` 实时速率上报；
  - **`pan115`**：115 网盘扫码直连（支持 `alipaymini`/`wechatmini`/`qandroid`/`tv`/`web` 防互踢终端及粘贴 Cookie 兜底）、纯 Rust `ec115` 加密握手与 SHA1 秒传（含 `status == 7` 二次抽样校验）以及阿里云 OSS V1 签名分片直传；
  - **`bilibili`**：B 站 BiliTV 端扫码登录 + `upos` 多线路并发分片直传 + `/x/vu/app/add` App 接口投稿（规避网吧公共 IP 触发 Web 端极验验证码，可选切换 Web 接口）+ 复用内置 FFmpeg 可选自动抽帧封面；
  - **`douyin-assist`**：抖音零风控半自动发布助手，一键复制标题与话题文案、打开 `creator.douyin.com` 发布页并在资源管理器中高亮定位成片。
- **后台非阻塞上传 UI 与动态表单**：新增 Schema 驱动的 `UploadModal`（插件切换、内置二维码渲染、动态上传表单、实时进度/速率/取消、结果链接复制与打开）、`TopBar` 后台上传进度胶囊（关闭弹窗不中断上传）、`ExportProgressModal` 导出完成「一键上传」按钮、`FoldersView` 已导出成片「上传」按钮，以及 `SettingsModal` 第 5 标签页「上传插件」。
- **导出成片元数据关联（`<export_dir>/_export_meta.json`）**：导出成片成功时自动原子记录对局地图、击杀、排名与标题（保留最近 200 条），支持在上传表单中通过 `{{map}}`、`{{kills}}`、`{{rank}}`、`{{date}}`、`{{filename}}`、`{{title}}` 模板变量自动预填标题与文件名。
- **开发者协议规范与 Rust SDK**：新增 [`docs/PLUGIN_PROTOCOL.md`](./docs/PLUGIN_PROTOCOL.md) 开放插件协议 v1 完整规范（含零依赖 Python 起步模板与 Rust SDK 起步示例），并新增工作区共享 SDK crate `crates/pubgautorec-plugin-sdk`。

### 安全与可靠性 (Security & Reliability)

- **网吧「下机即焚」双目录密钥隔离**：强制拆分非敏感配置目录（`PUBGAUTOREC_PLUGIN_DATA_DIR`）与敏感凭证目录（`PUBGAUTOREC_PLUGIN_SECRET_DIR`）。在「设置 → 上传插件」开启「下机即焚」（`ephemeral_auth_on_exit`）后，登录凭证仅存系统临时目录 `%TEMP%\PUBGAutoRec-session-<uuid>\<id>`，**全程永不写入用户 U 盘或 `./plugins/`**；退出软件时同步清空，且每次启动自动清扫上次崩溃/断电残留的临时会话目录（非敏感配置仍完整保留）。
- **Windows Job Object 子进程树回收与路径安全**：严格拒绝 `entry` 路径中的 `..` / 绝对路径 / 符号链接越权与不兼容的 `api_version`；取消上传或扫码时先发送 `{"action":"cancel"}` 给予 2 秒优雅退出窗口，超时或主程序退出时经由 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 回收整棵子进程树（含抽帧 `ffmpeg.exe`），零僵尸进程残留，且绝不破坏 `./exports/` 中的本地成片。
- **主窗口关闭上传保护（`CloseRequested`）**：存在活跃上传任务时拦截直接关窗并弹出确认对话框，用户确认后有序中止全部上传任务、清理临时凭证目录再安全退出。
- **向后兼容 `alpha0.1` 配置**：`config.json` 新增的 `plugins` 配置块支持默认回退，老版本便携包升级无需手动迁移配置。

### 打包与发布 (Packaging & CI)

- **四变体绿色便携打包与独立插件包**：扩展 `scripts/package-portable.ps1` 支持 `-Variant all|full|lite|obs|plugins`，新增输出独立官方插件包 `PUBGAutoRec-plugins-alpha0.2-win-x64.zip`（≤ 25 MB，顶层 `plugins/`，与 `full` 或 `lite` 解压至同一目录即合并）并纳入 `SHA256SUMS.txt`；`full` 与 `lite` 仅预置空 `plugins/` 目录，保持主包零膨胀。
- **GitHub Actions CI 升级**：Linux `test` 任务同步覆盖 `pubgautorec-core`、`pubgautorec-plugin-sdk`、4 个官方插件单元测试及 `plugin.json` 校验；Windows 发布流程自动构建并打包全部 4 个便携 ZIP 与 `SHA256SUMS.txt`。

---

## [alpha0.1] (0.1.0-alpha.1) - 2026-12-28

首个公测便携版本，面向 Windows 10/11 (x64) 网吧与本地环境，实现纯离线、免登录的 PUBG 自动录屏、事件解析粗剪与稀疏时间轴精剪导出闭环。

### 新增功能 (Added)

- **OBS `30.2.3` 便携自动录屏与 `obs-websocket` v5**：内置精简便携版 OBS Studio `30.2.3`（`--portable --minimize-to-tray --disable-updater --multi`，监听 `127.0.0.1:44551`），按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动探测编码器，支持动态分辨率、桌面音频 + 麦克风混音至 Track 1、游戏捕获/显示器捕获切换与手动启停录制。
- **PUBG `Demos` 回放解析与自伤/下饭识别**：自动监听 `%LocalAppData%\TslGame\Saved\Demos`，解析 `PUBG.replayinfo`、`groggy*`、`kill*`、`ReplaySummary*`（兼容旧版 `+1` 反混淆与抗字段改名有序 `IndexMap` 降级），精准提取本人击倒（`knockout`）、击杀（`kill`）、被击倒（`knocked`）与阵亡（`death`），并识别自雷、摔死、毒死等自伤下饭事件。
- **`F8` 手动标记与局前 TDM 抢救**：支持可自定义全局热键（默认 `F8`）随时标记喜剧/高光瞬间；在进入正式 BR 对局前于 TDM、街机或训练场打下的孤立 `F8` 标记，会在对局结束拆分时自动独立归档为 `*_Manual_0K` 虚拟对局，避免丢失。
- **无损粗剪与零破坏缓存清理**：配合 `1s` 关键帧间隔使用 FFmpeg `-c copy` 执行秒级无损粗剪，内置相邻事件聚类与非合并窗口中点防重叠钳制，持久化写入独立 `events.json` 脱钩 PUBG 20 盘回放限制；仅在全部粗剪片段存在、非空且 `events.json` 写入成功后才清理整局缓存原片。
- **45 分钟分段保护**：单段录屏持续超过配置阈值（默认 45 分钟）仍未触发 Demo 完局时自动分段轮换，保留期间 `F8` 标记并清理无事件大缓存，防止挂机或未开启游戏回放时写爆磁盘。
- **Outplayed 风格稀疏时间轴预览**：顶部横向对局条 + 左侧极窄导航 + 16:9 流播预览 + 底部整局长度稀疏时间轴（无素材区变黑不可操作、有素材区高亮可拖动微调精剪，支持缩放与事件类型筛选）。
- **跨局合集与隔离草稿**：新增「合集」视图，支持跨对局勾选与收藏筛选、拖拽排序和独立起止时间微调，变更仅持久化至 `_montage_draft.json`，不修改源对局的 `events.json`。
- **文件夹管理**：新增「文件夹」视图，支持一键打开 `clips/`、`exports/`、`cache/` 系统目录，并列表展示与直接预览 `./exports` 下已导出的成片 MP4。
- **文字/图片自定义水印与硬件加速导出**：支持文字水印（自动探测系统中文字体防乱码）及 PNG/WebP 图片水印（预览区实时叠加，支持一键复制到 `./assets/` 随便携包携带）；精确拼接导出优先使用 `h264_nvenc` 并自动回退 `libx264`，支持实时进度推送与中途取消。

### 打包与发布 (Packaging & CI)

- **三变体绿色便携打包与哈希校验**：`scripts/package-portable.ps1` 支持 `-Variant all|full|lite|obs`，可生成全量便携包（`PUBGAutoRec-alpha0.1-win-x64-portable-full.zip`）、无 OBS 轻量包（`PUBGAutoRec-alpha0.1-win-x64-portable-lite.zip`）、独立精简 OBS `30.2.3` 运行时包（`PUBGAutoRec-obs-30.2.3-slim-win-x64.zip`，顶层 `obs-portable/` 可与轻量包同目录解压合并）及 `SHA256SUMS.txt`。
- **GitHub Actions 自动化构建与 Release 发布**：配置 `.github/workflows/build-windows.yml`，在 Linux Runner 自动执行核心引擎与前端测试构建，在 Windows Runner 自动编译并打包全套 3 个便携包与 `SHA256SUMS.txt`，推送 `v*` / `alpha*` 标签时自动发布 GitHub Release。

### 可靠性与兼容性 (Reliability)

- **跨网吧缺失盘符/图片回退**：启动时校验 `config.json` 中的缓存、素材、导出目录及自定义水印图片路径，若换机后原盘符或文件不存在则自动回退至程序根目录默认路径并向界面发出提示，避免启动崩溃。
- **OBS `obs-transitions.dll` 保留防黑屏**：精简 OBS `30.2.3` 运行时阶段明确保留并校验 `obs-transitions.dll` 等核心模块，防止缺少默认转场插件导致录屏黑屏，同时规避 OBS 31+ 对高版本 NVIDIA 驱动的兼容性门槛。
- **`bIsLive=true` 活跃对局保护**：检测到新 `Demos` 子目录后执行完局就绪校验与文件占用重试，确认 `bIsLive == false && LengthInMS > 0` 后再触发停录与粗剪，防止开局写入阶段误停录。
- **无音轨 `anullsrc` 补齐**：FFmpeg 精确拼接前自动探测输入片段音轨，缺失音轨时自动补齐 `anullsrc` 静音流，确保多段 `concat` 稳定成功。
- **Windows 路径安全与动态 `asset_protocol_scope` 授权**：全面清洗生成目录与文件名中的 Windows 非法字符；启动及用户通过系统对话框选择跨盘符目录或水印图片时动态追加 Tauri `asset_protocol_scope` 授权，保障本地视频 Range 流播与水印预览正常加载。
