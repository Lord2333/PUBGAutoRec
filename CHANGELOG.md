# 更新日志 (Changelog)

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 规范记录重要变更。

> **版本号映射规范**：对外展示的里程碑版本号与软件内部 SemVer 一一对应，例如 `alpha0.1` = `0.1.0-alpha.1`（统一同步于 Rust `Cargo.toml`、`package.json`、`tauri.conf.json` 与发布产物）。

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
