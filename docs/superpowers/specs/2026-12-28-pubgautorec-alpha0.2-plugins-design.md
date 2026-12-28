# PUBGAutoRec (`alpha0.2`) 外置上传插件系统设计文档（Design Specification）

**日期**：2026-12-28  
**项目名称**：PUBGAutoRec（迭代基线：`Lord2333/PUBGAutoRec` `alpha0.1` / `0.1.0-alpha.1`）  
**目标版本**：`alpha0.2`（内部 SemVer 同步：`0.2.0-alpha.2`）  
**目标平台**：Windows 10 / 11 (x64) 绿色便携版（核心本体继续保持零登录、纯离线、免 VPN）

---

## 1. 背景与设计意图（Intent & Why）

`PUBGAutoRec alpha0.1` 已完整打通“后台 OBS 自动录屏 → PUBG `Demos` 解析无损粗剪 → 稀疏时间轴精剪 + 水印合成导出 MP4”的本地离线闭环。但在网吧实际使用中，剪辑导出成片后仍需手动下载网盘客户端（如 `115-Desktop`）或登录网页逐个上传投稿，操作繁琐。

`alpha0.2` 的核心目标是在**绝不破坏主程序“零账号、纯离线、极小体积”定位**的前提下，为 `PUBGAutoRec` 开放一套**语言无关的外置插件协议（Plugin Protocol v1）**，并随版本提供 **4 个轻量原生 Rust 官方参考插件**（通用 WebDAV/OpenList、115 网盘扫码直连、B站扫码投稿、抖音半自动发布助手）：
- **不装插件时**：主程序与 `alpha0.1` 完全一致，0 网络请求、0 登录入口、0 体积膨胀；
- **安装插件时**：只需将插件文件夹（或官方插件包）解压放进程序根目录 `./plugins/`，即可在导出完成弹窗或「文件夹」已导出成片列表中一键绑定账号、扫码登录、动态填写平台表单并在后台带进度条直传；
- **开放生态**：第三方开发者或用户可用 Rust / Go / Python / Node.js 任意语言，按标准 `plugin.json` + JSONL 协议在几十行代码内接入任意新网盘或短视频平台。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **开放外置插件引擎（Protocol v1）**：主程序扫描 `./plugins/<id>/plugin.json`，通过标准输入输出（UTF-8 JSON Lines）驱动外部子进程（原生二进制或受控白名单脚本运行时），支持账号状态探测、扫码二维码渲染、表单配置、后台上传进度流、中途取消与结果链接展示。
2. **动态表单 UI（Schema-driven）**：主程序不硬编码任何平台专属表单字段；各插件通过 `plugin.json` 声明认证字段与上传字段（支持 `{{map}}`、`{{kills}}`、`{{rank}}`、`{{date}}`、`{{filename}}` 对局元数据模板自动填充）。
3. **4 个轻量单文件 Rust 官方参考插件**（每个体积 ~2–4 MB，零运行时依赖）：
   - `webdav`：标准 WebDAV 流式上传（通吃 123云盘 / 坚果云 / 自建 OpenList(AList) / NAS）；
   - `pan115`：115 网盘扫码直连（可选防互踢终端 `alipaymini`/`wechatmini`/`qandroid`/`tv`/`web`，支持粘贴 Cookie 兜底）+ SHA1 秒传 + 阿里云 OSS 分片直传；
   - `bilibili`：B 站 TV 端扫码登录 + `upos` 多线路分片直传 + App 接口投稿（规避网吧公共 IP 下 Web 端极验人机验证码）+ 可选自动抽帧封面；
   - `douyin-assist`：抖音轻量发布助手（一键复制标题与话题 + 打开 `creator.douyin.com` 发布页 + 资源管理器定位成片，0 风控、永不失效）。
4. **网吧安全隔离与「下机即焚」**：将非敏感配置与登录密钥彻底分层隔离；开启「下机即焚」时，登录凭证仅落在系统 `%TEMP%` 临时会话目录（**永不写入用户 U 盘**），退出软件时同步清空，且下次启动自动清扫上次异常崩溃残留目录。
5. **独立分包与无缝升级**：扩展 `scripts/package-portable.ps1` 与 GitHub Actions，新增 `-Variant plugins` 输出独立插件包 `PUBGAutoRec-plugins-alpha0.2-win-x64.zip`（顶层 `plugins/`，与 `full` / `lite` 同目录解压合并），保持主程序包零膨胀。

### 非目标（Non-Goals）
- 不在主程序内建在线插件商店、远程自动下载或云端同步。
- 不在官方插件中捆绑 Playwright / Chromium 无头浏览器（抖音全自动模拟留给社区按同协议自行扩展）。
- 不修改 `alpha0.1` 已稳定的 OBS 录屏、PUBG `Demos` 解析、粗剪状态机和稀疏时间轴核心逻辑。
- 不支持后台静默自动上传未经过用户确认的视频（每次上传必须由用户主动点击触发）。

### 反目标（Anti-Goals）
- **插件崩溃绝不可拖垮主程序或残留僵尸进程**：任意插件进程异常退出、输出非法 JSON、超时或卡死，主程序必须安全捕获并通过 Windows Job Object 回收整棵子进程树，不得影响预览/录屏。
- **严禁路径越权**：插件清单 `entry` 路径严禁通过 `..` 或绝对路径逃逸出该插件目录。
- **严禁向网吧注册表或 `%APPDATA%` 写凭证**：主程序强制下发 `PUBGAUTOREC_PLUGIN_DATA_DIR` 与 `PUBGAUTOREC_PLUGIN_SECRET_DIR`，所有官方插件严禁读写外部全局路径。
- **绝不破坏导出成片**：上传失败、取消或风控拦截绝不可删除或修改 `./exports` 中的本地成片 MP4。

---

## 3. 全局约束（Global Constraints）

在继承 `alpha0.1` 全部 7 条全局约束的基础上，补充 `alpha0.2` 专属约束：

1. **版本号同步**：对外展示版本升级为 **`alpha0.2`**，软件内部 SemVer 统一同步为 **`0.2.0-alpha.2`**（覆盖根 `Cargo.toml`、`crates/pubgautorec-core`、`src-tauri`、4 个官方插件 crate、`package.json`、`src-tauri/tauri.conf.json`、`APP_DISPLAY_VERSION` / `APP_SEMVER`、`CHANGELOG.md` 与所有发布 ZIP 包名）。
2. **协议语言无关性**：插件宿主通信严格基于 UTF-8 标准输入/输出的单行 JSON（JSONL，`\n` 分隔）；`stderr` 仅作为诊断日志收集，绝不作为协议消息解析。
3. **无插件零感知兼容**：当 `./plugins` 不存在或为空时，应用启动无报错；点击「上传」按钮时展示清晰空状态引导（含“打开插件目录”与协议文档入口）。
4. **向后兼容 `config.json`**：新增的 `plugins` 配置块必须带 `#[serde(default)]`，老用户的 `alpha0.1` `config.json` 无需迁移即可直接启动。
5. **便携分包上限**：`PUBGAutoRec-plugins-alpha0.2-win-x64.zip` 压缩后控制在 **≤ 25 MB**；主包 `full`（≤ 180 MB）与 `lite`（≤ 95 MB）体积上限保持不变。

---

## 4. 实现方案对比与最终选型（Approaches）

在头脑风暴阶段对比了三种基于“统一语言无关 JSONL 子进程宿主协议”的官方参考插件实现路线（WASM 与原生 Rust DLL 因不适合大文件流式分片/TLS 及 ABI 稳定性问题已提前排除）：

| 方案 | 优势 | 取舍 | 结论 |
| :--- | :--- | :--- | :--- |
| **方案 A：统一 Rust 工作区编译 4 个原生单文件 `.exe`** | 单插件仅 2–4 MB、零运行时依赖、网吧解压即用、杀软误报最低、与 `alpha0.1` 共用一套 Rust CI | 115 / B 站协议细节需在 Rust 中自行封装与维护 | **已选定** |
| **方案 B：多语言混编（Go `115driver` + 包装 `biliup`）** | 初版可复用社区现成库/工具 | 仓库引入 Rust + Go + 第三方二进制下载链，CI 与版本维护割裂 | 未选 |
| **方案 C：Python 生态（`p115client`/`biliup`）+ PyInstaller** | 跟进上游 Python 库最快 | 单插件 25–45 MB，冷启动慢，网吧杀软误报率高 | 未选 |

---

## 5. 系统架构与与 `alpha0.1` 的精确集成边界

```text
PUBGAutoRec (alpha0.2 Cargo Workspace)
├── crates/
│   ├── pubgautorec-core/
│   │   └── src/
│   │       ├── config.rs         # [修改] 新增 PluginsConfig（ephemeral_auth_on_exit 等）与 plugins_dir 解析
│   │       ├── library.rs        # [修改] 导出视频旁路元信息（_export_meta.json）供上传表单自动填标题/击杀/地图
│   │       └── plugins.rs        # [新增] 插件发现/校验、白名单运行时解析、模板变量展开、JSONL 子进程驱动、
│   │                             #        Windows Job Object 进程树回收、按插件串行锁、临时凭证目录与下机清扫
│   └── pubgautorec-plugin-sdk/   # [新增] 官方插件共享轻量协议类型、env 路径助手与 JSONL 读写框架
├── plugins/                      # [新增] 4 个独立 Rust 插件二进制（均依赖 pubgautorec-plugin-sdk）
│   ├── webdav/                   # -> plugins/webdav/plugin.json + webdav-uploader.exe
│   ├── pan115/                   # -> plugins/pan115/plugin.json + pan115-uploader.exe
│   ├── bilibili/                 # -> plugins/bilibili/plugin.json + bilibili-uploader.exe
│   └── douyin-assist/            # -> plugins/douyin-assist/plugin.json + douyin-assist.exe
├── src-tauri/src/
│   ├── commands.rs               # [修改] 新增 UploadJobRegistry + 7 个插件/上传 IPC 命令
│   └── lib.rs                    # [修改] 注册新命令 + CloseRequested 关窗上传保护 + RunEvent::Exit 同步清理临时密钥目录
├── src/
│   ├── types/ipc.ts & lib/ipc.ts # [修改] 插件清单、二维码、后台上传任务类型与 IPC/事件订阅
│   ├── store/useAppStore.ts      # [修改] 插件列表、多任务 uploadJobs 字典、登录二维码状态管理
│   └── components/
│       ├── TopBar.tsx            # [修改] 新增后台上传进度胶囊（点击可随时重新打开 UploadModal 查看/取消/复制链接）
│       ├── UploadModal.tsx       # [新增] 选择插件 → 扫码/绑定账号 → Schema 动态表单 → 后台上传进度/取消/结果链接
│       ├── ExportProgressModal.tsx # [修改] 导出完成底栏新增「一键上传」按钮
│       ├── FoldersView.tsx       # [修改] 已导出成片列表每行新增「上传」操作按钮
│       └── SettingsModal.tsx     # [修改] 新增第 5 个标签页「上传插件」（管理插件/账号绑定/下机即焚/打开目录）
├── docs/PLUGIN_PROTOCOL.md       # [新增] 面向社区开发者的开放插件协议 v1 规范与 Python/Node/Rust 示例
└── scripts/package-portable.ps1  # [修改] 新增 -Variant plugins 生成独立插件便携包并纳入 SHA256SUMS.txt
```

---

## 6. 开放插件协议 v1（Open Plugin Protocol v1）契约

### 6.1 目录结构、`runtime` 白名单与 `plugin.json` 清单

插件放置在 `<app_root>/plugins/<plugin_id>/`，主程序启动或刷新时扫描一层子目录中的 `plugin.json`：

```json
{
  "api_version": 1,
  "id": "pan115",
  "name": "115 网盘",
  "version": "0.2.0",
  "category": "cloud_drive",
  "description": "扫码直连 115 网盘，支持秒传与阿里云 OSS 分片直传",
  "runtime": "native",
  "entry": {
    "windows": "pan115-uploader.exe",
    "unix": "pan115-uploader"
  },
  "args": [],
  "auth": {
    "mode": "qr_or_cookie",
    "login_fields": [
      {
        "key": "login_app",
        "label": "扫码终端（防互踢）",
        "type": "select",
        "default": "alipaymini",
        "options": [
          { "value": "alipaymini", "label": "支付宝小程序（推荐，不踢手机端）" },
          { "value": "wechatmini", "label": "微信小程序" },
          { "value": "qandroid", "label": "115 管理端 Android" },
          { "value": "tv", "label": "TV 端" },
          { "value": "web", "label": "网页端" }
        ]
      },
      {
        "key": "cookie_override",
        "label": "或直接粘贴 Cookie（可选）",
        "type": "password",
        "required": false,
        "placeholder": "UID=...; CID=...; SEID=...; KID=..."
      }
    ]
  },
  "upload_fields": [
    {
      "key": "target_cid",
      "label": "目标目录 CID（0 为根目录）",
      "type": "text",
      "default": "0",
      "required": true
    },
    {
      "key": "remote_name",
      "label": "远端文件名",
      "type": "text",
      "default_template": "{{filename}}",
      "required": true
    }
  ],
  "capabilities": {
    "supports_progress": true,
    "supports_cancel": true
  }
}
```

- **工程决策 — 运行时白名单与 Windows 进程树托管**：
  - `runtime` 字段仅允许三个白名单值：`"native"`（默认）、`"python"`、`"node"`。
  - 无论何种 `runtime`，`entry.<os>` 都必须是纯相对路径，规范化后严格位于 `<plugin_dir>` 内部且目标文件存在（彻底禁止 `..` 与绝对路径逃逸）；
  - 当 `runtime == "native"` 时直接启动该二进制；当 `runtime == "python"` 或 `"node"` 时，由宿主调用 `PATH` 上的白名单解释器（Windows 依次尝试 `py -3` / `python`，或 `node`）执行该受检脚本路径，完美解决 Windows `CreateProcessW` 无法直接执行 `.py`/`.js` 的问题，同时不引入 `cmd.exe` 引号注入风险；
  - Windows 上所有插件子进程统一绑定 **Windows Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）**，确保取消、超时或主程序异常退出时自动回收整棵子进程树（含插件拉起的 `ffmpeg.exe` 抽帧进程），零僵尸进程残留。
- **字段类型 `FieldSchema.type`**：支持 `"text" | "password" | "textarea" | "select" | "number" | "checkbox" | "tags"`。
- **模板变量 `default_template`**：主程序在打开 `UploadModal` 时自动替换 `{{map}}`、`{{kills}}`、`{{rank}}`、`{{date}}`、`{{filename}}`、`{{title}}`（若无对局元数据则优雅降级为空/文件名）。

### 6.2 环境变量与“下机即焚”双目录隔离契约（工程决策）

每次调用插件动作，主程序启动短生命周期子进程（工作目录为插件目录），并强制区分**非敏感配置目录**与**敏感凭证目录**：
- `PUBGAUTOREC_API_VERSION=1`
- `PUBGAUTOREC_PLUGIN_DATA_DIR=<app_root>/plugins/<id>/data` — 仅存放**非敏感配置**（如 WebDAV 服务器 URL/默认目录、115 默认目标 CID、B 站默认分区/标签），可长期保留在 U 盘中；
- `PUBGAUTOREC_PLUGIN_SECRET_DIR` — 仅存放**敏感登录态/密码/Cookie/Token**：
  - 当 `ephemeral_auth_on_exit == false`（默认 U 盘便携态）：指向 `<app_root>/plugins/<id>/data/secrets`；
  - 当 `ephemeral_auth_on_exit == true`（网吧「下机即焚」态）：指向主程序本次启动创建的随机系统临时目录 `%TEMP%\PUBGAutoRec-session-<uuid>\<id>`，**登录凭证全程永不写入用户 U 盘或 `./plugins/` 目录**！
  - **清理机制**：正常退出（`RunEvent::Exit`）时，宿主先中止活跃插件进程树，再同步 `remove_dir_all` 清空 `%TEMP%\PUBGAutoRec-session-<uuid>`（< 5ms，绝不卡死退出）；每次软件启动时额外清扫上次因网吧蓝屏/断电/强杀残留的 `%TEMP%\PUBGAutoRec-session-*` 目录（且当「下机即焚」开启时同步清扫可能残留的 `./plugins/*/data/secrets`）。
- `PUBGAUTOREC_FFMPEG_BIN=<resolved_ffmpeg_path>`（供 B 站等需要自动抽帧做封面的插件复用内置 `ffmpeg.exe`，零重复打包）。

### 6.3 Stdin 请求与 Stdout JSONL 事件

主程序向插件 `stdin` 写入**一行 JSON**（取消任务时再写入 `{"action":"cancel"}\n`，等待 2 秒未退出则通过 Job Object 强制终止进程树）：

- **动作 1：`auth_status`**（超时 10s）
  - Stdin：`{"action":"auth_status"}`
  - Stdout：`{"type":"auth_result","logged_in":true,"account_name":"115用户_12345","message":"登录有效"}`
- **动作 2：`auth_login`**（超时 180s）
  - Stdin：`{"action":"auth_login","auth_fields":{"login_app":"alipaymini"}}`
  - Stdout 流：
    1. （若为扫码模式）`{"type":"qr","qr_content":"https://...","hint":"请使用 115 App 扫描二维码","expires_in_sec":120}`（主程序前端直接用轻量 QR 渲染库将 `qr_content` 绘成二维码）
    2. 状态更新：`{"type":"qr_status","status":"waiting|scanned|confirmed|expired|cancelled","message":"已扫码，请在手机确认"}`
    3. 最终结果：`{"type":"auth_result","logged_in":true,"account_name":"...","message":"绑定成功"}`
- **动作 3：`auth_logout`**（超时 10s）
  - Stdin：`{"action":"auth_logout"}`
  - Stdout：`{"type":"auth_result","logged_in":false,"account_name":null,"message":"已清除凭证"}`
- **动作 4：`upload`**（无固定总超时，受用户手动取消或 60s 静默/进程异常保护）
  - Stdin：
    ```json
    {
      "action": "upload",
      "file_path": "D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4",
      "file_size": 104857600,
      "match_meta": { "map_name": "Erangel", "kills": 4, "rank": 3, "label": "Erangel" },
      "fields": { "target_cid": "0", "remote_name": "PUBGAutoRec_2026-12-28_Erangel.mp4" }
    }
    ```
  - Stdout 流：
    - 进度：`{"type":"progress","percent":45.2,"uploaded_bytes":47395635,"total_bytes":104857600,"speed_bps":8388608,"stage":"hashing|uploading|finalizing","message":"正在上传分片 5/10"}`
    - 完成：`{"type":"done","url":"https://...","message":"上传成功（秒传）"}`
    - 失败：`{"type":"error","code":"auth_required|rate_limited|risk_control|network|cancelled|invalid_input|unknown","message":"..."}`

---

## 7. 四个官方参考插件详细技术设计

### 7.1 `webdav` — 通用 WebDAV / OpenList 网盘插件
- **认证模式**：`form`。**双目录拆分存储**：`base_url`、`username`、`default_remote_dir` 存 `PUBGAUTOREC_PLUGIN_DATA_DIR/settings.json`；`password` 单独存 `PUBGAUTOREC_PLUGIN_SECRET_DIR/credential.json`（开启「下机即焚」后下次重启仍保留地址与目录，仅清空密码）。
- **上传流程**：
  1. `auth_status` / `auth_login` 通过 `PROPFIND`（`Depth: 0`）校验连通性与鉴权；
  2. `upload` 逐级 `MKCOL` 确保远端目录存在（忽略 `405`/`301` 已存在状态）；
  3. 使用 `reqwest` 流式异步读取本地文件执行 HTTP `PUT`，每传输 256 KB 节流上报一次 `progress`（含实时字节速率 `speed_bps`）。
- **覆盖场景**：123云盘 WebDAV、坚果云、群晖/飞牛 NAS、自建 OpenList（挂载百度/阿里/夸克/115 等全网盘）。

### 7.2 `pan115` — 115 网盘扫码直连插件
- **工程决策 — 权威协议基准**：以开源 **`SheltonZhu/115driver`（`muxueweiyu/115driver`）** 的 `pkg/driver/qrcode.go`、`upload.go` 与 `pkg/crypto/ec115/cipher.go` 为唯一协议基准（2026 年 8 月起 115 官方 OpenAPI 停服，本插件走经验证的 Web/App 扫码与 OSS 直传链路），并配套固定参数与 `ec115` 加解密测试向量及可选实机冒烟测试（`#[ignore]` + `PAN115_TEST_COOKIE`）：
  - **扫码登录**：
    1. `GET https://qrcodeapi.115.com/api/1.0/web/1.0/token` 获取 `{ uid, time, sign, qrcode }`，立刻通过 `{"type":"qr","qr_content": qrcode}` 展示给用户；
    2. 轮询 `GET https://qrcodeapi.115.com/get/status/?uid=...&time=...&sign=...` 汇报 `waiting(0)` / `scanned(1)` / `confirmed(2)` / `expired(-1)` / `cancelled(-2)`；
    3. 确认后 `POST https://passportapi.115.com/app/1.0/<login_app>/1.0/login/qrcode`（默认 `alipaymini` 避免踢掉手机 115 App）换取 `UID / CID / SEID / KID` Cookie，写入 `PUBGAUTOREC_PLUGIN_SECRET_DIR/credential.json`。
  - **Cookie 兜底**：若用户填写了 `cookie_override`，直接验证 `GET https://my.115.com/?ct=ajax&ac=nav` 拿到用户名并保存。
- **上传流程（秒传 + 阿里云 OSS 分片直传）**：
  1. `POST https://proapi.115.com/app/uploadinfo`（若返回 405 自动降级 `GET`）获取 `user_id`、`userkey` 与单文件上限；
  2. 流式计算文件全量大写 `SHA1`（`fileid`）与前 128 KB 大写 `SHA1`（`preid`），期间通过 `stage: "hashing"` 上报校验进度；
  3. 使用纯 Rust 实现与 `115driver` 逐字节一致的 **`ec115`**（固定 56 字节 P-224 服务端公钥、压缩公钥 + `r1`/`r2` 异或 + 反转时间戳 + `crc_salt = "^j>WD3Kr?J2gLFjD4W2y@"` 生成 `k_ec`；AES-128-CBC + PKCS7 加密请求体；LZ4 解压并解密响应体），向 `POST https://uplb.115.com/4.0/initupload.php?k_ec=<token>` 提交表单（`appversion = "27.0.3.7"`、`md5_salt = "Qclm8MGWUv59TnrR0XPg"`、`sig` 与 `token` 按 `115driver` 公式计算）：
     - 若返回 `status == 7`（二次抽样校验），按 `sign_check`（`start-end`）读取文件区间计算大写 SHA1 写入 `sign_key`/`sign_val` 重试；
     - 若返回 `status == 2`（秒传命中），直接返回 `done`！
  4. 未命中秒传时，`GET https://uplb.115.com/3.0/gettoken.php` 获取阿里云 OSS STS 临时凭证（`AccessKeyId` / `AccessKeySecret` / `SecurityToken`），执行阿里云 OSS V1 签名标准 **Multipart Upload**（每片 10 MB，完成后携带 115 返回的 `x-oss-callback` 与 `x-oss-callback-var` 完成 `CompleteMultipartUpload`），实时推送上传进度与速率。
  5. **目录设置**：默认目标目录 CID 保存在 `PUBGAUTOREC_PLUGIN_DATA_DIR/settings.json`（默认 `0` 根目录），亦支持配置子目录名（如 `PUBGAutoRec`），上传前通过 `webapi.115.com/files` / `files/add` 查找或自动创建目录。

### 7.3 `bilibili` — B 站扫码投稿插件
- **工程决策 — 采用 TV 端扫码 + App 接口投稿（规避网吧 IP 极验风控）**：参考最新 `biliup/biliup` Rust 实现，放弃在共享网吧 IP 上极易触发极验人机验证码的纯 Web `/x/vu/web/add/v3` 路线，改用 **BiliTV QR OAuth + `/x/vu/app/add`**：
  - **认证模式**：`qr`：
    1. 使用 BiliTV `appkey`/`appsec` 签名请求 `POST https://passport.bilibili.com/x/passport-tv-login/qrcode/auth_code` 获取 `auth_code` 与 `url`，推送 `qr` 事件；
    2. 轮询 `POST https://passport.bilibili.com/x/passport-tv-login/qrcode/poll`，一次扫码同时拿到 `token_info.access_token` 与完整 `cookie_info`（`SESSDATA`/`bili_jct`/`DedeUserID`），再查询 `/x/web-interface/nav` 获取 UP 主昵称并写入 `PUBGAUTOREC_PLUGIN_SECRET_DIR/credential.json`。
  - **上传与投稿流程**：
    1. **预上传**：`GET https://member.bilibili.com/preupload`（参数 `name`, `size`, `r=upos`, `profile=ugcfx/bup`, `os=upos`, `upcdn=bda2|qn|ws`），拿到 `endpoint`, `upos_uri`, `auth`, `chunk_size`, `biz_id`；
    2. **分片直传**：初始化 `POST https:<endpoint>/<upos_uri>?uploads&output=json` 获取 `upload_id` → 2 并发 `PUT` 分片上传（附 `X-Upos-Auth`，实时推送字节进度）→ `POST` 合并分片完成；
    3. **可选自动抽帧封面**：若用户开启「自动截取封面」且存在 `PUBGAUTOREC_FFMPEG_BIN`，调用内置 `ffmpeg.exe -ss 00:00:02 -i <video> -vframes 1 -q:v 4 ...` 抽帧并上传至 `POST https://member.bilibili.com/x/vu/web/cover/up`；
    4. **提交稿件**：默认通过 `POST https://member.bilibili.com/x/vu/app/add`（`access_key` + BiliTV 签名，支持设置项可选切换 `web` 接口 `/x/vu/web/add/v3`）提交 `title`、`tid`（默认 `171` 电子竞技，可选 `65` 网络游戏 / `17` 单机游戏）、`tag`（默认 `PUBG,绝地求生,下饭操作`）、`desc`、`copyright: 1`、`cover`、`videos`，成功返回 `https://www.bilibili.com/video/<bvid>`；遇到 `code 406/601` 映射 `rate_limited`，遇到 `21540/21015` 等风控码映射 `risk_control` 并给出明确中文引导。

### 7.4 `douyin-assist` — 抖音轻量半自动发布助手
- **认证模式**：`none`（`category: "assistant"`）。
- **上传动作**：
  1. 按用户表单拼好标题与话题文案（如 `{{map}} {{kills}}杀精彩/下饭合集 #PUBG #绝地求生 #下饭时刻`），写入系统剪贴板；
  2. 调用系统默认浏览器打开 `https://creator.douyin.com/creator-micro/content/upload`；
  3. 调用 `explorer.exe /select,<file_path>` 弹出并高亮该 MP4 文件；
  4. 返回 `{"type":"done","url":"https://creator.douyin.com/creator-micro/content/upload","message":"已复制标题话题并定位视频，拖入浏览器即可发布"}`。

---

## 8. 宿主配置、后台并发模型与前端体验

### 8.1 `config.json` 扩展字段（向后兼容）
```json
{
  "plugins": {
    "ephemeral_auth_on_exit": false,
    "last_plugin_id": null
  }
}
```

### 8.2 后台上传、按插件串行锁与关窗保护（工程决策）
- **后台非阻塞运行**：由于网吧上传 500 MB–2 GB 视频可能耗时数分钟，用户可随时关闭/最小化 `UploadModal` 继续剪辑其他对局；`TopBar` 右侧显示紧凑的**上传进度胶囊**（展示活跃上传数与百分比，点击即重新展开 `UploadModal` 查看详情、取消或复制已完成链接）。
- **同插件串行、跨插件并发**：后端维护按 `plugin_id` 分组的异步锁（`HashMap<String, Arc<tokio::sync::Mutex<()>>>`），允许同时往不同平台（如 115 + B 站）并发上传，同时杜绝同一插件并发读写其凭证/配置文件导致竞态损坏。
- **主窗口关闭保护（`CloseRequested`）**：若用户点击关闭主窗口时仍有上传任务在运行，拦截退出并向前端弹出确认框（“仍有视频正在上传，确定取消上传并退出吗？”）；用户确认（或无活跃上传）后，依次取消所有活跃插件任务（最多等待 2s，超时由 Job Object 强杀），再同步执行「下机即焚」临时凭证目录清理后退出。

### 8.3 导出成片元数据关联（`<export_dir>/_export_meta.json`）
- 在 `start_export` 导出成片成功时，自动将本次导出的 `{ file_name, map_name, kills, rank, label, created_at_ms }` 原子记录到 `<export_dir>/_export_meta.json`（保留最近 200 条）。
- 无论用户在「导出完成弹窗」立刻点「一键上传」，还是稍后在「文件夹」页点某条成片的「上传」，都能自动带出对局地图、击杀、排名，用于自动填充 B 站标题或抖音话题。

### 8.4 前端新增交互
- **`ExportProgressModal`**：导出完成底栏新增琥珀色按钮 **「一键上传」**（未装插件时点击进入空状态引导并可一键打开 `./plugins/`）。
- **`FoldersView`**：已导出成片列表每一行新增 **「上传」** 按钮。
- **`UploadModal`**：
  - 顶部插件选择器（展示已安装插件名称、分类徽标、登录状态绿/灰点）；
  - 未登录时展示一键绑定区域：若为 `qr` / `qr_or_cookie`，点击「扫码绑定」直接内嵌渲染高清二维码 + 实时状态提示（等待扫码 → 已扫码待确认 → 绑定成功）；
  - 已登录时根据 `upload_fields` Schema 自动渲染动态表单（带默认值模板自动替换）+ 一键「开始上传」；
  - 上传中展示阶段文字（计算秒传校验 / 上传中 / 提交稿件）、百分比进度条、实时速度（MB/s）、**「后台运行」**（关闭弹窗不中断）与「取消上传」；完成后显示「复制链接 / 打开链接」。
- **`SettingsModal` 第 5 标签页「上传插件」**：
  - 展示已扫描插件卡片（版本、分类、当前绑定账号、绑定/解绑按钮）；
  - 顶栏提供「刷新插件列表」、「打开 `./plugins/` 目录」；
  - 底部提供网吧安全开关：「退出软件时自动清空所有插件登录凭证（下机即焚）」（默认关闭，标注“网吧公用机推荐开启，凭证仅存临时目录、永不写入 U 盘”）。

---

## 9. 留给实现阶段自主决定的细节（What's Left to the Builder）

- 前端二维码渲染优先使用轻量纯 TS/SVG 库（如 `qrcode` 生成 Data URL 或 SVG），避免引入重型依赖。
- 115 `ec115` 加密模块与 B 站 `upos` 客户端均须以可替换 base URL 的结构体实现，以便在单元测试中用本地 `tokio` Mock HTTP Server 完整覆盖握手、秒传、分片上传、风控报错与取消逻辑；同时为 `pan115` 与 `bilibili` 提供 `#[ignore]` 标记的实机冒烟测试（通过环境变量传入临时测试凭证）供发版前手动验证真实链路。
- `scripts/package-portable.ps1` 中 `-Variant plugins` 自动构建并打包 `plugins/*` 下 4 个官方插件到 `PUBGAutoRec-plugins-<Version>-win-x64.zip`（顶层 `plugins/<id>/` 结构），并追加校验和至 `SHA256SUMS.txt`。
