# PUBGAutoRec 设计文档（Design Specification）

**日期**：2026-12-28  
**项目名称**：PUBGAutoRec  
**当前版本**：`alpha0.1`（内部 SemVer：`0.1.0-alpha.1`）  
**目标平台**：Windows 10 / 11 (x64) 绿色便携版（解压即用，零安装、免登录、免 VPN）  
**UI 参考概念图**：[ui-v3-reference.jpg](./ui-v3-reference.jpg)（已确认 V3 版本：Outplayed 整局稀疏时间轴风格，无右侧广告栏）

---

## 1. 背景与设计意图（Intent & Why）

在网吧环境下玩 PUBG（绝地求生）时，Overwolf/Outplayed 存在必须联网登录且国内常需挂 VPN 的痛点，而网吧机器每次重启都会还原，且硬盘空间有限、PUBG 本地回放（`Demos`）最多只保留 20 盘。

`PUBGAutoRec` 的核心目标是提供一个**纯本地、免登录、可放 U 盘或网盘带去网吧解压即用**的录制与剪辑工作台：
- 游戏期间由后台精简便携 OBS 自动录屏（硬件编码，几乎零帧损）；
- 每局结束后自动解析 PUBG 本地 `Demos` 回放事件，按配置的前后余量完成**秒级无损粗剪**并立刻**清理整局缓存大原片**，既解决硬盘压力又将事件持久化到独立 `events.json`（彻底脱钩 PUBG 20 盘回放限制）；
- 下机前打开类 Outplayed 的**整局稀疏时间轴预览台**，自由勾选高光/下饭片段、微调合并保留时长或单段起止时长、叠加自定义水印，一键硬件加速合成导出最终 MP4。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **零账号零联网**：软件运行、录屏、粗剪、预览、精剪、水印合成全程 100% 本地离线完成。
2. **双目录自动粗剪流**：缓存目录（默认 `./cache`）暂存整局原片，素材目录（默认 `./clips`）按单局归档粗剪片段与 `events.json`，粗剪校验成功后自动删原片。
3. **高光 + 下饭事件全覆盖**：精准抓取自己击倒敌人（`knockout`）、击杀敌人（`kill`）、自己被击倒（`knocked`，含自伤/自雷）、自己阵亡（`death`，含自雷/摔死/毒死），并支持全局热键 `F8` 手动标记纯喜剧下饭操作。
4. **Outplayed 风格稀疏时间轴预览与精剪**：顶部横向对局条 + 左侧 3 项窄导航（`素材库` / `合集` / `文件夹`）+ 全宽视频预览 + 底部整局长度稀疏时间轴（无素材区变黑不可操作，有素材区高亮可拖动精剪与勾选），支持单局合并与跨局合集。
5. **自定义水印**：设置页支持文字水印或 PNG/WebP 图片水印（位置、边距、透明度、字号/缩放），预览区实时可见，导出时由 FFmpeg 烧录进成片。
6. **轻量化绿色打包**：主程序单文件 ~6–8 MB，配合精简 OBS 便携包 + 单 `ffmpeg.exe`，整包压缩体积控制在 ~110–140 MB，配置文件 `config.json` 存放在程序根目录实现全配置随身携带。

### 非目标（Non-Goals）
- 不做云端上传、账号系统、社交分享链接或社区 Feed。
- 不做复杂非线性剪辑（多轨调色、复杂动画转场、关键帧变速、AI 语音识别字幕）。
- 不支持 TDM/街机/训练场等 PUBG 不生成 `Demos` 回放的模式自动识别（这些模式下仍可用 `F8` 手动标记，且切入 BR 局时不会丢失此前打的 `F8` 标记）。
- 不做任何游戏内存读取或自研进程注入（完全规避 PUBG 反作弊风险）。

### 反目标（Anti-Goals）
- **不可破坏用户素材**：粗剪未校验成功（任一片段缺失/0字节、时间轴对齐校验异常或 `events.json` 写入失败）时，**严禁**删除缓存目录里的原片。
- **不可拖累游戏帧率**：后台挂机时主程序 CPU < 0.5%、内存 < 30 MB；不得因预览或导出导致游戏明显卡顿。
- **不可硬编码网吧固定盘符**：当上次设置的自定义目录（或水印图片）在另一台网吧不存在时，不得崩溃，须自动回退到程序根目录默认路径并提示用户。
- **不可因单次长录打爆网吧磁盘**：空闲大厅、长期 TDM 或未开 PUBG 回放时，缓存视频必须有分段滚动保护，不得无限膨胀。

---

## 3. 全局约束（Global Constraints）

1. **核心技术栈**：Rust (`>= 1.85`) + Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + Vite 6。
2. **目标运行环境**：Windows 10 (1903+) / Windows 11 x64（复用系统 Edge WebView2）。
3. **绝对安全合规**：严禁读取 `TslGame.exe` 内存或编写自定义注入 DLL；仅读取 `%LocalAppData%\TslGame\Saved\Demos` 磁盘文件，录屏完全交给官方签名的 OBS Studio（默认 Game Capture，支持一键切换 Display Capture）。
4. **便携配置优先**：`config.json` 默认读写在 `PUBGAutoRec.exe` 同级目录；缓存/素材/导出目录默认值均为相对路径 `./cache`、`./clips`、`./exports`，用户可在设置中改为任意绝对路径。
5. **Windows 路径安全**：所有生成的文件夹名与文件名不得包含 Windows 非法字符（`/ \ : * ? " < > |`）；对局素材目录统一命名为：`YYYY-MM-DD_HH-MM-SS_<MapName>_<Kills>K_#Rank`（排名缺失时省略 `_#Rank`，例如 `2026-12-28_20-15-30_Erangel_4K_#3`）。
6. **编码器与字体降级策略**：OBS 录制按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动探测降级；FFmpeg 导出优先 `h264_nvenc`，自动探测不可用时无缝回退 `libx264 -preset veryfast`；中文字体渲染优先检测系统 `msyh.ttc` / `simhei.ttf`，确保中文文字水印不乱码。
7. **OBS 便携版本与隔离配置**：内置精简官方 **OBS Studio `30.2.3`**（工程决策：规避 OBS 31+ 强制要求 NVIDIA ≥ 551.76 驱动与新签名证书在老网吧镜像上的兼容坑），启动参数 `--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 监听独立端口 `127.0.0.1:44551`，关键帧间隔固定 `1s` 以保证无损粗剪精度。
8. **软件版本号同步规范**：当前里程碑对外展示版本号为 **`alpha0.1`**，软件内部 SemVer 统一同步为 **`0.1.0-alpha.1`**（覆盖根目录及子 crate `Cargo.toml`、`package.json`、`src-tauri/tauri.conf.json`、`pubgautorec-core` 常量 `APP_DISPLAY_VERSION = "alpha0.1"` / `APP_SEMVER = "0.1.0-alpha.1"`、界面顶栏/设置页版本展示，以及打包产物 `PUBGAutoRec-alpha0.1-win-x64-portable.zip`）。

---

## 4. 实现方案对比与最终选型（Approaches）

在头脑风暴阶段对比了三种基于“精简 OBS 便携版 + FFmpeg”的主程序实现路线：

| 方案 | 优势 | 取舍 | 结论 |
| :--- | :--- | :--- | :--- |
| **方案一：Rust + Tauri v2** | 单文件仅 ~6–8 MB，后台内存 ~15–25 MB，原生独立窗口质感最贴近 Outplayed，性能与体积双优 | Rust 编译和语法门槛比 Go 略高 | **已选定** |
| **方案二：Go + Wails v2** | 同样独立窗口，Go 语法易读易维护 | 体积略大（~12–16 MB），内存略高（~25–40 MB） | 未选 |
| **方案三：Go 托盘 + 本机浏览器** | 不依赖 WebView2，老系统兼容性最强 | 在浏览器标签页内操作，缺少独立桌面客户端体验 | 未选 |

---

## 5. 系统架构与核心模块边界

```text
PUBGAutoRec (Tauri v2 App)
├── Frontend (React + TypeScript + Tailwind v4)
│   ├── LeftRail          # 极窄左栏：素材库 / 合集 / 文件夹 / OBS状态(支持手动启停) / 设置
│   ├── MatchStrip        # 顶部横向对局卡片栏（地图缩略图、时间、地图名、击杀、排名、删除）
│   ├── VideoStage        # 16:9 预览播放器（Tauri asset:// Range 流播）+ 水印实时叠加预览
│   ├── SparseTimeline    # Outplayed 整局稀疏时间轴（空白变黑不可操作，片段高亮可拖动精剪与缩放）
│   ├── MontageView       # 「合集」视图：跨局勾选/收藏筛选、拖拽排序、独立精剪、持久草稿与合成
│   ├── FoldersView       # 「文件夹」视图：一键打开 clips/exports/cache 目录 + 已导出成片列表预览
│   └── SettingsModal     # 设置页：双目录、各事件粗剪前后秒数、合并间隔、捕获模式、音频、热键、自定义水印
└── Rust Backend (src-tauri/src/)
    ├── config.rs         # 便携 config.json 读写、路径解析、跨网吧失效自动回退与警告收集
    ├── pubg_demo.rs      # PUBG Demos 目录监听、PUBG.replayinfo / groggy / kill / ReplaySummary 解析与地图映射
    ├── planner.rs        # 事件聚类（按原始事件间隔）、粗剪窗口扩展、相邻非合并窗口中点防重叠钳制与偏移计算
    ├── obs_controller.rs # 便携 OBS 进程托管、动态分辨率/编码器 basic.ini 写入、obs-websocket v5 控制与事件监听
    ├── ffmpeg.rs         # FFmpeg 粗剪 (-c copy)、精确裁剪拼接、无音轨保护、文字/图片水印 filter_complex 与进度解析
    ├── library.rs        # 素材库扫描、events.json 与 _montage_draft.json 原子读写、单局/片段删除与导出文件列表
    ├── recorder_loop.rs  # TslGame.exe 进程监控 + Demos 完局检测 + 局前 F8 保护 + 45min 缓存滚动保护状态机
    └── commands.rs       # Tauri IPC 命令层、动态 asset_protocol_scope 授权与前端事件推送
```

---

## 6. 核心数据契约

### 6.1 `config.json`（程序根目录）

```json
{
  "schema_version": 1,
  "cache_dir": "./cache",
  "clips_dir": "./clips",
  "export_dir": "./exports",
  "pubg_demos_dir": null,
  "player_nickname_override": null,
  "obs_ws_port": 44551,
  "obs_ws_password": "",
  "capture_mode": "game",
  "record_resolution": "native_cap_1080p",
  "record_fps": 60,
  "max_cache_segment_min": 45,
  "auto_record_on_pubg": true,
  "record_mic": true,
  "delete_cache_after_rough_cut": true,
  "delete_zero_event_cache": true,
  "manual_hotkey": "F8",
  "merge_gap_sec": 25,
  "default_export_pre_sec": 15,
  "default_export_post_sec": 5,
  "event_windows": {
    "knockout": { "enabled": true, "pre_sec": 30, "post_sec": 10 },
    "kill":     { "enabled": true, "pre_sec": 30, "post_sec": 10 },
    "knocked":  { "enabled": true, "pre_sec": 30, "post_sec": 10 },
    "death":    { "enabled": true, "pre_sec": 30, "post_sec": 10 },
    "manual":   { "enabled": true, "pre_sec": 25, "post_sec": 5 }
  },
  "watermark": {
    "enabled": false,
    "mode": "text",
    "text": "PUBGAutoRec",
    "font_size": 28,
    "color": "#FFFFFF",
    "font_path": null,
    "image_path": null,
    "scale_percent": 12,
    "position": "bottom_right",
    "margin_x": 24,
    "margin_y": 24,
    "opacity": 0.75
  }
}
```
- `pubg_demos_dir: null` 表示运行时自动解析 `%LOCALAPPDATA%\TslGame\Saved\Demos`（测试或用户自定义时可覆写）。
- `player_nickname_override: null` 仅当某次 PUBG 版本变动导致 `RecordUserNickName` 为空时提供兜底匹配。
- `capture_mode`: `"game"`（默认，OBS Game Capture 锁定 `TslGame.exe`，防 Alt-Tab 泄露桌面）或 `"display"`（主显示器捕获，黑屏兼容兜底）。
- `record_resolution`: `"native_cap_1080p"`（默认，按主显示器比例最高 1080p60）或 `"native"`（按原生分辨率，最高 1440p60）。

### 6.2 对局素材目录与 `events.json`

每局粗剪完成后，在 `<clips_dir>/2026-12-28_20-15-30_Erangel_4K_#3/` 下存放：
- `clip_01.mp4`, `clip_02.mp4`, ...（粗剪 MP4，无损 `-c copy` + `-movflags +faststart`）
- `events.json`（所有 `clips` 按 `match_start_sec` 升序排列且**严格互不重叠**）：

```json
{
  "schema_version": 1,
  "match_id": "match.bro.official.pc-2018-xx...",
  "folder_name": "2026-12-28_20-15-30_Erangel_4K_#3",
  "started_at_ms": 1798460130000,
  "map_raw": "Baltic_Main",
  "map_name": "Erangel",
  "mode": "squad-fpp",
  "player_name": "PlayerA",
  "kills": 4,
  "rank": 3,
  "match_duration_sec": 1660.0,
  "clips": [
    {
      "id": "clip_01",
      "file": "clip_01.mp4",
      "match_start_sec": 270.0,
      "match_end_sec": 328.0,
      "duration_sec": 58.0,
      "trim_start_sec": 15.0,
      "trim_end_sec": 53.0,
      "selected": true,
      "favorite": false,
      "events": [
        {
          "id": "evt_1",
          "event_type": "knockout",
          "match_time_sec": 300.0,
          "offset_in_clip_sec": 30.0,
          "actor": "PlayerA",
          "target": "EnemyB",
          "self_inflicted": false
        },
        {
          "id": "evt_2",
          "event_type": "kill",
          "match_time_sec": 318.0,
          "offset_in_clip_sec": 48.0,
          "actor": "PlayerA",
          "target": "EnemyB",
          "self_inflicted": false
        }
      ]
    }
  ]
}
```

### 6.3 跨局合集草稿 `<clips_dir>/_montage_draft.json`

```json
{
  "schema_version": 1,
  "items": [
    {
      "id": "m_1",
      "match_folder": "2026-12-28_20-15-30_Erangel_4K_#3",
      "clip_id": "clip_01",
      "trim_start_sec": 12.0,
      "trim_end_sec": 50.0
    }
  ]
}
```
- **工程决策（合集精剪隔离）**：在「合集」页微调某段素材的起止时间，仅修改 `_montage_draft.json`，不覆盖源对局的 `events.json`；当源片段被删除时，加载草稿自动过滤失效条目。

---

## 7. 核心业务流程与工程决策细节

### 7.1 录制与局后自动粗剪状态机
1. **启动与动态适配**：
   - 启动时加载 `config.json`，若 `cache_dir`/`clips_dir`/`export_dir` 或 `watermark.image_path` 不存在/所在盘符不可用，自动回退到程序根目录默认路径并向前端发提示通知。
   - 探测主显示器分辨率与可用硬件编码器（`jim_nvenc` → `amd_amf_h264` → `obs_qsv11` → `obs_x264`），更新便携 OBS 的 `basic.ini`（含 `keyint_sec=1`、捕获模式与音频设置），再以 `--portable --minimize-to-tray --disable-updater --multi` 静默拉起并连接 `127.0.0.1:44551`，通过 `SetRecordDirectory` 设为 `config.cache_dir`，通过 `SetInputMute` 同步 `record_mic` 状态。
   - **工程决策（音频布局）**：OBS 默认捕获系统桌面音频（`wasapi_output_capture`，含队友 KOOK/YY/Discord 语音）+ 默认麦克风（`wasapi_input_capture`），统一混音至 **Track 1**（通过 `SetInputMute` 控制麦克风开关），确保无损 `-c copy` 与 WebView2 `<video>` 100% 正常出声。
2. **游戏运行监控与精准时间锚点**：
   - 每 2 秒扫描进程；当 `TslGame.exe` 运行且 `auto_record_on_pubg == true`（或用户点击 OBS 状态按钮手动开录）时调用 `StartRecord`。
   - **工程决策（时间同步锚点）**：以 OBS WebSocket 推送的 `RecordStateChanged`（`outputState == "OBS_WEBSOCKET_OUTPUT_STARTED"`）瞬间记录 `recording_start_utc_ms`（若 500ms 内未收到事件则回退至 RPC ACK 时间），规避编码器初始化延迟。
   - 激活全局热键 `F8`，按下时记录当前 UTC 毫秒到 `manual_marks_ms` 并向前端推送提示事件。
3. **对局结束检测与局前 F8 保护**：
   - 每 2.5 秒扫描 `Demos` 目录；检测到新子目录后，执行**完局就绪校验**：等待 1.5s 稳定期并读取 `PUBG.replayinfo`，确认 `bIsLive == false && LengthInMS > 0`（若仍为 `bIsLive == true` 或文件被占用，按 1s 间隔重试最多 10 次，防止误在开局时停录）。
   - 调用 `StopRecord` 获取刚录下的缓存原片路径；若 `TslGame.exe` 仍在运行，500ms 后立刻 `StartRecord` 衔接下一局。
   - **时间轴换算与安全校验**：已验证 PUBG `PUBG.replayinfo` 的 `Timestamp` 为**对局开始 UTC 毫秒**，因此任意事件对应原片秒数为 `video_sec = ((started_at_ms + time1_ms) - recording_start_utc_ms) / 1000.0`（手动 `F8` 为 `(mark_utc_ms - recording_start_utc_ms) / 1000.0`）。在粗剪前通过 `ffprobe`/文件时长或估算校验：若计算出的时间区间完全落在录屏有效区间之外，记警告日志并**保留缓存原片**，不误删。
   - **工程决策（局前 TDM/街机 F8 标记不丢失）**：拆分当前录制段内的 `manual_marks_ms`：
     - 落在 `[started_at_ms, started_at_ms + LengthInMS]` 内的归入本局 BR 对局；
     - 早于 `started_at_ms` 且晚于 `recording_start_utc_ms` 的孤立 `F8` 标记，先导出为一个独立的 `YYYY-MM-DD_HH-MM-SS_Manual_0K` 虚拟对局目录。
   - **零事件处理**：若 BR 对局过滤后有效事件数为 0（且无孤立 `F8` 标记），不创建空对局目录；若 `delete_zero_event_cache == true` 则删除原片，否则保留在 `./cache`。
   - **安全清理**：仅当本局（及任何附属 `Manual` 批次）的所有粗剪 `.mp4` 均存在、体积 > 0 且 `events.json` 原子写入成功后，才按 `delete_cache_after_rough_cut` 删除缓存原片。
4. **长录制分段滚动与游戏退出收尾**：
   - **工程决策（45 分钟缓存滚动保护）**：若单段录制持续超过 `max_cache_segment_min`（默认 45 分钟）仍未触发 BR Demo 完局（例如挂在大厅、连续玩街机、或网吧 PUBG 未开启回放），自动轮换录屏（`StopRecord` → 若有 `F8` 标记则导出 `Manual` 局，无标记按 `delete_zero_event_cache` 清理 → 立即开新段）；且若 `TslGame.exe` 连续运行 > 15 分钟未产生任何 Demo，在前端顶部给出温和提示“请确认 PUBG 设置中已开启回放录制”。
   - `TslGame.exe` 退出时停止 OBS 录制，按同样规则处理末尾 `F8` 标记或空缓存。

### 7.2 PUBG 回放解析格式（已验证源码结构）
- **文件外层包装**：`PUBG.replayinfo`、`events/groggy*`、`events/kill*`、`events/ReplaySummary*` 均带 UE4 4 字节小端长度前缀及尾随 `\0`（或偶发前后杂字节），统一截取首个 `{` 至末个 `}` 解析 JSON；旧版 `data/<id>` 文件读取 4 字节长度并去 `\0` 后，逐字节做 `((b as u16 + 1) & 0xff) as u8` 反混淆再截取 `{...}`。
- **地图代号映射表**：`Baltic_Main`/`Erangel_Main` → `Erangel`、`Desert_Main` → `Miramar`、`Savage_Main` → `Sanhok`、`DihorOtok_Main` → `Vikendi`、`Tiger_Main` → `Taego`、`Kiki_Main` → `Deston`、`Neon_Main` → `Rondo`、`Chimera_Main` → `Paramo`、`Summerland_Main` → `Karakin`、`Heaven_Main` → `Haven`；未知地图名去掉 `_Main` 后缀并清洗非法字符。
- **抗字段改名解析（有序 `IndexMap`）**：
  - 使用 `serde_json` `preserve_order` 特性解析 `DataOverview.data` 的 Base64 解码 JSON，保持原始键顺序；
  - 优先按键名提取（`instigatorName`/`killerName` 与 `victimName`），键名随版本变动时自动降级到有序值位置索引 `[1]`（发起者）与 `[3]`（受害者）。
- **本人事件与下饭自伤识别**：
  - 本人昵称取 `RecordUserNickName`（若为空则退回 `config.player_nickname_override`）；
  - `groggy*`：`instigator == me && victim != me` → `knockout`；`victim == me` → `knocked`（当 `instigator.is_empty() || instigator == me` 时标 `self_inflicted: true`）；
  - `kill*`：`killer == me && victim != me` → `kill`；`victim == me` → `death`（当 `killer.is_empty() || killer == me` 时标 `self_inflicted: true`，覆盖自雷、摔死、毒死、轰炸区、载具爆炸）。
- **`ReplaySummary` 降级**：优先解析 `events/ReplaySummary*`（Base64 `data`）或 `data/ReplaySummary*`（`+1` 反混淆）提取本人 `ranking` 和 `numKills`；失败时击杀数取本局 `kill` 事件计数，排名在 `bAllDeadOrWin == true && 无本人 death 事件` 时记为 `Some(1)`，否则 `None`。

### 7.3 事件聚类与防重叠规则（工程决策）
1. **聚类判定**：按 `match_time_sec` 升序排列本局所有启用的事件。当相邻两个事件的**原始时间差** `e[j].match_time_sec - e[j-1].match_time_sec <= config.merge_gap_sec`（默认 `25s`）时，归入同一聚类（单个粗剪片段）；否则拆分为独立片段。
2. **粗剪窗口扩展**：每个聚类 `C` 的期望粗剪窗口为 `[first_event.time - pre(first_event), last_event.time + post(last_event)]`，钳制到 `[0, match_duration_sec]` 及对应缓存视频有效范围。
3. **相邻非合并片段防重叠中点钳制**：若相邻两个独立聚类 `C_k` 与 `C_{k+1}` 的期望粗剪区间存在重叠（`C_k.end > C_{k+1}.start`），以两者边界事件的中点 `mid = (C_k.last_event_time + C_{k+1}.first_event_time) / 2.0` 截断（`C_k.end = min(C_k.end, mid)`，`C_{k+1}.start = max(C_{k+1}.start, mid)`），确保 `events.json` 中所有片段**严格互不重叠**，完美契合单轨 `SparseTimeline`。
4. **初始精剪范围**：每个片段的初始 `trim_start_sec = clamp(first_event_offset - default_export_pre_sec, 0, first_event_offset)`，`trim_end_sec = clamp(last_event_offset + default_export_post_sec, last_event_offset, duration_sec)`。

### 7.4 整局稀疏时间轴与多视图交互（严格还原 V3 概念图）
- **左栏（56px）**：
  - `素材库`：顶部横向对局条 + 片段操作栏（名称、`☆` 收藏开关、`🗑` 删除片段/对局、`合并保留: 前 [15s] 后 [5s]`、`已选 N 段 · MM:SS`、`合成导出 MP4`）+ 全宽 16:9 预览区 + 底部整局稀疏时间轴。
  - `合集`：跨局片段选择器（支持按对局或 `☆` 仅看收藏筛选）+ 已选顺序队列（支持上移/下移/删除与独立微调起止时间，持久化至 `_montage_draft.json`）+ 预览与一键总合成。
  - `文件夹`：快捷打开 `./clips`、`./exports`、`./cache`（调用系统文件资源管理器）+ 展示 `./exports` 下已导出的成片 MP4 列表，支持直接预览或定位文件。
  - 底部 `OBS` 状态点（绿色待命 / 红色录制中 / 灰色未连，点击可手动启停录制）与 `设置` 入口。
- **整局稀疏时间轴交互**：
  - 总宽映射 `0 ~ match_duration_sec`，支持 `1x ~ 10x` 缩放与横向滚动，带事件类型过滤芯片（`全部 / 击倒 / 击杀 / 被击倒 / 阵亡 / F8`）。
  - 无素材区间渲染为深黑不可交互底色（`#090A0E`）；有素材区间高亮显示，含勾选框、精确偏移事件图标、选中态左右黄色精剪手柄；播放到当前片段 `trim_end_sec` 时自动跳至下一个高亮块继续播放。

### 7.5 自定义水印与 FFmpeg 导出管线
- **粗剪管线（`-c copy`）**：对每个聚类执行 `ffmpeg -y -ss <start> -to <end> -i <cache> -c copy -avoid_negative_ts make_zero -movflags +faststart <clip_NN.mp4>`。
- **精确裁剪拼接 + 水印管线**：
  - 接收有序 `ExportSegment[]`（单局勾选或跨局合集）；
  - 为每段构建 `trim` + `setpts=PTS-STARTPTS` 与 `atrim` + `asetpts=PTS-STARTPTS`（若探测到输入片段无音轨，自动补充 `anullsrc` 静音流避免 `concat` 崩溃），拼接为 `concat=n=K:v=1:a=1[vcat][acat]`；
  - 若开启水印：
    - **文字模式**：对 `[vcat]` 追加 `drawtext`（严格转义 `\`、`:`、`'`、`%` 等 FFmpeg 特殊字符；未指定 `font_path` 时按序探测 Windows `C:\Windows\Fonts\msyh.ttc` / `msyhbd.ttc` / `simhei.ttf`，并在 filter 参数中转义盘符冒号 `C\:/...`；支持颜色 + `@opacity` + 轻微阴影）；
    - **图片模式**：将水印图作为附加输入流，按主视频宽度缩放 `scale2ref`（确保不同分辨率视频比例一致）+ `format=rgba,colorchannelmixer=aa=<opacity>` 后 `overlay` 到四角指定边距坐标；设置页选图时默认提供“复制到便携目录 `./assets/`”选项，防止换机失效；
  - 编码输出：优先 `h264_nvenc -preset p4 -cq 21 -c:a aac -b:a 192k -movflags +faststart`，失败时无缝回退 `libx264 -preset veryfast -crf 21`；
  - 进度上报：解析 `-progress pipe:1` 的 `out_time_us`，向前端实时推送 `0%–100%` 进度并支持中途取消（杀子进程并清理未完成临时文件）。

### 7.6 便携打包与 Windows 自动化构建
- 提供 `scripts/package-portable.ps1` 与 `.github/workflows/build-windows.yml`：
  1. 在 `windows-latest` Runner 编译 `PUBGAutoRec.exe`（Tauri v2 release，跳过安装包）；
  2. 下载官方 **OBS Studio `30.2.3` Windows x64 ZIP**，按精简白名单删除 `obs-browser`/`libcef.dll`、虚拟摄像头、多余插件与语言包，注入预配置模板（`portable_mode.txt`、`obs-websocket` 44551 端口配置、`PUBGAutoRec` Profile/Scene）；
  3. 下载 Gyan FFmpeg essentials build 仅提取单文件 `ffmpeg.exe`；
  4. 组装并压缩为 `PUBGAutoRec-alpha0.1-win-x64-portable.zip`（约 110–140 MB）。

---

## 8. 留给实现阶段自主决定的细节（What's Left to the Builder）

- 地图缩略图可内置轻量 SVG/WebP 静态资源在前端 `src/assets/maps/` 中（总计 < 200 KB），无需联网拉图。
- 前端状态管理可用 Zustand 或 React Context，配色严格还原 V3 概念图（`#0F1116` 底色、`#181B23` 卡片、`#F5A623` 琥珀主色）。
- 导出文件名默认格式：`PUBGAutoRec_<YYYY-MM-DD_HH-MM-SS>_<地图或合集>.mp4`，若重名自动追加 `_2` 后缀。
- Tauri v2 Asset Protocol 须在启动时以及用户通过系统对话框选择自定义 `clips_dir`/`export_dir`/水印图片时，通过后端命令动态追加到 `asset_protocol_scope`，确保跨盘符视频与水印图正常加载与 Range 拖动。
