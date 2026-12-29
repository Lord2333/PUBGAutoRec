# PUBGAutoRec (`alpha0.3`) 稳定性修复、后台驻留、多音轨与在线更新设计文档

**日期**：2026-12-28  
**项目名称**：PUBGAutoRec（迭代基线：`Lord2333/PUBGAutoRec` `alpha0.2` / `0.2.0-alpha.2`）  
**目标版本**：`alpha0.3`（内部 SemVer 同步：`0.3.0-alpha.3`）  
**目标平台**：Windows 10 / 11 (x64) 绿色便携版

---

## 1. 背景与实测问题根因（Intent & Real-World Root Causes）

在 `alpha0.2` 的首次实机 Windows 实战测试中，暴露出两个高优先级 Bug 与四项高频体验缺口：

1. **已定位 Bug #1 — OBS 有声音无画面（纯黑屏）**：
   - 核查 OBS `30.2.3` 源码（`libobs/util/windows/window-helpers.c`）与 `alpha0.2` 的 `obs_controller.rs` 后确认：`game_capture` 的 `window` 字段被写成了未转义的 `"PUBG: BATTLEGROUNDS:UnrealWindow:TslGame.exe"`。OBS 内部用 `:` 切分 `title:class:exe` 时，把第一个冒号后的 `" BATTLEGROUNDS"` 当成了 `class`，把 `"UnrealWindow"` 当成了 `exe`，真正的 `"TslGame.exe"` 被静默丢弃，导致 `game_capture` 从未捕获到 PUBG 画面；同时 `render_scene_json` 在启动覆写 `PUBGAutoRec.json` 时丢失了视频源的画布缩放边界（`bounds_type: 2`）。
2. **已定位 Bug #2 — 结束游戏 5 分钟仍未粗剪（缓存 73MB / 素材 0MB / OBS 已待命）**：
   - 经实测复盘与源码核查，存在**叠加根因**：
     - **直接触发原因**：PUBG 游戏内关闭了「回放（Demo）录制」（`GameUserSettings.ini` 中 `bUseClientReplay=False`），导致打完游戏根本没有生成新的 `Demos` 文件夹，而软件启动时未做任何检查与提示；
     - **底层竞态缺陷**（`recorder_loop.rs`）：即使开启了回放，仍存在两处竞态——① `StopRecord` 返回 `cache_path` 后 OBS 仍在回写 MP4 `moov`，立即 `ffmpeg -i` 探测易报错中止；② 退游时若 `Demos` 仍在刷盘，Step 4 已提前停录并清空 `recording_start_utc_ms` 导致跳过粗剪；且所有失败提示只通过 5 秒 Toast 闪过，素材库看不到排队/进度/原因。
3. **体验缺口**：
   - 启动时未检测 PUBG 是否开启了回放（Demo）录制，关闭状态下玩家打完一整局才发现无法自动粗剪；
   - 缺少系统托盘后台驻留（随手点 `×` 直接退出导致断录）；
   - 顶栏/左栏按钮布局需优化（保留顶栏 OBS 按钮、删除左栏重复 OBS 按钮、顶栏新增 PUBG 进程实时状态）；
   - 电脑存在虚拟声卡时无法分别指定「电脑音频」与「麦克风」设备，且导出合集时无法剔除麦克风或开黑语音音轨；
   - 缺少设置页「关于」与支持国内镜像源的一键在线更新。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **启动自动检查并开启 PUBG 回放（Demo）录制**：软件启动时自动读取 PUBG `GameUserSettings.ini` 中的 `bUseClientReplay`；若处于关闭状态且游戏未运行，外科手术式单行改写为 `bUseClientReplay=True`（完整保留原编码、按键绑定与只读属性）并弹出明确提示；若游戏已在运行则弹窗提醒玩家立即在游戏内开启，并在退游后自动修正。
2. **彻底修复 OBS 黑屏与多声卡录音问题**：修正 `game_capture` `#3A` 冒号转义与画布边界，支持「游戏窗口 / 全屏游戏 / 显示器捕获」热切换；通过 `obs-websocket` v5 直接枚举 OBS 识别的电脑音频与麦克风设备列表，在设置页独立选择并即时同步生效。
3. **多音轨录制与导出剔除指定音轨**：OBS 升级为多音轨 MP4 录制（Track 1 全混音供预览、Track 2 纯电脑音频不含麦、Track 3 纯麦克风、可选 Track 4 纯 PUBG 游戏进程声不含开黑队友语音），FFmpeg 无损粗剪完整保留全部音轨，导出（单局/合集）支持按需选择「保留全部声音 / 剔除麦克风 / 纯游戏原声 / 静音」。
4. **修复粗剪竞态 + 素材库落盘持久化粗剪队列**：解决 `StopRecord` 落盘竞态与退游 `Demos` 延迟竞态；在素材库新增落盘持久化「粗剪进度与队列」面板，清晰展示排队中、等待原片落盘、解析回放、逐段粗剪进度（`第 k/n 段`）与跨重启失败重试入口。
5. **Windows 系统托盘后台驻留**：点击窗口 `×` 默认最小化到系统托盘继续工作（设置可切换）；双击托盘唤出窗口，右键菜单严格包含 6 项：`打开主页面`、`PUBG 进程状态`、`录制状态`、`开始/停止录制`、`打开素材文件夹`、`退出`。
6. **顶栏与左栏精简**：保留顶栏右侧 OBS 按钮，删除左侧边栏底部的 OBS 按钮；将顶栏左侧原 `F8 手动标记` 按钮替换为 **PUBG 进程实时状态指示**（全局 `F8` 热键继续后台生效）。
7. **「关于」页、红点更新提醒与方案 A 安全自更新**：设置新增第 6 个标签页「关于」，集中展示版本信息、更新源选择（GitHub 官方 / 国内加速镜像预设 + 自定义前缀）与「检查更新」按钮；发现新版本时，左栏「设置」按钮与设置页内「关于」标签同步显示小红点；采用**方案 A**（固定浮动标签 `latest-manifest` 托管 `latest.json` + 独立 ~6–8 MB `.exe` + `PUBGAutoRec_<ver>.exe` 新版自启动校验成功后再删旧 `.exe`）。

### 非目标（Non-Goals）
- 不做开机自启动（网吧机器重启还原，不需要写注册表自启项）。
- 不做全自动无感知后台静默覆盖更新（必须由用户点击「一键更新」触发）。
- 不在前端播放器内实现多音轨实时混音台（预览默认播 Track 1 全混音，剔除音轨在导出阶段精确生效）。

### 反目标（Anti-Goals）
- **自更新绝不可变砖**：SHA-256 校验失败严禁启动新版；新版 `PUBGAutoRec_<ver>.exe` 未完成正常启动初始化前，**严禁**删除旧 `.exe`；更新过程严禁覆盖 `config.json`、`obs-portable/`、`clips/`、`exports/`、`plugins/`。
- **修改 PUBG 配置绝不可破坏按键/画质或与游戏冲突**：严禁使用通用 INI 序列化库重写整个 `GameUserSettings.ini`（会破坏 UE4 重复键与超长键位串）；严禁在 `TslGame.exe` 运行期间写 `GameUserSettings.ini`（既无效又会在退游时被游戏内存覆盖，且避免文件竞争）。
- **粗剪失败绝不可无声消失**：任何粗剪阶段报错必须持久化在素材库队列面板中供用户查看原因并一键重试，且严格维持“粗剪未全部校验通过绝不删缓存原片”铁律。
- **绝不破坏用户自备外置 OBS 配置**：当 `lite` 包用户连接的是自己手动启动的外置 OBS（非 `PUBGAutoRec` 场景集合）时，严禁覆盖其场景或强杀其进程。
- **离线网吧绝不可因检测更新卡顿或报错弹窗**：启动静默检查更新在无网/超时时必须静默忽略。

---

## 3. 全局约束（Global Constraints）

在继承 `alpha0.1` 与 `alpha0.2` 全部约束的基础上，补充 `alpha0.3` 约束：

1. **版本号同步**：对外展示版本升级为 **`alpha0.3`**，内部 SemVer 统一同步为 **`0.3.0-alpha.3`**（覆盖 `Cargo.toml`、`crates/*`、`plugins/*`、`src-tauri`、`package.json`、`tauri.conf.json`、`APP_DISPLAY_VERSION`/`APP_SEMVER`、`CHANGELOG.md` 与所有发布产物）。
2. **向后兼容旧配置与旧素材**：`config.json` 新增字段（`close_to_tray`、`auto_enable_pubg_replay`、`desktop_audio_device_id`、`mic_audio_device_id`、`capture_pubg_audio_track`、`default_export_audio_mode`、`updater`）与 `events.json` 新增字段（`audio_track_count`、`audio_track_labels`）全部使用 `#[serde(default)]`，`alpha0.1`/`alpha0.2` 老配置与单音轨老素材直接兼容不报错。
3. **OBS 窗口字符串转义规范**：写入 OBS `game_capture` 与 `wasapi_process_output_capture` 的 `window` 字段必须严格遵循 OBS `encode_dstr` 规则（`#` → `#22`，`:` → `#3A`），即 `"PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe"`。
4. **国内加速镜像免 API 限流且兼容预发布版**：更新清单托管在固定非预发布浮动 Release 标签 `latest-manifest` 下（`https://github.com/Lord2333/PUBGAutoRec/releases/download/latest-manifest/latest.json`），彻底规避 GitHub `/releases/latest` 跳过 `prerelease: true` 返回 404 以及 `api.github.com` 60 次/小时 IP 限流问题。

---

## 4. 更新机制方案对比与最终选型（Approaches）

| 方案 | 优势 | 取舍 | 结论 |
| :--- | :--- | :--- | :--- |
| **方案 A：`latest.json` + 独立 `.exe` 资产 + 新版自启动校验后自删旧 `.exe`** | 每次升级仅下 ~6–8 MB（比下 `lite.zip` 省 80% 流量）；国内加速镜像 100% 通用；新版起不来时旧 `.exe` 纹丝不动，零变砖 | CI 多上传 2 个小产物（`latest.json` 与裸 `.exe`）；首次从 `alpha0.2` 升 `alpha0.3` 需手动覆盖一次 | **已选定** |
| **方案 B：下载 `lite.zip`（~40 MB）+ 批处理延时探活删旧 `.exe`** | CI 产物变动略少 | 每次重下不变的 35 MB `ffmpeg.exe`；`sleep` 探活不如新版自启动回调安全 | 未选 |
| **方案 C：Tauri 官方 `tauri-plugin-updater`** | 官方内置签名机制 | 面向 MSI/NSIS 安装包，不适配便携 `PUBGAutoRec_<ver>.exe` 与国内镜像切换 | 已淘汰 |

---

## 5. 核心模块详细设计

### 5.1 顶栏、左栏与 PUBG 进程实时状态
- **后端事件流**：
  - `recorder_loop.rs` 新增 `RecorderEvent::PubgStatusChanged(bool)`；每次 `tick()` 当 `pubg_running` 发生变化时触发推送；启动初始化时同步写入 `AppState.pubg_running: AtomicBool`。
  - 新增 Tauri 事件 `EVENT_PUBG_STATUS = "pubg-status"`（`{ running: bool }`），`BootstrapState` 新增 `pubg_running: bool`，新增 IPC 命令 `check_pubg_status() -> bool`（立即执行一次进程扫描并同步广播）。
- **前端布局调整**：
  - **`LeftRail.tsx`**：删除底部的 `OBS` 按钮，底部仅保留 **`设置`** 按钮（当 `hasUpdate == true` 时右上角显示 `#EF4444` 红色圆点）。
  - **`TopBar.tsx`**：
    - 左侧保留 `P PUBGAutoRec [alpha0.3]`；将原 `F8 手动标记` 按钮替换为 **PUBG 进程状态胶囊**（绿点 `PUBG 运行中` / 灰点 `PUBG 未运行`，点击立即手动刷新检测，Hover 提示 `自动监测 TslGame.exe · 局中按 F8 可随时手动标记`）。
    - 右侧**保留**后台上传胶囊、缓存/素材占用统计以及 **`OBS 待命 / 录制中 / 未连接`** 按钮。

### 5.2 Windows 系统托盘后台驻留与完整退出协调（工程决策）
- **依赖与配置**：`src-tauri/Cargo.toml` 为 `tauri` 启用 `"tray-icon"` 特性；`AppConfig` 新增 `close_to_tray: bool`（默认 `true`，可在「录制与热键」设置页切换）。
- **托盘行为**：
  - 启动时通过 `TrayIconBuilder` 注册托盘图标（复用 `src-tauri/icons/32x32.png`），Tooltip 动态显示 `PUBGAutoRec alpha0.3 - <录制状态>`；
  - 双击（或左键单击）托盘图标调用 `restore_main_window`（`show()` + `unminimize()` + `set_focus()`）；
  - **6 项右键菜单**（保存各 `MenuItem` 句柄至 `AppState.tray_menu`，每当 `pubg_running` 或 `obs_state` 变更时实时调用 `.set_text(...)` 刷新）：
    1. `打开主页面`（点击恢复并置顶窗口）
    2. `PUBG 进程：运行中` / `PUBG 进程：未运行`（禁用点击，仅状态展示）
    3. `录制状态：录制中` / `录制状态：待命` / `录制状态：未连接`（禁用点击，仅状态展示）
    4. `开始录制` / `停止录制`（动态文案，点击复用 `toggle_manual_recording`）
    5. `打开素材文件夹`（点击复用 `open_folder("clips")`）
    6. `退出`（触发真正退出流程）
- **工程决策 — 关闭窗口 vs 真正退出 & 托管 OBS 释放 U 盘锁**：
  - 点击主窗口右上角 `×`（`WindowEvent::CloseRequested`）：
    - 若 `force_exiting == true`：直接放行关闭；
    - 否则若 `config.close_to_tray == true`：`api.prevent_close()` + `window.hide()`，后台继续运行（录屏、粗剪、上传均不中断）；
    - 否则（用户设置为“直接退出”）：走「真正退出流程」。
  - **真正退出流程**（托盘点「退出」、直接退出模式点 `×`、或「一键更新并重启」前）：
    1. 统一检查 **4 类活跃任务**：`active_uploads`、`is_recording`、`active_rough_cuts`、`active_export`；
    2. 若任意一项活跃：唤出并置顶主窗口，推送扩展后的 `EVENT_CLOSE_CONFIRM_NEEDED`（`{ active_uploads, is_recording, active_rough_cuts, active_export, reason: "exit" | "update" }`），弹窗清晰列出正在进行的任务并请用户确认；
    3. 用户确认（或全部空闲）后按序优雅收尾：① 若正在录制则先 `StopRecord`（保留缓存原片不损坏 `moov`）② 取消活跃导出/上传任务并同步清理「下机即焚」临时密钥目录 ③ **仅对本程序托管启动的便携 `obs64.exe` 发送优雅退出（`WM_CLOSE` + 最多 5s 等待）**以彻底释放网吧 U 盘文件占用锁（绝不强杀用户自备的外置 OBS！）④ 退出主进程或拉起更新引导脚本。

### 5.3 OBS 黑屏修复、托管边界、独立音频设备选择与多音轨录制/导出

#### A. OBS 黑屏根因修复与托管/外置边界（工程决策）
1. **修复窗口转义串**：定义常量 `PUBG_OBS_WINDOW = "PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe"`，同时更新 `obs_controller.rs` 与 `obs-templates/scene-template.json`。
2. **修复视频源画布缩放边界**：`render_scene_json` 接收 `DisplaySize`，为场景中视频源写入完整 `bounds_type: 2`（`OBS_BOUNDS_SCALE_INNER`）、`bounds_align: 0`、`bounds: { x: base_cx, y: base_cy }`、`align: 5`。
3. **三种捕获模式与无重启热切换**：`CaptureMode` 扩展为 `Game`（`game_capture` 窗口锁定 `TslGame.exe`）、`GameFullscreen`（`game_capture` 任意全屏游戏）与 `Display`（`monitor_capture` 主显示器）。`PUBGAutoRec` 场景内同时预置 `PUBG Game Capture` 与 `PUBG Display Capture` 两个源，运行时切换模式仅需通过 `obs-websocket` 调用 `SetInputSettings` + `SetSceneItemEnabled` **即时热切换**，无需重启 OBS！
4. **工程决策 — 托管便携 OBS 磁盘写入防覆盖与外置 OBS 保护**：
   - `obs_controller.rs` 追踪本程序拉起的便携 `obs64.exe` 进程句柄/PID（以及检测已连接 OBS 当前场景集合是否为 `PUBGAutoRec`）。
   - **禁止在便携 OBS 运行时覆写 `basic.ini`/`PUBGAutoRec.json`**（否则 OBS 退出时会用内存状态覆盖磁盘）；热属性（音频设备、麦克风静音、录制目录、捕获模式）全部走 `obs-websocket` v5 实时生效；
   - 仅当修改结构性参数（分辨率、FPS、`capture_pubg_audio_track` 导致 `RecTracks` 7↔15 切换、或 WebSocket 端口）时，对**托管便携 OBS**执行「空闲优雅重启」：若当前空闲则 `WM_CLOSE` 关闭 OBS → 写入新磁盘配置 → 重新拉起 OBS；若正在录屏则标记 `pending_obs_restart = true`，提示“新音轨/分辨率设置将在本局录屏结束后自动生效”，待停录空闲时自动完成重启同步；
   - 若连接的是 `lite` 用户自备的外置 OBS（活动场景集合名非 `PUBGAutoRec`），**绝不修改其场景结构、绝不重启或关闭其 OBS 进程**，仅执行录制启停、静音与目录设置。

#### B. 电脑音频 & 麦克风独立设备选择（解决虚拟声卡问题）
- `AppConfig` 新增：
  - `desktop_audio_device_id: String`（默认 `"default"`）
  - `mic_audio_device_id: String`（默认 `"default"`）
  - `capture_pubg_audio_track: bool`（默认 `false`，可选启用 Track 4 纯 PUBG 进程音频捕获，设置页提示“需 Win11 24H2+ 避免老版 Win10 进程音轨杂音”）
  - `default_export_audio_mode: ExportAudioMode`（默认 `All`）
- `obs_controller.rs` 新增 `ObsClient` 接口：
  - `list_audio_devices(&self) -> Result<ObsAudioDevices, AppError>`：通过 `obs-websocket` v5 的 `GetInputPropertiesListPropertyItems` 分别查询 `"Desktop Audio"` 与 `"Mic/Aux"` 的 `device_id` 下拉列表，精确拿到每张物理/虚拟声卡的 WASAPI Endpoint ID；
  - `set_audio_device(&self, input_name: &str, device_id: &str) -> Result<(), AppError>`：调用 `SetInputSettings` 即时生效；
- 设置页「录制与热键」新增「电脑音频设备」下拉框、「麦克风设备」下拉框与「刷新设备」按钮；换网吧后若上次保存的设备 ID 不存在于当前列表，启动同步自动回退 `"default"` 并推送温和提示。

#### C. 多音轨录制与导出剔除指定音轨
- **OBS 音轨映射**（`basic.ini` `[AdvOut]` 配置 `RecTracks=7`，启用 Track 4 时为 `RecTracks=15`，每轨 `192kbps` AAC）：
  - **Track 1（`mixers` 位 `0x01`，stream `0:a:0`）**：全混音（`Desktop Audio` + `Mic/Aux`）→ 前端 `<video>` 预览直接播放完整声音。
  - **Track 2（`mixers` 位 `0x02`，stream `0:a:1`）**：纯电脑音频（仅 `Desktop Audio`，`mixers = 3` 即 Track 1+2）→ **不含自己麦克风**。
  - **Track 3（`mixers` 位 `0x04`，stream `0:a:2`）**：纯麦克风（仅 `Mic/Aux`，`mixers = 5` 即 Track 1+3）。
  - **Track 4（`mixers` 位 `0x08`，stream `0:a:3`，可选）**：纯 PUBG 游戏原声（`wasapi_process_output_capture` 锁定 `PUBG_OBS_WINDOW`，`mixers = 8` 仅 Track 4，不混入 Track 1 防止双倍回声！）→ **同时剔除自己麦克风与 KOOK/YY/Discord 开黑队友语音**。
- **FFmpeg 无损粗剪保留全音轨**：`ffmpeg::build_rough_cut_args` 强制加上 `-map 0:v:0 -map 0:a? -c copy` 完整保留全部录制音轨；`probe_media_info` 升级返回 `MediaInfo { duration_sec, audio_stream_count }`，写入 `MatchClip.audio_track_count` 与 `audio_track_labels`（如 `["full_mix", "desktop_only", "mic_only"]` 或含 `"game_only"`）。
- **导出剔除音轨（单局 & 合集通用）**：
  - `ExportAudioMode` 枚举：`all`（Track 1 全混音）、`exclude_mic`（Track 2 纯电脑声，剔除麦克风）、`game_only`（Track 4 纯 PUBG 游戏声，剔除麦克风与开黑语音）、`mute`（完全静音 `-an`）。
  - `ffmpeg::build_export_args` 按 `audio_mode` 与每段 `audio_stream_count` 精确映射 `[i:a:<idx>]`（老版本单音轨素材缺失目标轨时自动回退 `0:a:0` 并推送温和提示，绝不崩溃；`mute` 模式输出 `concat=n=K:v=1:a=0[vcat]` + `-an`）。
  - 前端在单局导出操作栏与「合集」导出区均提供音轨选择器（默认跟随 `config.default_export_audio_mode`，支持本次导出临时切换）。

### 5.4 粗剪竞态修复与磁盘持久化粗剪队列（工程决策）
1. **修复 `StopRecord` MP4 写盘竞态**：`recorder_loop.rs` 在收到 `StopRecord` 返回的 `cache_path` 后，执行 `wait_for_media_ready(cache_path)`（最多等待 10 秒、每 250ms 轮询：文件可读 + 连续两次体积稳定 + `probe_media` 返回 `duration > 0`），彻底消除 OBS 尚未写完 `moov` 导致的假失败。
2. **修复退游 `Demos` 延迟竞态**：当 `pubg_running` 从 `true` → `false` 且正在录屏时，停止 OBS 后将 `(cache_path, rec_start_ms, marks, stopped_at_ms)` 存入 `pending_tail_recording` 保留 **15 秒**；期间 `poll_demos` 继续监控 `Demos`，一旦新回放就绪即配对尾部缓存执行 BR 粗剪；超过 15 秒无新回放再回落 `finalize_manual_segment`。
3. **工程决策 — 磁盘持久化粗剪队列（`<cache_dir>/_rough_cut_queue.json`）**：
   - 原子持久化保存最近 20 条 `RoughCutJobRecord`（含重试所需全部上下文：`job_id`, `label`, `map_name`, `phase`: `queued | waiting_file | parsing | cutting | completed | failed`, `completed_clips`, `total_clips`, `message`, `cache_path`, `demo_dir: Option<String>`, `rec_start_ms: i64`, `manual_marks_ms: Vec<i64>`, `created_at_ms`, `updated_at_ms`）。
   - **启动崩溃恢复**：软件启动读取 `_rough_cut_queue.json`，将上次异常退出/更新中断的 `queued`/`waiting_file`/`parsing`/`cutting` 任务自动转为 `failed`（提示“上次粗剪中断，可点击重试”）；对已不存在 `cache_path` 的条目自动标不可重试或清理已完成历史；随 `BootstrapState.rough_cut_jobs` 下发前端。
   - **逐段上报 & 前端队列面板**：`export_clip_batch` 每切完一段 `clip_NN.mp4` 即更新磁盘并推送 `EVENT_ROUGH_CUT_STATUS`；素材库顶部渲染紧凑的 `RoughCutQueuePanel`（展示排队中 / 正在粗剪 `2/5 段` / 已完成 / 失败原因 + 「重试粗剪」「打开缓存目录」「清除」按钮）；新增 IPC 命令 `retry_rough_cut(job_id)` 与 `dismiss_rough_cut_job(job_id)`。

### 5.5 「关于」标签页、小红点提醒与方案 A 自更新（工程决策）
- **核心模块**：新增 `crates/pubgautorec-core/src/updater.rs`（纯 Rust，支持本地 Mock Server 完整单测）：
  - **配置结构**（`AppConfig.updater`，`#[serde(default)]`）：
    ```json
    {
      "updater": {
        "auto_check_on_startup": true,
        "include_prerelease": true,
        "source": "github",
        "mirror_preset": "gh_proxy",
        "custom_mirror_url": ""
      }
    }
    ```
  - **工程决策 — 固定浮动标签托管 `latest.json` 与预发布通道策略**：
    - `build-windows.yml` 每次发正式版或 `alpha*`/`beta*`/`rc*` 标签时，自动生成 1 KB `latest.json` 并覆写上传至固定非预发布 Release 标签 **`latest-manifest`**，固定直链为：
      `https://github.com/Lord2333/PUBGAutoRec/releases/download/latest-manifest/latest.json`
    - 镜像模式（`gh_proxy` → `https://gh-proxy.com/`、`ghfast` → `https://ghfast.top/`、`custom` → 用户自定义 `https://.../` 前缀）统一改写 `latest.json` 与 `exe.url` 为 `<mirror_prefix><github_url>`，100% 兼容国内文件镜像且不吃 `api.github.com` 限流；
    - `latest.json` 同时包含 `latest`（含预发布版）与 `stable`（正式版，尚无正式版时为 `null`）两个入口；当前版本为预发布版（如 `0.3.0-alpha.3`）或 `include_prerelease == true` 时对比 `latest`，否则对比 `stable`；
    - **API 降级策略**：若 `latest-manifest` 404 或不可达，直连（不经文件镜像前缀）回退查询 `https://api.github.com/repos/Lord2333/PUBGAutoRec/releases?per_page=5`；若目标 Release 同时包含裸 `.exe` 与 `SHA256SUMS.txt` 并解析出对应校验和则仍支持一键更新，否则仅展示更新提示与「浏览器打开 Release 页」（绝不跳过 SHA-256 校验执行未知二进制！）。
  - **安全下载、校验与 `PUBGAutoRec_<ver>.exe` 启动后删旧闭环**：
    1. 下载 `PUBGAutoRec-<ver>-win-x64.exe` 至 `<app_root>/updates/PUBGAutoRec_<sanitized_ver>.exe.part`，流式推送 `EVENT_UPDATE_PROGRESS`（支持取消）；
    2. 流式计算 `SHA-256` 逐字节比对；不一致则立刻删除 `.part` 并报错中止；
    3. 校验通过后原子移至 `<app_root>/PUBGAutoRec_<sanitized_ver>.exe`；
    4. 写入 `<app_root>/updates/apply_update.cmd`（`chcp 65001`，等待旧 PID 退出最多 15 秒 → `start "" "<app_root>\PUBGAutoRec_<ver>.exe" --cleanup-old "<old_exe_path>"`）；
    5. 走「真正退出流程」（确认活跃任务 → 停录/清临时密钥/关托管 OBS）后启动 `apply_update.cmd` 并退出旧进程；
    6. **新版启动成功后再删旧**：新版完成配置加载与 Tauri 窗口初始化后，解析 `--cleanup-old <old_exe_path>`，严格校验 `<old_exe_path>` 位于 `<app_root>` 内、扩展名为 `.exe` 且不等于 `current_exe()`，重试删除旧 `.exe`（最多 10 次 × 500ms）并清理 `<app_root>/updates/`，向前端推送 `已成功更新至 <display_version>`！
- **前端「关于」页与红点**：
  - `SettingsModal` 新增第 6 标签 **`关于`**（`id: 'about'`）：展示应用图标、版本 `alpha0.3 (0.3.0-alpha.3)`、GitHub 仓库链接、更新源选择（GitHub 官方 / 加速镜像下拉 + 自定义前缀）、静默检查与预发布通道开关、「检查更新」按钮；
  - 检测到 `remote_semver > current_semver` 时：左栏 `设置` 按钮右上角 + `SettingsModal` 中 `关于` 标签同步亮起红点；「关于」页展开新版卡片（版本号、发布时间、更新日志、体积、`一键更新并重启` 按钮 + 实时下载进度条 + 备选「浏览器打开 Release 页」）。

### 5.6 PUBG 回放（Demo）开关启动自检、自动开启与运行态提醒
- **核心模块**：新增 `crates/pubgautorec-core/src/pubg_settings.rs`（纯 Rust，跨平台可完整单测），用于解析与外科手术式修改 PUBG 游戏配置 `GameUserSettings.ini`。
- **路径解析（`resolve_pubg_settings_path`）**：
  - 优先基于 `config.pubg_demos_dir` 推导同级配置路径：若目录结尾为 `Saved\Demos`（忽略大小写），定位到 `<Saved>\Config\WindowsNoEditor\GameUserSettings.ini`；
  - 回退定位到 `%LOCALAPPDATA%\TslGame\Saved\Config\WindowsNoEditor\GameUserSettings.ini`。
- **无损外科手术式改写规范（严禁损坏玩家键位与画质配置）**：
  - **禁止使用通用 INI 序列化库重写全文件**（PUBG 的 UE4 `GameUserSettings.ini` 包含重复键 `PreloadingMaps=...` 以及超长嵌套按键串 `CustomInputSettins=(...)`，通用 INI 库写回会直接破坏配置）；
  - **原样保留编码与换行符**：读取原始字节并精确识别 `UTF-16LE BOM (0xFF 0xFE)`、`UTF-8 BOM (0xEF 0xBB 0xBF)` 或纯 `UTF-8`，以及 `\r\n` / `\n` 换行符；
  - **精准行级替换**：仅扫描 `[/Script/TslGame.TslGameUserSettings]`（兼容 `[TslGameUserSettings]`）节下的 `bUseClientReplay=...`（忽略大小写），将其替换为 `bUseClientReplay=True`，文件内其他所有行逐字节不变；
  - **只读属性安全兼容与备份**：许多玩家为防画质重置会将 `GameUserSettings.ini` 设为只读（Read-Only）。写入前先保存单次原始备份 `GameUserSettings.ini.pubgautorec.bak`（若尚未存在），记录 `was_readonly`；如为只读则临时解除只读 → 写入 `.tmp` 并原子替换目标文件 → 立即恢复只读属性（并在弹窗中如实告知“原文件为只读，已临时开启回放并恢复只读属性”）。
- **四场景行为矩阵（严格规避游戏运行态写入冲突）**：
  - **铁律**：当 `TslGame.exe` 正在运行时**绝不写盘**（UE4 仅在启动时读取该 INI，运行中改盘既不会立即生效，还会在玩家退游时被游戏内存中的 `False` 覆写回来，且避免与运行中进程文件竞争）。
  1. **启动时 PUBG 未运行 + `bUseClientReplay=False`**（且 `config.auto_enable_pubg_replay == true`，默认开启）：立即自动改写为 `bUseClientReplay=True`，前端**弹出明确提示弹窗**：
     > 「检测到 PUBG 回放（Demo）录制此前处于关闭状态，PUBGAutoRec 已为你自动开启。现在直接启动游戏即可在每局结束后自动粗剪。（提示：若你在游戏内同步了云端设置，请首次进大厅后确认「设置 → 游戏玩法 → 功能 → 回放」已开启）」
  2. **启动时 PUBG 已在运行 + `bUseClientReplay=False`**：不改盘，前端**弹出醒目警告弹窗** + 顶部/素材库常驻黄色警示条：
     > 「⚠️ 检测到 PUBG 正在运行且回放（Demo）录制已关闭！游戏运行期间修改配置不会生效，请在游戏内打开 **设置 → 游戏玩法 → 功能 → 回放（开启）**；否则本局结束后无法自动粗剪（退游后本软件也会自动帮你开启配置，供下次生效）。」
  3. **游戏退出后复检（兜底网吧“下载云端设置”把回放关掉的场景）**：`recorder_loop.rs` 在 `pubg_running` 从 `true → false` 并等待 2s（或 15s 尾部宽限期结束）后复检 `GameUserSettings.ini`；若仍为 `False` 且本局无新 Demo 生成，在素材库粗剪队列明确记录原因（“未生成新 Demo：检测到 PUBG 回放录制已关闭，原片已保留在缓存目录”），同时自动将 `bUseClientReplay` 改为 `True` 并弹出提示（“已为你自动开启回放，下次启动游戏生效”）。
  4. **`bUseClientReplay=True` 或文件/键不存在**：静默通过，不弹打扰窗口（若文件尚未生成，例如网吧首次未运行过 PUBG，不强行伪造空配置）。
- **配置、IPC 与设置页联动**：
  - `AppConfig` 新增 `auto_enable_pubg_replay: bool`（默认 `true`）；
  - `BootstrapState` 新增 `pubg_replay_check: PubgReplayCheckResult`；新增事件 `EVENT_PUBG_REPLAY_ALERT = "pubg-replay-alert"` 与 IPC 命令 `check_pubg_replay_setting(auto_fix: bool) -> PubgReplayCheckResult`；
  - 设置页「录制与热键」新增「启动时自动检查并开启 PUBG 回放（Demo）录制」开关、实时状态徽章（`已开启` / `已关闭` / `未找到游戏配置`）与「立即检查/开启」按钮（手动点击且节存在、键缺失时可补写 `bUseClientReplay=True`）。

---

## 6. 留给实现阶段自主决定的细节（What's Left to the Builder）

- 托盘图标右键菜单中「录制状态」与「PUBG 状态」的简洁文案排版（确保严格包含用户指定的 6 项）。
- `updater.rs` 中引入 `reqwest`（`rustls-tls`, `stream`）至 `pubgautorec-core`（与工作区插件共用同一版本，无额外依赖链），版本号比较可用 `semver` crate。
- `apply_update.cmd` 正确处理含空格与中文字符的 Windows 路径。
- 前端 PUBG 回放提醒弹窗（`PubgReplayAlertModal`）与常驻警示条的视觉配色对齐现有深灰 `#0E1117` + 琥珀黄 `#F59E0B` / 翠绿 `#10B981` 主题规范。
