# PUBGAutoRec (`alpha0.4`) 捕获与性能重构、PUBG 2612.x 回放解析修复、UI 布局修复与 AI 诊断包设计文档

**日期**：2026-12-29  
**项目名称**：PUBGAutoRec（迭代基线：`Lord2333/PUBGAutoRec` `alpha0.3` / `0.3.0-alpha.3` @ `72647e37`）  
**目标版本**：`alpha0.4`（内部 SemVer 同步：`0.4.0-alpha.4`）  
**目标平台**：Windows 10 (2004+) / Windows 11 (x64) 绿色便携版（含单显台式机、网吧机器与双显卡 Optimus/MUX 游戏本）

---

## 1. 背景与实测问题根因（Intent & Real-World Root Causes）

在 `alpha0.3` 的实机 Windows 11 游戏本（**RTX 4070 Laptop**、2560×1440@60fps、PUBG **全屏模式**）实战测试与真实回放取证中，集中暴露出 4 大问题，经源码级复盘与 `obsproject/obs-studio@30.2.3` 逐行核对，全部根因已 100% 定位：

1. **已定位 Bug #1 — 前端两处布局缺陷（TopBar 位置与 SettingsModal 标签栏滚动条）**：
   - **TopBar PUBG 状态胶囊位置不佳**（`src/components/TopBar.tsx:195-317`）：`data-testid="topbar-pubg-status"` 当前放在左侧品牌区紧挨版本号，且使用 `text-[11px]`，与右侧 `text-[12px]` 的存储统计及 OBS 状态胶囊视觉割裂，未与 OBS 状态并列形成统一运行态指示区。
   - **SettingsModal 标签栏出现多余竖向滚动条与底部裁切**（`src/components/SettingsModal.tsx:1136-1203`、`src/index.css:53-56`）：弹窗容器采用 `flex flex-col max-h-[88vh] overflow-hidden`，但 TabBar（`L1166`）仅设置了 `overflow-x-auto` 而缺少 `shrink-0` 与 `overflow-y-hidden`，且 TabBody（`L1203`）缺少 `min-h-0`（Header/Footer 也缺少 `shrink-0`）。当「录制与热键」等高内容标签页撑满 `88vh` 触发 Flexbox 压缩时，因 `overflow-x-auto` 使 TabBar 成为滚动容器，CSS Flexbox §4.5 将其隐式 `min-height` 降至 `0`、CSS Overflow L3 §3.1 将计算值 `overflow-y` 强升为 `auto`，导致 TabBar 被垂直压扁 6–8px 并在 WebView2（Chromium 121+ 全局 `scrollbar-width: thin`）中绘制出带 `▲ ● ▼` 箭头的竖向滚动条。

2. **已定位 Bug #2 — OBS「游戏窗口」黑屏、「显示器捕获」黑屏，且「全屏游戏」1440p60 性能开销过高**：
   - **「游戏窗口」（`game_capture` `window` 模式）与 Track 4 进程音频抓错窗口**（`obs_controller.rs:28,339-340,453-456,1424-1425`）：
     - 硬编码 `window = "PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe"`（解码标题缺尾部空格；真实 PUBG UE4 窗口标题为 `"PUBG: BATTLEGROUNDS "`，中文客户端为 `"PUBG：绝地求生 "`），且 `priority = 2`（`WINDOW_PRIORITY_EXE`）。
     - 核查 OBS `30.2.3` `libobs/util/windows/window-helpers.c:297-319,449-473,524`：`WINDOW_PRIORITY_EXE` 下 `class_matches`（`UnrealWindow`）被**完全忽略**，且 `astrcmpi` 仅返回 `-1/0/+1`，所有非精确标题（含空标题辅助窗口与真实带尾空格的 PUBG 主窗口）均得 `rating = 1`。PUBG 运行时常驻双 `TslGame.exe` 进程及不可渲染辅助顶层窗口，`ms_find_window` 使用严格 `<` 比较，导致 Z 序靠前的无 SwapChain 辅助窗口永久胜出；一旦 `init_hook` 挂上该窗口（或注入失败置 `error_acquiring = true`），OBS 永久黑屏。而「全屏游戏」（`any_fullscreen`）直接走 `GetForegroundWindow()` 绕过了 `ms_find_window`，因此可捕获画面。
   - **「显示器捕获」（`monitor_capture`）在 `alpha0.3` 同样永久黑屏**（`obs_controller.rs:346-359`、`scene-template.json:49-58`）：
     - 仅写入 `{"method": 0, "monitor": 0, "capture_cursor": true}` 而**遗漏了 `"monitor_id"`**。OBS `30.2.3` Win8+ 的 `duplicator-monitor-capture.c:332-333,419` 忽略整型 `"monitor"`，默认 `"monitor_id" = "DUMMY"`，`find_monitor("DUMMY")` 返回 `NULL` 导致永久黑屏。
   - **「全屏游戏」1440p60 性能开销巨大的 4 重叠加根因**：
     1. **假硬件编码器检测 + 错误的 OBS `30.2.3` 编码器 ID**（`src-tauri/src/lib.rs:136-162`、`obs_controller.rs:55-71`）：`ffmpeg -encoders` 仅列出编译期编解码器，不检测真实显卡（Gyan.dev `ffmpeg.exe` 在任何电脑都会打印 `h264_nvenc`/`h264_amf`/`h264_qsv`）；若 probe 失败则退回 `obs_x264` CPU 软编；且 `obs_controller.rs:66-67` 使用的 `"amd_amf_h264"` 在 OBS `30.2.3` 中**根本不存在**（真实 ID 为 `"h264_texture_amf"`），`"obs_qsv11"` 已标记 `OBS_ENCODER_CAP_DEPRECATED`（真实 ID 为 `"obs_qsv11_v2"`）。
     2. **NVENC 预设触发 CUDA 3D 引擎竞争**（`obs_controller.rs:252-259`、OBS `obs-ffmpeg-nvenc.c:450-456`、`obs-nvenc.c:629,659-660,848-851`）：`recordEncoder.json` 未显式关闭 `psycho_aq`（默认 `true`，在 RTX 4070 的 3D/Compute SM 上运行 Spatial+Temporal AQ CUDA Shader，直接抢占 PUBG 1440p 渲染算力），同时启用了在 `CQP` 恒定质量下毫无收益却增加双遍分析开销的 `"multipass": "qres"`，以及高码率/高频 I 帧冲击硬盘 IO 的 `"keyint_sec": 1`（1440p60 CQP 21 持续 60–120+ Mbps 写盘）。
     3. **`game_capture` 以 120Hz 双倍频拷贝 1440p 后备缓冲**（`scene-template.json:27`、OBS `game-capture.c:834-842`、`d3d12-capture.cpp:298-307`）：`limit_framerate` 为 `false` 时 OBS 将采集间隔减半，60fps 录制实际触发最高 120 次/秒 DX12 `D3D11On12` `CopyResource` + `Flush()`。
     4. **双显卡笔记本 Optimus 跨卡风险与隐性预览开销**：便携 `obs64.exe` 若受 Windows 图形调度/省电策略影响运行在核显（iGPU）上，将导致 `game_capture` 退化为共享内存拷贝、`jim_nvenc` 回退至 `obs_nvenc_h264_cuda`（1440p60 约 332 MB/s PCIe/CPU 回读上传）；同时 `global.ini` 未显式设置 `PreviewEnabled=false`。

3. **已定位 Bug #3 — Windows Release 产物丢失全部运行日志且缺乏结构化会话台账**：
   - `src-tauri/src/main.rs:2` 设置 `windows_subsystem = "windows"`（无控制台），而 `src-tauri/src/lib.rs:50-53` 的 `init_tracing()` 仅输出到 `stdout`，导致全库 129 处 `tracing` 日志在 Windows 正式版中全部丢失；
   - `recorder_loop.rs` 与 `commands.rs` 未记录完整的录屏起止时长、体积、停止原因、回放解析细节、粗剪生成清单与剪辑/导出历史，且没有一键打包脱敏日志的入口，玩家遇到异常时无法提供可复现证据。

4. **已定位 Bug #4 — PUBG `2612.x` 真实回放解析出 `0K / 0 片段` 并触发缓存原片误删（真实样本取证：`91_MrDeng` 8 杀 7 击倒 #12）**：
   - 使用用户上传的真实回放归档（`match.bro.airoyale.pc-2018-44.steam.squad.as.2026.12.29.06.8503c3e7-...`，`GameVersion: "2612.1.2.7"`，`Baltic_Main` / `Erangel`，`RecordUserNickName: "91_MrDeng"`，`RecordUserId: "59946ce74e5ec06ced3fa5a6636dae46"` = `md5("76561199043431921")`，`LengthInMS: 971257`，真实含 **7 击倒 + 8 击杀 + 1 毒圈阵亡 = 16 个本人事件**，`numKills: 8`、`ranking: 12`，默认参数应规划出 **6 段高光素材**）直接跑 `alpha0.3` 的 `parse_demo_dir`，结果输出 `kills: 0, rank: Some(12), events: []`，复现并定位 5 处叠加解析 Bug + 1 处高危数据丢失缺陷：
     1. **[P0] 战队标签前缀击穿精确昵称匹配**（`pubg_demo.rs:744-798,166-177`）：`PUBG.replayinfo` 与 `ReplaySummary` 存裸昵称 `"91_MrDeng"`，而全部 `events/DBNO*` 与 `events/kill*` 中均带战队前缀（如 `"[NEXT] 91_MrDeng"`）；且受现有语义约束，`player_nickname_override` 仅在 `RecordUserNickName` 为空时兜底，无法绕过战队标签差异；同时权威账号 ID 就在数据内（`ReplaySummary.recordUserId` / `uniqueId = "76561199043431921"` 直接匹配 `instigatorNetId`/`victimNetId`，`PUBG.replayinfo.RecordUserId` 为其小写 MD5）。
     2. **[P0] 击倒事件已从 `groggy` 更名为 `DBNO`**（`pubg_demo.rs:698-722`）：真实回放含 22 个 `events/DBNO0..21`（`"group": "DBNO"`，内层 `"bDBNO": true`），`groggy*` 为 0，导致 7 次击倒全部静默跳过。
     3. **[P0] `ReplaySummary0` 开局零值存根锁死 `kills = 0`**（`pubg_demo.rs:211-223,245-265`）：PUBG 写入 3 份摘要——`ReplaySummary0`（`time1: 0, numPlayers: 0, ranking: 0, numKills: 0`）、`ReplaySummary1`（`time1: 971257, ranking: 12, numKills: 8`）、`ReplaySummary2`（`time1: 86400000, ranking: 12, numKills: 8`）。`alpha0.3` 用 `if summary_kills.is_none()` 首次命中 `ReplaySummary0` 即锁死 `Some(0)`，丢弃了终局 `numKills: 8`；且字典序排序在 `>= 10` 份摘要时会把 `ReplaySummary10` 排在 `ReplaySummary2` 前。
     4. **[P1] `events/*.data` Base64 解码混合明文与 `-1` 移位混淆**（`pubg_demo.rs:488-513`）：`DBNO*`/`kill*` 的 `events/*.data` Base64 解码后为明文 JSON，而 `ReplaySummary*`/`Etc*`/`level*` Base64 解码后为 `-1` 移位 JSON（需 `+1` 还原）；`decode_outer_data_to_map` 缺少 `+1` 回退导致 `events/ReplaySummary*` 全部失败。
     5. **[P1] `bAllDeadOrWin: true` 导致组排团灭误判 `#1`**（`pubg_demo.rs:276-280`）：真实第 12 名团灭局中 `bAllDeadOrWin` 亦为 `true`（含义为全队阵亡或吃鸡），当缺少 `ReplaySummary` 且未匹配到本人阵亡事件时会误报吃鸡 `#1`。
     6. **[P0 数据丢失放大] 零事件缓存原片静默删除**（`recorder_loop.rs:1030-1042`）：上述 Bug 使 `parse_demo_dir` 返回 `Ok(kills=0, events=[])`，`export_clip_batch` 判定 `BatchOutcome::NoEvents` 后按默认 `delete_zero_event_cache = true` 直接删除整局 OBS 缓存原片，导致 8 杀对局录屏彻底丢失。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **修复 TopBar 与 SettingsModal 布局缺陷**：将 TopBar PUBG 进程状态胶囊移至右侧「缓存/素材统计」与「OBS 状态胶囊」之间并统一高度、字号与基线；彻底根治 SettingsModal 6 标签栏在任意视口高度下出现竖向滚动条与底部裁切的问题。
2. **OBS 捕获全模式可用 + 低开销性能重构（方案 A）**：
   - 修复现有 3 种捕获模式（`Game` 游戏窗口、`GameFullscreen` 全屏游戏、`Display` 显示器捕获）并新增第 4 种捕获模式 **`WindowWgc`（窗口捕获 · WGC 无注入）**；
   - 引入基于 `obs-websocket` v5 的动态 PUBG 窗口发现与主显示器 `monitor_id` 自动发现；
   - 以 **Windows DXGI 适配器枚举 + OBS 官方探测程序（`obs-nvenc-test.exe` / `obs-amf-test.exe` / `obs-qsv-test.exe`）** 替代虚假的 `ffmpeg -encoders` 检测，修正 OBS `30.2.3` 编码器 ID（`jim_nvenc` / `h264_texture_amf` / `obs_qsv11_v2` / `obs_x264`）；
   - 切换为零 CUDA 3D 竞争的 NVENC/AMF/QSV 低开销录制预设并开启 `game_capture` `limit_framerate: true` 与 `PreviewEnabled=false`；
   - 提供尊重便携性的双显卡笔记本（Optimus/MUX，如 RTX 4070 Laptop）显卡运行态检测、跨 GPU WGC 兼容保障与显式用户授权的高性能独显偏好管理。
3. **彻底修复 PUBG `2612.x` 回放解析与防误删缓存铁律**：升级 `pubg_demo.rs` 为两阶段解析器（Pass 1 择优终局 `ReplaySummary`、Pass 2 兼容 `DBNO*`/`groggy*`/`kill*`），建立「`NetId` → `MD5(NetId)` → 去战队标签昵称（保留 `player_nickname_override` 仅在 `RecordUserNickName` 为空时兜底）」三级身份匹配体系，修补 `bAllDeadOrWin` 误判与 4ms 落盘竞态，并在 `recorder_loop.rs` 增加「摘要有击杀但 0 战斗事件绝不删缓存」防误删保护，配齐基于真实 `2612.x` 格式的脱敏回归测试夹具。
4. **结构化运行日志与内置 `agent.md` 的时间戳 `.zip` 诊断包**：在 Windows Release 下通过内存 `tracing` 环形缓冲 + 单文件滚动防崩溃日志 + `SessionJournal` 五大结构化台账完整记录会话环境、OBS 生命周期/性能、录屏段（时长/体积/处置）、回放粗剪与剪辑导出上传全链路，并在「设置 → 关于」提供一键导出严格脱敏的 `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`（内置面向 AI 排查的精简 `agent.md`）。

### 非目标（Non-Goals）
- 不引入 HEVC/AV1 录制格式切换（`alpha0.4` 维持高兼容性 H.264 MP4 + `-c copy` 无损粗剪，避免老旧播放器/剪映/网页预览兼容问题）。
- 不自动篡改网吧或用户全局 Windows 注册表（双显卡 `UserGpuPreferences` 必须由用户显式点击启用，且提供一键移除还原）。
- 不将原片 `.mp4` 或完整 PUBG `.demo` 二进制打包进诊断 `.zip`（诊断包保持轻量化文本/JSON，目标压缩后 < 500 KB，可直接拖入 AI 对话框或 GitHub Issue）。
- 不改动现有 6 个设置标签页的数量与整体深色视觉语言（诊断包卡片集成在「关于」标签页，显卡/编码器状态集成在「录制与热键」标签页）。

### 反目标（Anti-Goals）
- **绝不因解析异常误删玩家缓存原片**：只要 `ReplaySummary` 报告 `kills > 0` 而匹配到的战斗事件为 `0`，严禁按「零事件对局」删除缓存 MP4，必须保留原片、将粗剪队列标为 `Failed` 并提示排查。
- **绝不静默污染网吧/便携机器注册表**：启动时严禁未经用户操作写入 `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`；用户未点击启用前，仅做只读检测与状态提示。
- **绝不泄露任何凭据或敏感路径到诊断包**：诊断包严禁读取 `<plugins>/*/data/secrets/`、`%TEMP%/pubgautorec-secrets-*` 或 `PUBG.replayinfo` 的 `ReportToken` JWT；所有配置文件、应用日志、OBS 日志与 JSON 字段必须先过统一脱敏管道再写入 `.zip`。
- **绝不引入对用户外置 OBS 的破坏性操作**：延续 `alpha0.3` 铁律，当检测到连接的不是本程序托管的 `PUBGAutoRec` 场景集合时，严禁修改其场景源、编码器配置、注册表首选项或重启其进程。
- **绝不阻塞录制主循环**：硬件编码器探测、OBS 窗口/显示器属性枚举、诊断包打包与 `GetStats` 采样均须带严格超时并异步/降级执行，单个探测失败绝不可阻塞录屏或主界面交互。

---

## 3. 全局约束（Global Constraints）

在继承 `alpha0.1`、`alpha0.2` 与 `alpha0.3` 全部约束的基础上，补充 `alpha0.4` 约束：

1. **版本号同步**：对外展示版本升级为 **`alpha0.4`**，内部 SemVer 统一同步为 **`0.4.0-alpha.4`**（同步覆盖工作区 `Cargo.toml`、`crates/*`、`plugins/*`、`src-tauri`、`package.json`、`tauri.conf.json`、`APP_DISPLAY_VERSION`/`APP_SEMVER`、`CHANGELOG.md` 与全部发布产物）。
2. **向后兼容旧配置与旧素材（`#[serde(default)]`）**：
   - `CaptureMode` 新增 `WindowWgc`（序列化为 `"window_wgc"`），既有 `"game"` / `"game_fullscreen"` / `"display"` 完全兼容；
   - `AppConfig` 及所有新增/扩展结构体字段（如可选诊断包偏好字段、BootstrapState 新增字段 `gpu_diagnostics` / `diagnostic_summary` 等）均须标注 `#[serde(default)]`，确保从 `alpha0.1`–`alpha0.3` 无缝升级不报反序列化错误。
3. **Rust 依赖克制与 `Cargo.lock` 复用**：
   - **`md-5 = "0.10"`** 与 **`regex = "1"`** 已存在于 `alpha0.3` `Cargo.lock`（分别为 `0.10.6` 与 `1.13.2`），直接在 `crates/pubgautorec-core/Cargo.toml` 声明即可复用，零新增传递依赖；
   - **`.zip` 诊断包写入**：在 `crates/pubgautorec-core/Cargo.toml` 引入 **`zip = { version = "2", default-features = false, features = ["deflate"] }`**（复用 `Cargo.lock` 中已有的 `flate2 1.2.0` 与 `crc32fast 1.5.6`，禁用 `bzip2`/`zstd`/`aes`/`time` 额外特性），确保输出标准 Deflate 压缩、UTF-8 文件名标志位（`0x0800`）完备的跨平台 `.zip`；
   - **Windows 原生 API**：继续复用 `crates/pubgautorec-core/Cargo.toml` 中已有的 `windows-sys = "0.59"`，按需开启 `Win32_System_Registry`、`Win32_System_LibraryLoader` 等特性；DXGI 适配器枚举可通过 `dxgi.dll` 动态加载 `CreateDXGIFactory1`（约 50 行隔离在 `#[cfg(windows)]` 模块内，无需引入重型 `windows` crate）。
4. **OBS `30.2.3` 源码对齐约束**：
   - 编码器 ID 严格使用 OBS `30.2.3` 实测注册值：`"jim_nvenc"`、`"h264_texture_amf"`、`"obs_qsv11_v2"`、`"obs_x264"`；
   - 窗口匹配常量更新为 `PUBG_OBS_WINDOW = "PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe"`（含真实尾部空格）且默认 `priority: 0`（`WINDOW_PRIORITY_CLASS`），运行期由动态窗口发现覆盖为实时精确值；
   - `window_capture` 鼠标键名严格为 `"cursor"`（与 `game_capture`/`monitor_capture` 的 `"capture_cursor"` 不同，已核对 `obs-studio@30.2.3/plugins/win-capture/window-capture.c:595`）。
5. **脱敏红线约束**：任何进入 `.zip` 的文件（含 `agent.md`、所有 `.json`、`app.log`/`prev.log` 与 `obs-logs/*.txt`）必须统一经过 `diagnostics::sanitize_diagnostic_text` / 递归 `serde_json::Value` 叶子脱敏（保留合法 JSON 语法）处理，并在单元测试中覆盖密码、`updater.custom_mirror_url` 内嵌账密、Bearer/Cookie、词边界锚定后的 B 站/115/WebDAV 密钥（且不误伤 `luid_hex`/`uuid`）、RTMP 推流码、Webhook URL、JWT 与含空格/中文/JSON `\\` 转义的 `C:\Users\<name>\` 路径脱敏断言。

---

## 4. 关键架构方案对比与最终选型（Approaches）

### 4.1 OBS 捕获与性能重构方案对比

| 方案 | 内容与优势 | 取舍 | 结论 |
| :--- | :--- | :--- | :--- |
| **方案 A（全面重构：修齐 3 模式 + 第 4 模式 `WindowWgc` + 真实 GPU/编码器探测 + 零 3D 竞争预设 + 双显卡优化）** | 彻底根治 `game_capture`/`monitor_capture`/Track 4 全部黑屏，为无边框/窗口玩家提供零注入 WGC 选项，通过关闭 `psycho_aq`/`multipass` + `limit_framerate: true` 显著降低 RTX 4070 Laptop 1440p60 全屏录制开销，并从根源解决双显卡与 AMD/Intel 机器编码器错配问题 | 改动覆盖 `obs_controller.rs`、`lib.rs`、`scene-template.json`、`package-portable.ps1` 与设置页 UI，需补齐 Windows 硬件探测单测/mock | **已选定**（用户确认） |
| **方案 B（仅修 `game_capture` 窗口匹配与 NVENC 预设）** | 改动较小、上线略快 | 留存「显示器捕获」永久黑屏、AMD/Intel 编码器 ID 失效与双显卡核显回退三大隐患，无法应对实机多硬件环境 | 未选 |

### 4.2 运行日志与诊断导出格式对比

| 方案 | 内容与优势 | 取舍 | 结论 |
| :--- | :--- | :--- | :--- |
| **方案 A：时间戳 `.zip` 诊断包（`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`）+ 内置精简 `agent.md`** | 一键打包多文件结构（AI 排错指引 `agent.md` + 机器可读 `summary.json` + 脱敏配置 + `app.log` + 队列快照 + 原始脱敏 OBS 多日志文件），Deflate 压缩后仅 ~30–120 KB；用户可直接拖给 AI 或发给开发者，AI 先读 `agent.md` 即可秒级定位根因 | `pubgautorec-core` 需引入轻量化 `zip` crate（复用现有 `flate2`/`crc32fast`） | **已选定**（用户确认） |
| **方案 B：单文件 `.txt` 拼接报告** | 零新 crate，记事本可直接打开 | 混杂 JSON、应用日志与多份 OBS 日志，体积大且不利于程序/AI 分文件精准检索 | 未选 |

---

## 5. 核心模块详细设计

### 5.1 UI 布局修复（TopBar 与 SettingsModal）

#### A. TopBar PUBG 状态胶囊位置与基线统一（`src/components/TopBar.tsx`）
- **结构调整**：
  - 左侧容器（`L195-249`）仅保留 `[Logo + PUBGAutoRec]` 与 `[版本徽章 alpha0.4]`；
  - 将 `<button data-testid="topbar-pubg-status">` 移入右侧状态容器（`L252-317`），置于 `[缓存 · 素材]` 与 `[OBS 状态胶囊]` 之间，最终从左到右严格呈现：
    `[后台上传胶囊?] → [缓存 · 素材] → [PUBG 状态胶囊] → [OBS 状态胶囊]`。
- **视觉统一**：
  - 将 PUBG 状态胶囊字号由 `text-[11px]` 统一为 `text-[12px]`，为上传胶囊、存储统计区、PUBG 胶囊与 OBS 胶囊统一补充 `whitespace-nowrap`，确保 PUBG 与 OBS 两枚状态胶囊高度、圆角、内边距与基线完全一致（窗口 `minWidth: 1024px` 下留有 300px+ 余量，无挤压折行风险）。
- **前端测试补强**：在 `src/components/__tests__/Alpha03Workbench.test.tsx`（或新增 `Alpha04Workbench.test.tsx`）保持现有 `data-testid` 断言不回归，并新增 DOM 顺序断言（`Node.DOCUMENT_POSITION_FOLLOWING`）验证 `storage -> topbar-pubg-status -> topbar-obs-status`。

#### B. SettingsModal 标签栏竖向滚动条根治（`src/components/SettingsModal.tsx`）
- 精确修复 Flexbox 收缩链与滚动容器溢出计算，确保 6 标签栏在任意窗口高度与任意高内容页（如「录制与热键」「关于」）下绝不垂直压扁、绝不渲染竖向滚动条：
  - Dialog Header（`L1139`）：添加 `shrink-0`；
  - 6-Tab Bar（`L1166`）：添加 `shrink-0 overflow-y-hidden`，即 `shrink-0 flex items-center gap-1 px-5 pt-2 border-b border-white/8 bg-[#10131A]/70 overflow-x-auto overflow-y-hidden`；
  - 单个 Tab `<button>`（`L1178`）：在 `whitespace-nowrap` 旁补充 `shrink-0`；
  - TabBody（`L1203`）：添加 `min-h-0`（`flex-1 min-h-0 overflow-y-auto p-5 space-y-4`），令所有超长内容严格局限在 TabBody 内部滚动；
  - Dialog Footer（`L3029`）：添加 `shrink-0`。

---

### 5.2 OBS 捕获修复、第 4 模式 WGC、真实硬件编码器探测、低开销预设与双显卡（Optimus）优化

#### A. 4 种捕获模式与场景预置零开销架构（`config.rs`、`obs_controller.rs`、`obs-templates/scene-template.json`）
1. **扩展 `CaptureMode` 枚举**（`#[serde(rename_all = "snake_case")]`）：
   - `Game`（`"game"`，默认）：`PUBG Game Capture`（`game_capture`，`capture_mode: "window"`）—— 锁定 PUBG 游戏渲染窗口，零拷贝且 Alt-Tab 切出防桌面隐私泄密，**推荐全屏与无边框玩家首选**；
   - `GameFullscreen`（`"game_fullscreen"`）：`PUBG Game Capture`（`game_capture`，`capture_mode: "any_fullscreen"`）—— 捕获任意独占全屏游戏，适合 RTX 4070 Laptop 等全屏独占玩家；
   - `WindowWgc`（`"window_wgc"`，**新增第 4 模式**）：`PUBG Window Capture`（`window_capture`，`method: 2` 即 `METHOD_WGC`）—— 通过 Windows Graphics Capture 零 DLL 注入捕获 PUBG 窗口，无反作弊/覆盖层冲突、跨双显卡可用、Win11 下 OBS 自动调用 `IsBorderRequired(false)` 消除黄框（`libobs-winrt/winrt-capture.cpp:397`），**推荐无边框窗口 / 窗口化玩家使用**（设置页明确标注：独占全屏模式请优先使用「游戏窗口」或「全屏游戏」）；
   - `Display`（`"display"`）：`PUBG Display Capture`（`monitor_capture`）—— 捕获主显示器画面，双显卡下经 WGC 跨 GPU 可用，作为兜底模式。
2. **场景预置 3 视频源 + 零闲置开销热切换**：
   - `PUBGAutoRec.json`（及 `obs-templates/scene-template.json`）同时预置 3 个视频源，均配置完整画布缩放边界（`align: 5`, `bounds_type: 2`, `bounds_align: 0`, `bounds: { x: base_cx, y: base_cy }`），仅将当前激活模式对应场景项设为 `visible: true`（已核实 OBS `30.2.3` `duplicator-monitor-capture.c:544-553` 与 `window-capture.c:606-627` 在 `visible: false` 时立即释放采集会话，**零后台开销**）：
     - `PUBG Game Capture`（`id: "game_capture"`, `uuid: ...0001`）：`window: PUBG_OBS_WINDOW`, **`priority: 0`**（`WINDOW_PRIORITY_CLASS`）, **`limit_framerate: true`**, `capture_cursor: true`, `anti_cheat_hook: true`, `hook_rate: 2`；
     - `PUBG Window Capture`（`id: "window_capture"`, `uuid: ...0006`）：`window: PUBG_OBS_WINDOW`, **`method: 2`**（`METHOD_WGC`）, **`priority: 0`**（`WINDOW_PRIORITY_CLASS`）, **`cursor: true`**, **`client_area: true`**, `force_sdr: false`；
     - `PUBG Display Capture`（`id: "monitor_capture"`, `uuid: ...0004`）：`method: <0 或双显卡时 2>`, **`monitor_id: "\\\\.\\DISPLAY1"`**（静态兜底，绝不留空掉入 `"DUMMY"` 黑屏）, `capture_cursor: true`。
   - 同步修复 Track 4 `PUBG Game Audio`（`wasapi_process_output_capture`）：`window: PUBG_OBS_WINDOW` + **`priority: 0`**（`WINDOW_PRIORITY_CLASS`）。
   - **升级兼容与非托管 OBS 兜底（工程决策）**：
     - 若运行期 `apply_capture_mode(WindowWgc)` 连接的是**本程序托管的便携 OBS**（`managed_obs_pid != 0`），因启动前 `sync_portable_obs_if_present` 已写入包含 `PUBG Window Capture` 的 `PUBGAutoRec.json`，正常情况下该源直接存在；若极端场景下仍缺失（`GetSceneItemId` 报错），则在空闲时优雅重启托管 OBS 以重写配置；
     - 若附着到的是**已运行的外置/孤儿 OBS**（`managed_obs_pid == 0`，受反目标 #4 约束严禁强杀或重启）且其 `PUBGAutoRec` 场景尚未包含 `PUBG Window Capture`，则不触发重启，保持原有可用模式并向前端返回清晰提示：“当前连接的外部 OBS 场景缺少「PUBG Window Capture (WGC)」源，请重启 OBS 或重新导入 `PUBGAutoRec` 场景后再切换至 WGC 模式”（非 `WindowWgc` 模式对缺失的 `PUBG Window Capture` 项静默跳过隐藏操作，避免报错）。

#### B. 动态 PUBG 窗口发现与主显示器 `monitor_id` 自动发现（`obs_controller.rs`、`src-tauri/src/lib.rs`）
1. **动态 PUBG 窗口发现（彻底根治尾空格、中文客户端与启动期挂死）**：
   - 在 `ObsClient` 新增 `discover_pubg_window(&self, input_name: &str) -> Result<Option<String>, AppError>`，调用 `obs-websocket` v5 `GetInputPropertiesListPropertyItems(inputName, "window")`；
   - 匹配算法 `pick_pubg_obs_window(items)`：按右侧最后两个 `:` 拆分每个启用项的 `itemValue` 为 `(title_escaped, class, exe)`（因为 OBS 已将标题内 `:` 转义为 `#3A`），优先匹配 `class.eq_ignore_ascii_case("UnrealWindow") && exe.eq_ignore_ascii_case("TslGame.exe")`；次选 `exe.eq_ignore_ascii_case("TslGame.exe")` 且标题含 `PUBG`/`BATTLEGROUNDS`/`绝地求生`。
   - **触发时机**：① OBS WebSocket 连接成功且当前 `pubg_running == true`；② `pubg_running` 从 `false → true` 后延迟探测序列（第 3s、8s、15s，待 UE4 `UnrealWindow` 完成 BattlEye 启动并建窗后自动命中，一旦发现即停止重试）；③ 用户热切换至 `Game` 或 `WindowWgc`。
   - **应用动作**：仅对托管 `PUBGAutoRec` 场景集合，将发现到的精确 `window` 串连同 `priority: 0`（及 `limit_framerate: true`）通过 `SetInputSettings` 同步至 `PUBG Game Capture`、`PUBG Window Capture` 与（若启用 Track 4）`PUBG Game Audio`；同时该 `SetInputSettings` 调用在 OBS `game_capture` 内部会清零 `error_acquiring` 标志，自动从启动早期钩子注入失败中恢复。
2. **动态主显示器 `monitor_id` 自动发现**：
   - 在 `ObsClient` 新增 `discover_primary_monitor_id(&self) -> Result<Option<String>, AppError>`，查询 `GetInputPropertiesListPropertyItems("PUBG Display Capture", "monitor_id")`；
   - 匹配算法 `pick_primary_monitor_id(items)`（已核实 `obs-studio@30.2.3/plugins/win-capture/duplicator-monitor-capture.c:819-839`）：① 优先匹配 `itemName` 含 `@ 0,0` 或 `(Primary Monitor)` 或 `主显示器` 的启用项（Windows 主显示器原点恒为 `0,0`，完全免疫系统语言差异）；② 次选第一条非空启用项；③ 静态回退 `"\\\\.\\DISPLAY1"`。
   - **触发时机**：OBS 连接成功初始化及切换到 `CaptureMode::Display` 前执行，写入 `monitor_id`（并在检测到双显卡系统时同步设置 `method: 2` 即 `METHOD_WGC`，单显卡系统保持 `method: 0` 即 `METHOD_AUTO` 让 DXGI 桌面复制发挥最低开销）。

#### C. 真实 Windows 硬件 GPU 与编码器探测（源码核实 OBS `30.2.3`）
1. **彻底废除 `ffmpeg -encoders` 假检测**（`src-tauri/src/lib.rs:136-162`），新增跨平台可单测模块 `crates/pubgautorec-core/src/gpu_probe.rs`：
   - **第 1 步 — Windows DXGI 适配器枚举与确定性 `is_discrete` / `is_hybrid_laptop` 判定（工程决策）**：
     - 通过动态加载 `dxgi.dll` 的 `CreateDXGIFactory1` → `EnumAdapters1` → `GetDesc1`，跳过 `DXGI_ADAPTER_FLAG_SOFTWARE` 与微软基本渲染驱动（`VendorId == 0x1414`），产出结构化列表 `Vec<GpuAdapterInfo>`（`index`, `name`, `vendor_id`, `device_id`, `dedicated_vram_mb`, `luid_hex`, `is_discrete`）；
     - **确定性 `is_discrete` 分类规则**（解决 `DXGI_ADAPTER_DESC1` 无独立标志位、且 AMD Ryzen 780M/890M 等 APU 核显在 BIOS 分配 2–4 GB UMA 显存时易被单纯显存阈值误判为独显的问题）：
       - **NVIDIA（`0x10DE`）**：恒判定为 `is_discrete = true`；
       - **Intel（`0x8086`）**：默认 `is_discrete = false`；仅当名称含 `Arc` 且不含 `UHD`/`Iris`/`HD Graphics` 且（显存 ≥ 2048 MB 或名称显式含独显型号如 `A3`/`A5`/`A7`/`B5`/`Pro`）时判为 `is_discrete = true`；
       - **AMD（`0x1002`）**：名称匹配已知 APU/集显特征（`Radeon(TM) Graphics`、`Radeon Graphics`、`780M`/`890M`/`760M`/`680M`/`660M`/`Vega`、无 `RX`/`Pro`/`FirePro` 独显标识的移动端集显），或系统中同时存在另一厂商更高独立显存的独显（如 RTX 4070 Laptop 8 GB）时，判为 `is_discrete = false`；独立显卡（含 `RX ` / `Radeon Pro` / 高显存非集显命名）判为 `is_discrete = true`；
       - **`is_hybrid_laptop`**：`adapters.len() >= 2 && adapters.iter().any(|a| a.is_discrete) && adapters.iter().any(|a| !a.is_discrete)`。
   - **第 2 步 — OBS `30.2.3` 原生探测程序 + 黑名单双重校验**（源码核实 `obs-nvenc-test.c`、`obs-amf-test.cpp`、`obs-qsv-test.cpp` 与 `obs-ffmpeg.c:85-188`）：
     - **NVENC（`jim_nvenc`）**：
       - *关键源码发现*：OBS `30.2.3` 的 `obs-nvenc-test.c:76-88` 在调用 `nvEncOpenEncodeSessionEx` **之前**就置 `is_nvidia=true`，且无黑名单过滤（GT 1030 / MX150 / MX350 / MX450 等无 NVENC 芯片的 NVIDIA 卡由 OBS 主模块 `obs-ffmpeg.c:85-129` 的 `blacklisted_adapters` 按 `DeviceId` 过滤）；而 `obs-nvenc-test.exe` 若找不到 `nvEncodeAPI64.dll` 或驱动版本低于 OBS 30.2.3 `NVENC_COMPAT_VER`，会**空输出并以 exit code `0` 退出**（内置 2.5s watchdog，超时退出码 `STATUS_TIMEOUT`）。
       - *探测判据*：DXGI 存在至少一块 `VendorId == 0x10DE && !is_nvenc_blacklisted(device_id)` 的 NVIDIA 适配器，**且**：若 `<obs_root>/bin/64bit/obs-nvenc-test.exe` 存在，则带 `CREATE_NO_WINDOW`（4s 超时）运行并解析 stdout INI 确认至少一个节 `is_nvidia=true`；若为 `lite` 包无便携 OBS，则回退校验 `LoadLibraryW("nvEncodeAPI64.dll")` 可加载。
     - **AMF（`h264_texture_amf`）**：
       - *源码核实*：`obs-amf-test.cpp` 加载 `amfrt64.dll` 并实际创建 `AMFVideoEncoderVCE_AVC` 组件，输出 `[0]\nis_amd=true\nsupports_avc=true...`（失败则输出 `[error]\nstring=...`，exit code 均为 `0`，内置 2.5s watchdog）。
       - *探测判据*：DXGI 存在 `VendorId == 0x1002` 适配器，**且**：若 `obs-amf-test.exe` 存在，解析 stdout 无 `[error]` 且至少一个节 `supports_avc=true`；`lite` 包回退校验 `amfrt64.dll` 可加载。
     - **QSV（`obs_qsv11_v2`）**：
       - *源码核实*：`obs-qsv-test.cpp` 通过 oneVPL `MFXLoad` + `MFX_IMPL_TYPE_HARDWARE` 探测，输出 `[0]\nis_intel=true\nis_dgpu=...\nsupports_hevc=...\nsupports_av1=...`（失败输出 `[error]`，exit code `0`，内置 10s watchdog；`obs-qsv11-plugin-main.c:86` 以 `adapter->is_intel` 判定 AVC 支持）。
       - *探测判据*：DXGI 存在 `VendorId == 0x8086` 适配器，**且**：若 `obs-qsv-test.exe` 存在（6s 超时），解析 stdout 无 `[error]` 且至少一个节 `is_intel=true`；`lite` 包在无 NVENC/AMF 时按 DXGI Intel 适配器启用。
     - **软件兜底（`obs_x264`）**：上述 3 项硬件探测全部未通过时回退 `ObsX264`，并在界面推送明确性能提醒（“未检测到可用硬件编码器，当前使用 CPU 软编，高分辨率下可能影响帧率”）。
   - **优先级**：`JimNvenc ("jim_nvenc")` > `AmdAmfH264 ("h264_texture_amf")` > `ObsQsv11 ("obs_qsv11_v2")` > `ObsX264 ("obs_x264")`。
   - **修正 `ObsEncoder::as_obs_id()`**（`obs_controller.rs:62-71`）：
     - `JimNvenc => "jim_nvenc"`
     - `AmdAmfH264 => "h264_texture_amf"`（修复原 `"amd_amf_h264"` 不存在问题）
     - `ObsQsv11 => "obs_qsv11_v2"`（升级脱离废弃的 `"obs_qsv11"`）
     - `ObsX264 => "obs_x264"`

#### D. 零 3D 竞争低开销录制预设与打包完整性校验（`obs_controller.rs`、`scripts/package-portable.ps1`）
1. **重写 `render_record_encoder_json`（全部键名已核实 OBS `30.2.3` 源码）**与 `basic.ini` `keyint_sec=2`：
   - **NVENC（`jim_nvenc`）**（零 CUDA 3D/Compute SM 竞争，纯专用 NVENC 硬件编解码单元）：
     ```json
     {
       "rate_control": "CQP",
       "cqp": 22,
       "keyint_sec": 2,
       "preset2": "p3",
       "tune": "hq",
       "multipass": "disabled",
       "psycho_aq": false,
       "lookahead": false,
       "bf": 0,
       "profile": "high"
     }
     ```
     *工程收益*：关闭 `psycho_aq` 与 `lookahead` 消除全部 CUDA 3D 引擎竞争；关闭 `multipass` 消除 CQP 下无意义的双遍开销；`preset2: "p3"` + `bf: 0` 降低 RTX 4070 编码延迟与显存占用；`cqp: 22` + `keyint_sec: 2` 在保持 1440p60 清晰度与 ≤2s `-c copy` 定位精度的前提下大幅削减写盘码率与 I 帧尖峰。
   - **AMF（`h264_texture_amf`）**：`{"rate_control": "CQP", "cqp": 22, "keyint_sec": 2, "preset": "speed", "bf": 0, "profile": "high"}`（核实 `texture-amf.cpp:1391-1433`，CQP 模式下 AMF 自动不启用 VBAQ，零额外着色器开销）。
   - **QSV（`obs_qsv11_v2`）**：`{"rate_control": "ICQ", "icq_quality": 22, "keyint_sec": 2, "target_usage": "TU6", "latency": "normal", "bframes": 0, "profile": "high"}`（核实 `obs-qsv11.c:169-191,316-338,442-473`）。
   - **x264（`obs_x264`）**：`{"rate_control": "CRF", "crf": 23, "keyint_sec": 2, "preset": "superfast", "profile": "high"}`。
2. **禁用隐性 OBS 画布预览（同步模板）**：在 `render_global_ini()` 与静态模板 **`obs-templates/global.ini`**（`scripts/package-portable.ps1:390` 会直接打入发布包）的 `[BasicWindow]` 下同步显式写入 `PreviewEnabled=false`，防止用户意外展开托盘 OBS 窗口时产生二次渲染开销。
3. **OBS 运行时性能采样与段基线差值（工程决策）**：
   - `ObsClient` 新增 `get_stats(&self) -> Result<ObsStats, AppError>`（调用 `obs-websocket` v5 `GetStats`，完整读取 7 个字段：`activeFps`、`averageFrameRenderTime`、`renderSkippedFrames`、`renderTotalFrames`、`outputSkippedFrames`、`outputTotalFrames`、`cpuUsage`）；
   - 因 OBS 的 skipped/total 帧计数为进程累计值，必须在 **`start_recording()` 成功瞬间采集段起始基线**，并在录屏期间每 30 秒及 `stop_recording()` 瞬间采样，精确计算单段渲染/编码丢帧增量与丢帧率 `(delta_skipped / max(1, delta_total))`（遇 OBS 中途重启计数器归零则按 0 基线回退），写入 `SessionJournal` 供诊断包分析。
4. **打包校验补齐**（`scripts/package-portable.ps1`）：在 `$requiredObsFiles` 与 `$obsRequiredEntries` 中补充校验 `bin\64bit\libobs-winrt.dll`、`bin\64bit\obs-nvenc-test.exe`、`bin\64bit\obs-amf-test.exe`、`bin\64bit\obs-qsv-test.exe` 以及 `data\obs-plugins\win-capture\{graphics-hook64.dll,inject-helper64.exe,get-graphics-offsets64.exe}`，防止未来精简脚本误删注入钩子或 WGC 运行库。

#### E. 双显卡笔记本（Optimus / MUX，如 RTX 4070 Laptop）便携友好优化策略
- **技术机理核实**：
  - 虽然 OBS `30.2.3` `UI/obs-app.cpp:125-126` 导出了 `NvOptimusEnablement = 1`，但 Windows 10 2004+ / Windows 11 的图形首选项（`HKCU\Software\Microsoft\DirectX\UserGpuPreferences`）与混合显卡电源策略优先级高于该导出符号，便携路径 `obs64.exe` 仍可能被系统调度到核显（iGPU）；
  - 一旦 `obs64.exe` 运行在 RTX 4070 dGPU 上：**`game_capture` 与 PUBG 同卡运行实现零拷贝共享纹理 + 零拷贝 `jim_nvenc` 编码**；与此同时，已通过 `obs-studio@30.2.3/plugins/win-capture/duplicator-monitor-capture.c:280-310` 与 `libobs-winrt/winrt-capture.cpp:360-415` 确认，**`monitor_capture` 使用 `method: 2`（`METHOD_WGC`）与 `window_capture` 使用 `method: 2`（`METHOD_WGC`）均通过 DWM 实现跨 GPU 捕获**，即使笔记本内屏物理直连核显也完全不会黑屏！
- **便携不污染注册表策略（检测 + 显式授权，工程决策）**：
  1. **只读三源诊断（启动与 OBS 连接后自动执行，零注册表写入）**：
     - 结合 DXGI 适配器列表与确定性 `is_hybrid_laptop` 判定、读取 `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` 中当前规范化 Win32 路径 `<win32_obs64_exe_path>` 的值（`NotSet` / `PowerSaving(1)` / `HighPerformance(2)`），以及在**托管便携 OBS** 启动连接后，**仅筛选创建时间/修改时间 ≥ 本次托管 OBS 拉起时刻的最新便携日志**（`<obs_root>/config/obs-studio/logs/*.txt`，忽略历史旧日志及外置自备 OBS）：
       - 提取 `Loading up D3D11 on adapter <name> (<idx>)`（`d3d11-subsystem.cpp:645`）作为 `obs_actual_d3d11_adapter`；
       - 检测 NVENC 非纹理回退时，**核心匹配 Windows Optimus 实测日志 `NV_ENC_ERR_UNSUPPORTED_DEVICE`**（已核实 `obs-studio@30.2.3/plugins/obs-ffmpeg/obs-nvenc-helpers.c:98`，随后由 `obs_encoder_create_rerouted` 静默切往 CUDA 软读回），同时兼容匹配 `falling back to non-texture encoder` 与 `obs_nvenc_h264_cuda`。
  2. **确定性显卡错配告警（仅当实测命中错配时）**：
     - 将 `obs_actual_d3d11_adapter` 与**当前选定硬件编码器的目标独显**比对（例如选定 `JimNvenc` 时目标为非黑名单 NVIDIA 独显；选定 `AmdAmfH264` 时目标为 AMD 独显），而非仅依赖显存阈值；若检测到双显卡笔记本上 OBS 实际渲染卡与目标硬件编码卡不一致（即 `OBS_RUNNING_ON_IGPU`），或日志出现 `NV_ENC_ERR_UNSUPPORTED_DEVICE` 等非纹理回退，或注册表显式设为省电 `GpuPreference=1;`，则在设置页「录制与热键 → 显卡与编码器状态」展示琥珀黄诊断条（并推送一次温和警告通知），说明原因与性能影响。
  3. **显式一键切换、对称重启与重连后状态刷新（绝不静默写盘）**：
     - 新增 IPC 命令 `get_gpu_diagnostics() -> GpuDiagnostics`（含 `restart_pending: bool`）与 `set_obs_gpu_preference(mode: "high_performance" | "remove") -> GpuDiagnostics`；
     - 在「录制与热键」页的「显卡与编码器状态」卡片中展示：检测到的 GPU、当前编码器、OBS 实际渲染显卡；双显卡托管便携 OBS 场景下提供显式按钮 **「锁定便携 OBS 使用高性能独显」** 与 **「移除显卡偏好」**（旁注提示：“仅写入当前用户 `HKCU\...\UserGpuPreferences` 指向当前 `obs64.exe` 路径，网吧/U 盘换机可随时一键移除，不会静默写入”）；
     - 用户点击「锁定高性能独显」后：将 `obs64.exe` 绝对路径规范化为标准 Win32 路径（**必须剥离 `fs::canonicalize` 可能产生的 `\\?\` 前缀**，否则 Windows DirectX 图形设置不识别），仅写入单条 `REG_SZ` 键值 `<win32_obs64_exe_path> = "GpuPreference=2;"`；点击「移除显卡偏好」后仅删除该单条键值；
     - **对称优雅重启与防陈旧快照刷新**：无论是 `"high_performance"` 还是 `"remove"`，均对称向录屏协程发送 `RecorderCmd::RestartManagedObs`（空闲时立即重启托管 OBS，录屏中标 `pending_obs_restart = true`）并在返回的 `GpuDiagnostics` 中置 `restart_pending = true`；待新托管 OBS 完成启动、WebSocket 重连并解析完新生成的 D3D11 日志后，后端主动推送刷新事件 `EVENT_GPU_DIAGNOSTICS_UPDATED`（前端同时在 `obs-status` 回到 `idle` 时复拉 `get_gpu_diagnostics()`），及时消除旧显卡告警。
     - 双显卡环境下 `monitor_capture` 默认使用 `method: 2`（`METHOD_WGC`），确保锁定独显后 4 种捕获模式全部立即可用。

---

### 5.3 PUBG `2612.x` 回放两阶段解析器、三级身份匹配与防误删缓存保护

#### A. Base64 混合明文 / `-1` 移位解码修复（`crates/pubgautorec-core/src/pubg_demo.rs`）
- 改造 `decode_outer_data_to_map`（统一抽离 `decode_json_map_plain_or_shifted(bytes)`）：
  1. 对 `events/*.data` 执行 Base64 解码得到原始字节；
  2. 先尝试明文 `extract_json_slice(&decoded)` 解析为 JSON `Map`（命中 `DBNO*`/`kill*`）；
  3. 若明文解析失败，自动回退执行 `deobfuscate_legacy_data(&decoded)`（字节 `+1` 移位后提取 JSON，命中 `2612.x` `events/ReplaySummary*`、`Etc*`、`level*`）；
  4. 若 `events/*.data` 仍缺失/不可解，继续保留 `data/<file>` 作为二级回退。

#### B. 两阶段 `parse_demo_dir` 架构与终局 `ReplaySummary` 择优
- **预读取 `PUBG.replayinfo`**：在 `ReplayInfo` 结构体补齐 `#[serde(rename = "RecordUserId", default)] record_user_id: String`。
- **自然数值排序**：新增 `list_files_natural_sorted(dir)`（按 `(alpha_prefix_lowercase, numeric_suffix_u64, raw_name)` 排序），确保 `ReplaySummary0 < ReplaySummary1 < ReplaySummary2 < ... < ReplaySummary10`。
- **Pass 1 — 聚合全部 `ReplaySummary*` 并择优终局快照**：
  - 遍历 `events/ReplaySummary*`（若均无法解析则回退扫描 `data/ReplaySummary*`），提取每份快照的 `(time1_ms, numeric_suffix, num_players, num_teams, kills, rank, record_user_net_id)`；
  - 定义有效度判定 `is_populated = num_players > 0 || num_teams > 0 || rank.unwrap_or(0) > 0 || kills.unwrap_or(0) > 0`，按排序键 `(is_populated, time1_ms, numeric_suffix)` 选择**最优终局快照**（彻底解决 `ReplaySummary0` 开局全零存根锁死 `kills = 0` 的问题；即便整局玩家真 0 杀，`ReplaySummary1`/`2` 的 `numPlayers: 100, ranking: 12, time1: 971257` 也会严格胜过 `ReplaySummary0`）；
  - 从最优快照提取 `summary_kills`、`summary_rank`（`.filter(|&r| r > 0)`）以及 `record_user_net_id`（优先顶层 `recordUserId`/`RecordUserId`，次选 `playerStateSummaries` 中命中本人的 `uniqueId`/`accountId`，单条目数组保底取 `entries[0]`）。
- **Pass 2 — 解析全部战斗事件（兼容 `DBNO*` / `groggy*` / `kill*`）**：
  - **空身份守卫升级（工程决策）**：将原 `pubg_demo.rs:225` 的 `if player_name.is_empty() { continue; }` 替换为 **`if identity.is_empty() { continue; }`**（仅当 `net_id`、`record_user_id_md5` 与 `nicknames` 全部为空时才跳过），确保即使未来版本出现 `RecordUserNickName` 为空，Tier 1（`NetId`）与 Tier 2（`MD5(NetId)`）依然完整解析全部战斗事件；
  - `classify_event_file`：文件名前缀 `dbno`（忽略大小写）与 `outer.group == "dbno"` 均映射为 `EventFileKind::Groggy`（击倒/倒地）；此外若文件未按名字命中但内层 JSON 含 `"bDBNO": true`（忽略大小写），兜底归类为 `EventFileKind::Groggy`，免疫未来补丁再次改名；
  - 扩展 `parse_event_payload` 返回 `EventParticipants { actor_net_id, actor_name, target_net_id, target_name }`：
    - `actor_net_id`：依次查 `instigatorNetId`/`killerNetId`/`attackerNetId`，位置回退 `[0]`；
    - `actor_name`：依次查 `instigatorName`/`killerName`/`attackerName`，位置回退 `[1]`；
    - `target_net_id`：查 `victimNetId`，位置回退 `[2]`；
    - `target_name`：查 `victimName`，位置回退 `[3]`。

#### C. 三级玩家身份匹配（`PlayerIdentity`）与 `bAllDeadOrWin` 修正
- **构造 `PlayerIdentity`（含 `player_nickname_override` 边界工程决策）**：
  - `net_id: Option<String>`（来自 Pass 1 `ReplaySummary` 的 `recordUserId` / `uniqueId`，如 `"76561199043431921"`）；
  - `record_user_id_md5: Option<String>`（来自 `PUBG.replayinfo.RecordUserId`，校验为 32 位十六进制小写，如 `"59946ce74e5ec06ced3fa5a6636dae46"`）；
  - `nicknames: Vec<String>`：**严格保持 `alpha0.3` 既有语义（工程决策 — 方案 a）**：当 `PUBG.replayinfo.RecordUserNickName` 非空时仅采纳 `RecordUserNickName`，**仅在 `RecordUserNickName` 为空时才使用 `player_nickname_override` 作为 Tier-3 兜底**（完整保留既有单测 `pubg_demo.rs:1207-1248` `nickname_override_applies_only_when_replayinfo_nickname_is_missing` 与设置页 `SettingsModal.tsx:1943` 说明，同时避免便携 U 盘换号后残留的旧覆盖昵称在无 NetId 老回放中误匹配其他玩家）；对采纳的昵称同步保留原始形式与去除首部战队标签 `^\[[^\]]+\]\s+` 后的裸昵称（如 `"[NEXT] 91_MrDeng"` → `"91_MrDeng"`）。
- **三级判定逻辑 `matches(event_net_id, event_name) -> (bool, IdentityTier)`**：
  1. **Tier 1 — 精确 `NetId` 匹配（最高权威）**：当 `self.net_id` 与非空 `event_net_id` 同时存在时，直接以 `event_net_id == self_net_id` 为终判（不相等则立即返回 `false`，杜绝同名不同号误匹配）；
  2. **Tier 2 — `MD5(NetId)` 匹配（`ReplaySummary` 缺失兜底）**：当 `self.net_id` 为空、`self.record_user_id_md5` 有效且 `event_net_id` 非空时，用 `md-5` crate 计算 `lowercase_hex(md5(event_net_id))` 并直接终判；
  3. **Tier 3 — 去战队标签昵称匹配（兼容旧版回放/合成夹具/无 NetId 事件）**：仅在 NetId 不可用时，比较 `strip_clan_tag(event_name)` 与 `self.nicknames` 中任一规范化候选（忽略 ASCII 大小写）。
- **修补 `bAllDeadOrWin` 误判 `#1`**：
  - 仅在 `summary_rank.is_none()` **且** `mode` 属于单排（如 `solo` / `solo-fpp`）**且** `!events.is_empty()` **且** `!has_self_death` 时，才允许按 `bAllDeadOrWin` 推断 `rank = Some(1)`；组排（`duo`/`squad`）或零匹配事件下若无 `summary_rank`，返回 `rank = None`，绝不将团灭误标为吃鸡 `#1`。
- **`ParsedDemo` 诊断字段补充**（`#[serde(default)]`）：补充 `summary_kills: Option<u32>` 与 `identity_tier: Option<String>`（记录实际命中的匹配层级），供防误删保护与诊断日志精确读取。

#### D. 零破坏缓存防误删铁律与 4ms 落盘竞态保护（`recorder_loop.rs`）
- **防误删缓存铁律**：在 `run_demo_rough_cut_job` 中，若 `parsed.kills > 0 && parsed.events.is_empty()`（回放摘要明确记载本局有击杀，但战斗事件匹配为 0），**严禁**走 `BatchOutcome::NoEvents` 删除缓存原片；必须直接转为 `BatchOutcome::PreserveCacheError`（报错提示：`检测到本局摘要有 N 个击杀，但未匹配到战斗事件，已保留缓存原片防止误删，请在设置→关于导出诊断包排查`），将粗剪队列标为 `Failed`（可重试）并将样本元信息记录到 `SessionJournal`。
- **4ms 落盘竞态防护**：针对取证发现的 `PUBG.replayinfo` 创建与终稿覆写之间 ~4ms 窗口，在 `poll_demos` 中，当 `pubg_running == true` 且失败原因为 `PUBG.replayinfo` 尚不存在/读取或 JSON 解包暂未完整时，不累加永久跳过计数（仅在 `pubg_running == false` 连续超次后才加入 `seen_demos`）。
- **真实 `2612.x` 脱敏回归夹具**：在 `pubg_demo.rs` 单测中新增贴合真实 `91_MrDeng` 结构的 `2612.x` 夹具（含 `RecordUserId = md5(net_id)`、带 `[CLAN] ` 前缀的 7 个 `DBNO*` + 8 个 `kill*` + 1 个毒圈阵亡 `kill`、`ReplaySummary0` 全零存根 + `ReplaySummary1/2` Base64 `-1` 移位摘要），断言 `kills == 8`、`rank == Some(12)`、`events.len() == 16`（7 Knockout / 8 Kill / 1 Death），且经 `planner::build_rough_cut_plan` 输出预期片段数。

---

### 5.4 运行日志与内置 `agent.md` 的诊断包导出（`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`）

#### A. 双层日志采集架构（`crates/pubgautorec-core/src/diagnostics.rs`、`src-tauri/src/lib.rs`）
1. **Layer 1 — 结构化会话台账 `SessionJournal`**（`Arc<Mutex<SessionJournal>>` 存于 `AppState`，注入 `RecorderCoordinator` 与 `commands.rs`，各台账上限 500 条防内存增长）：
   - **环境与硬件快照（`environment`）**：会话启动时间、版本号（`alpha0.4` / `0.4.0-alpha.4`）、OS/CPU/内存（复用 `sysinfo`）、主屏分辨率、解析路径、`ffmpeg` 路径、DXGI GPU 列表、编码器探测结果与选定编码器、双显卡/Optimus 检测态（`is_hybrid_laptop`, `obs_gpu_preference`, `obs_actual_d3d11_adapter`）、`PubgReplayCheckResult`；
   - **OBS 生命周期与性能台账（`obs_events` + `obs_stats_samples`）**：便携拉起 PID / 外置挂载、WS 连接断开、当前场景集合、`capture_mode`、动态 PUBG 窗口发现与 `monitor_id` 发现结果、音频设备同步/回退、热应用与空闲重启记录，以及起录基线、每 30 秒周期与停录瞬间的 `GetStats` 7 项完整采样（`active_fps`、`avg_frame_render_ms`、`render_skipped_frames`、`render_total_frames`、`output_skipped_frames`、`output_total_frames`、`cpu_usage`）；
   - **录屏片段台账（`recording_segments`）**：每段原片的 `segment_id`、触发来源（`auto_pubg | manual | post_match | rolling_rotation`）、起止时间戳、挂钟时长（秒）、停止原因（`demo_ready | pubg_exit | manual_stop | rotation | app_exit | obs_disconnect`）、原片文件名与字节大小、FFmpeg 探测时长与音轨数、手动 F8 标记数、本段捕获模式与编码器、本段基于起止基线计算的渲染/编码丢帧增量与丢帧率、最终处置（`paired_demo | manual_cut | deleted_after_cut | deleted_zero_event | preserved_error | preserved_config | pending_tail`）；
   - **回放解析与粗剪台账（`demo_rough_cuts`）**：回放目录名、就绪状态流转、`parse_demo_dir` 结果（`match_id`, `map_raw/map_name`, `mode`, `player_name`, `identity_tier`, `summary_kills`, 各类型事件计数, `rank`, `match_duration_sec` 或报错）、`PlanOutput`（计划片段数、越界事件数、孤儿标记数）、实际生成片段明细（文件名/起止/时长/体积）、输出目录与缓存清理结果；
   - **剪辑、导出与上传台账（`edit_export_upload`）**：片段裁剪/保留窗口/删除/合集草稿变更动作；每次 `start_export` 的任务标签、段数、总时长、`audio_mode`、水印开关、输出体积、耗时、结果与回退警告/错误；每次上传的 `plugin_id`、文件名与结果码（严禁记录任何认证字段）。
2. **Layer 2 — 内存 `tracing` 环形缓冲 + 轻量化防崩溃落盘日志（工程决策）**：
   - 改造 `src-tauri/src/lib.rs` 的 `init_tracing()`：设置 `with_ansi(false)` 与默认级别 `info,pubgautorec_core=debug,pubgautorec_lib=debug`。因 Windows Release 启用 `windows_subsystem = "windows"` 无控制台，而 `MakeWriterExt::and` 在首个 writer 返回 I/O 错误时会短路后续 writer，**必须将 `TracingRingBuffer` 与 `latest.log` 置于 `stdout` 之前**（并使用容错复合 `MakeWriter` 屏蔽单路 `stdout` 或磁盘写入错误，确保任何一路失败绝不阻断其余输出）：
     1. 内存环形缓冲区 `TracingRingBuffer`（`VecDeque<String>`，保留最近 3,000 行 / 上限 ~512 KB，运行期零额外磁盘 IO）；
     2. 单文件滚动防崩溃日志 `<app_root>/logs/latest.log`（仅在启动时若旧 `latest.log` 非空则覆盖轮转至 `prev.log`；单次会话中写满 5 MB 硬上限时**停止继续追加落盘**而非在会话中途覆盖 `prev.log`，确保上次崩溃遗留的 `prev.log` 不被冲掉，内存环仍持续滚动；若目录只读则静默降级为纯内存模式）；
     3. 标准输出（开发期可见，置于末位且忽略无控制台写入错误）。
   - 补齐关键生命周期埋点：`recorder_loop.rs` 的 `start_recording`/`stop_recording`/`DemoReadiness::Ready`/`run_demo_rough_cut_job`/`finalize_manual_segment`，以及 `commands.rs` 的 `start_export`/剪辑操作/`start_upload` 同步写入 `tracing` 与 `SessionJournal`。

#### B. 诊断包 `.zip` 内部结构与自动异常识别
文件名默认格式：`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`（本地时间），压缩包内容结构固定、清晰、无嵌套冗余目录：
```text
PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip
├── agent.md                  # 面向 AI 排查的精简诊断手册 + 自动异常标记 + 会话指标总览（已脱敏）
├── summary.json              # 完整脱敏后的 SessionJournal 结构化 JSON（含 anomalies 数组）
├── config.sanitized.json     # 严格脱敏后的 AppConfig 快照
├── app.log                   # 当前会话直接从内存 TracingRingBuffer 导出的全量日志（规避 Windows 文件锁竞争，已脱敏）
├── prev.log                  # 可选：若存在上次启动轮转留下的防崩溃日志则从磁盘附带（已脱敏）
├── rough_cut_queue.json      # 可选：<cache_dir>/_rough_cut_queue.json 脱敏快照
└── obs-logs/                 # 可选（默认勾选）：便携 OBS 最近 1–2 个运行日志（脱敏，单文件头尾限 200 KB）
    └── YYYY-MM-DD HH-MM-SS.txt
```
- **自动异常检测（`detect_diagnostic_anomalies`）**：导出前基于 `SessionJournal` 自动计算高信号异常标记列表（写入 `summary.json` 与 `agent.md` 顶部）：
  - `OBS_RUNNING_ON_IGPU`（双显卡笔记本上托管便携 OBS 实际渲染显卡与选定硬件编码器目标独显不一致）
  - `NVENC_CUDA_FALLBACK`（本次托管 OBS 启动后的新日志出现 `NV_ENC_ERR_UNSUPPORTED_DEVICE`、`falling back to non-texture encoder` 或 `obs_nvenc_h264_cuda` 非纹理回退）
  - `SOFTWARE_X264_FALLBACK`（硬件编码器不可用退回 CPU `obs_x264`）
  - `HIGH_RENDER_OR_ENCODE_LAG`（基于段起止基线与 `renderTotalFrames`/`outputTotalFrames` 计算的单段渲染或编码丢帧率 ≥ 1%）
  - `DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED`（触发摘要有击杀但 0 战斗事件防误删保护）
  - `PUBG_REPLAY_DISABLED`（启动/退游检测到 PUBG 回放开关为关）
  - `OBS_DISCONNECTED_DURING_SESSION`（会话期间发生 OBS 连接中断）

#### C. 内置 `agent.md` 模板规范
`agent.md` 控制在 ~60–110 行（约 3–5 KB），直接作为任何 AI Agent 打开压缩包后的第一阅读入口，渲染后整体经 `sanitize_diagnostic_text` 脱敏，固定包含 6 个精简小节：
1. **诊断包身份与环境摘要**：版本号（`alpha0.4` / `0.4.0-alpha.4`）、导出时间、OS/CPU/RAM、主屏分辨率、DXGI GPU 列表、选定编码器、双显卡与 OBS 实际渲染卡状态、PUBG 回放状态（所有嵌入路径已脱敏）；
2. **自动检测异常标记（优先排查）**：按严重度列出命中的异常码与一句话诊断提示（无则显式写“未检测到预设自动异常”）；
3. **文件索引**：一句话说明包内每个文件的用途及 `summary.json` 核心字段；
4. **本次会话统计**：总录制段数与累计时长、已粗剪对局数/生成片段数/失败队列数、导出次数与失败数、OBS 峰值/末次 FPS 与单段渲染/编码丢帧率；
5. **给 AI 的按症状速查指引**：针对「黑屏/抓不到画面」「掉帧/卡顿」「打完未粗剪/0 片段」「导出或上传失败」4 类高频故障，指出应精确核查的文件名与日志关键词（含 `Loading up D3D11 on adapter`、`NV_ENC_ERR_UNSUPPORTED_DEVICE`）；
6. **隐私脱敏确认**：明确声明所有密码、Token/Cookie、推流密钥、Webhook URL 与 Windows 用户名均已自动脱敏。

#### D. 严格脱敏引擎（`sanitize_diagnostic_text` & `sanitize_json_value`，工程决策）
- **JSON 结构安全脱敏（杜绝语法损坏）**：对 `config.sanitized.json`、`summary.json`、`rough_cut_queue.json`，**严禁**直接在序列化后的 JSON 文本上执行扁平正则替换（可能误破双引号/转义符导致 JSON 无法解析）；必须先解析/转为 `serde_json::Value`，递归遍历全部 `Value::String` 叶子节点执行 `sanitize_diagnostic_text`，再序列化输出：
  - `config.sanitized.json` 先显式将 `obs_ws_password` 置为 `"[REDACTED]"`（若非空），再对整棵 JSON 树执行叶子脱敏，自动覆盖 `updater.custom_mirror_url` 中可能内嵌的账密/Token 以及全部 `C:\Users\<name>\` 路径字段。
- **全文件覆盖与精准脱敏正则**（应用于 `agent.md`、`app.log`、`prev.log`、`obs-logs/*.txt` 以及上述全部 JSON 字符串叶子）：
  - 精确替换当前运行期非空 `config.obs_ws_password`；
  - HTTP/认证头与长凭证键：`Authorization` / `Bearer` / `Cookie` / `Set-Cookie`、`SESSDATA` / `bili_jct` / `DedeUserID` / `access_token` / `refresh_token` / `server_password` / `stream_key` / `password` / `secret` / `token` / `api_key`；
  - 短键词边界锚定：`(?i)\b(?:UID|CID|SEID|KID)\s*[:=]\s*[^\s;,&"']+`（严格词边界 + 赋值符，绝不误伤 `luid_hex`、`uuid` 等正常诊断键名）；
  - 协议与第三方链接：`rtmp(s)://\S+`、URL 内嵌账密 `https?://[^/\s:@]+:[^/\s@]+@`、飞书/Discord/钉钉/企微 Webhook URL、JWT 串（`eyJ[A-Za-z0-9_-]+\.eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+`）；
  - 宽字符 Windows 用户目录脱敏：`(?i)([A-Za-z]:[/\\]{1,2}Users[/\\]{1,2})[^/\\"\r\n]+` → `${1}<USER>`（原生兼容含空格如 `John Doe`、中文如 `张三` 以及 JSON 双反斜杠 `C:\\Users\\...`）。
- **绝对读取禁区**：严禁访问 `<plugins_dir>/*/data/secrets/`、`%TEMP%/pubgautorec-secrets-*` 及任何音视频媒体文件。

#### E. IPC 接口与「设置 → 关于」UI（`commands.rs`、`SettingsModal.tsx`）
- **新增 IPC 命令**：
  - `get_diagnostic_summary() -> DiagnosticSummaryPreview`（返回会话录制段数/总时长、粗剪局数/片段数、导出次数、自动异常计数、便携 OBS 日志可用状态）；
  - `export_diagnostic_zip(target_path: Option<String>, include_obs_logs: bool, reveal_after_export: bool) -> DiagnosticExportResult`（原子 `.tmp` 写入后重命名；`target_path` 为 `None` 时输出至 `<app_root>/logs/PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`；**工程决策**：当 `reveal_after_export == true` 时直接在 `export_diagnostic_zip` 内部调用 `app.opener().reveal_item_in_dir(&zip_path)`，避免走受 `app_root` 路径白名单限制的 `open_folder("reveal_file")`（`commands.rs:879-896`），确保用户 `save()` 到桌面等任意目录与快速导出到 `<app_root>/logs/` 均可正常在资源管理器高亮定位；返回 `{ zip_path, size_bytes, included_files, anomaly_count }`）。
- **前端界面**（`SettingsModal.tsx` → `关于` 标签页新增「运行日志与诊断包」卡片，与「在线更新」卡片并列）：
  - 实时展示一行会话统计摘要（`本次会话：已录制 N 段（MM:SS）· 粗剪 N 局 / N 片段 · 导出 N 次`）及异常徽章（如有）；
  - 勾选开关：`附带便携 OBS 日志（自动脱敏，推荐开启）`（默认勾选）；
  - 主按钮 **`导出诊断包 (.zip)`**（直接调用现有 `@tauri-apps/plugin-dialog` `save()`，预填 `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`，即时执行不依赖底部「保存设置」，传 `reveal_after_export: true` 导出完毕直接高亮定位文件，避免回绕 `open_folder` 路径白名单）；
  - 辅助按钮 **`快速导出到 logs 并打开`**（传 `target_path: None, reveal_after_export: true`，零对话框一键落盘并在资源管理器高亮选中）；
  - 底部提示：“诊断包内置 `agent.md` 指引与脱敏日志，可直接拖给 AI 或开发者定位问题（已自动抹除密码、Cookie 与系统用户名）”。

---

## 6. 留给实现阶段自主决定的细节（What's Left to the Builder）

- `gpu_probe.rs` 中 DXGI `CreateDXGIFactory1` 的 COM 虚表 FFI 封装结构，以及非 Windows 平台（Linux CI / 单测）下的 trait/mock 注入方式（确保 `cargo test` 在 Linux 上完整覆盖全部探测解析、黑名单与优先级选择分支）。
- 「录制与热键」标签页中 4 种捕获模式卡片的网格排版（如 `grid-cols-1 sm:grid-cols-2` 2×2 对称卡片）及「显卡与编码器状态」信息栏的紧凑配色排版（遵循现有 `#0E1117` / `#181B23` + `#F5A623` / `#10B981` 视觉体系）。
- `obs-logs/*.txt` 单文件超过 200 KB 时的头尾保留比例（建议保留前 60 KB 包含 OBS 启动环境/GPU/插件初始化信息 + 尾 140 KB 包含近期录制与报错信息，中间插入截断标记行）。
- `PUBG_OBS_WINDOW` 动态探测重试定时器的具体取消/防抖实现细节（确保 PUBG 快速开关时不堆积重复定时任务）。
- `pubg_demo.rs` 中 `2612.x` 回归夹具的脱敏昵称/ID 取值（确保保留真实字段结构、战队标签格式、MD5 对应关系、`DBNO*` 与 `ReplaySummary0/1/2` 字节特征，且不把原始 `.zip` 提交到仓库）。
