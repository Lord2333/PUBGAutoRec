# 更新日志 (Changelog)

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 规范记录重要变更。

> **版本号映射规范**：对外展示的里程碑版本号与软件内部 SemVer 一一对应，例如 `alpha0.2` = `0.2.0-alpha.2`、`alpha0.1` = `0.1.0-alpha.1`（统一同步于 Rust `Cargo.toml`、`package.json`、`tauri.conf.json` 与发布产物）。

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
