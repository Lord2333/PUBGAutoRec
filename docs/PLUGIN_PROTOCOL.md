# PUBGAutoRec 开放上传插件协议 v1（Open Plugin Protocol v1）

> **协议版本**：`api_version = 1` · **适用主程序版本**：`PUBGAutoRec alpha0.2+`（`0.2.0-alpha.2` 及以上）  
> **定位**：语言无关、纯标准输入输出（UTF-8 JSON Lines）的外部子进程插件规范，支持使用 **Rust / Go / Python / Node.js / C#** 等任意语言扩展网盘与视频投稿平台，而无需修改主程序。

---

## 1. 设计原则与生命周期

1. **本体零侵入**：当 `./plugins/` 目录不存在或为空时，主程序不产生任何网络请求、登录入口或报错；仅在用户放入插件后才启用上传与绑定能力。
2. **语言无关通信**：宿主与插件严格通过 **UTF-8 单行 JSON（JSONL，`\n` 分隔）** 在 `stdin` / `stdout` 上交互；`stderr` 仅用于输出诊断日志，绝不作为协议消息解析。
3. **短生命周期子进程**：每次动作（状态查询、登录、登出、上传）均由宿主拉起一次独立的插件子进程，工作目录固定为该插件目录 `<plugin_dir>`。
4. **并发与串行模型**：宿主按 `plugin_id` 维护异步互斥锁——**同一插件内的动作严格串行**（防止并发读写配置文件/凭证文件导致损坏），**不同插件间允许并发上传**（例如同时上传至 115 网盘与 B 站）。
5. **绝对安全红线**：
   - 插件**严禁**修改或删除 `./exports/` 中的本地成片 MP4；
   - 插件**严禁**向 Windows 注册表、`%APPDATA%` 或用户主目录写入任何敏感登录凭证，必须严格遵循双目录隔离契约（见第 4 节）。

---

## 2. 目录结构、`runtime` 白名单与路径安全规则

### 2.1 目录布局

所有插件放置在主程序根目录的 `plugins/` 下一级子目录中，每个插件占一个独立目录并包含 `plugin.json` 清单文件：

```text
PUBGAutoRec/
├── PUBGAutoRec.exe
└── plugins/
    ├── webdav/
    │   ├── plugin.json
    │   ├── webdav-uploader.exe
    │   └── data/                 # 宿主自动下发的 PUBGAUTOREC_PLUGIN_DATA_DIR
    │       ├── settings.json     # 非敏感配置（可随 U 盘保留）
    │       └── secrets/          # 仅非“下机即焚”模式下的敏感凭证目录
    └── my-python-plugin/
        ├── plugin.json
        └── main.py
```

- 宿主启动或在设置页点击「刷新插件列表」时，仅扫描 `./plugins/` 下的**一层子目录**。
- 插件目录中的 `plugin.json` 解析失败、字段非法或 `api_version != 1` 时，宿主会记录可读告警并在插件管理页展示，**绝不影响其他插件或主程序运行**。

### 2.2 `id` 与 `api_version` 校验

- `api_version`：必填整数，当前协议固定为 **`1`**；任何非 `1` 版本均会被宿主安全跳过。
- `id`：必填非空字符串，仅允许 ASCII 字母、数字、连字符 `-` 与下划线 `_`（正则 `^[A-Za-z0-9_-]+$`），禁止包含 `.`、`..`、`/`、`\`，且在所有已安装插件中必须唯一。

### 2.3 `runtime` 白名单

为避免 Windows `CreateProcessW` 无法直接执行脚本文件以及 `cmd.exe` 引号注入风险，`plugin.json` 中的 `runtime` 字段**仅接受以下 3 个白名单值**：

| `runtime` 值 | 是否默认 | 启动方式 | 典型场景 |
| :--- | :---: | :--- | :--- |
| `"native"` | 是 | 直接执行 `entry.<os>` 指向的原生二进制文件，并附加 `args` | Rust / Go / C++ / C# 单文件可执行程序（官方插件推荐） |
| `"python"` | 否 | 宿主从 `PATH` 查找白名单 Python 解释器（Windows 依次尝试 `py -3`、`python`；Unix 依次尝试 `python3`、`python`），以 `<python> <entry> [args...]` 直接启动 | 社区轻量脚本插件、快速原型 |
| `"node"` | 否 | 宿主从 `PATH` 调用 `node`，以 `node <entry> [args...]` 直接启动 | JavaScript / TypeScript 生态插件 |

> 宿主始终以参数数组方式直接 `spawn`，**不经过 `cmd.exe /c` 或 `/bin/sh -c`**。

### 2.4 路径约束（Path Containment）安全规则

无论 `runtime` 取何值，宿主对当前操作系统对应的 `entry` 字段（Windows 读取 `entry.windows`，Linux/macOS 读取 `entry.unix`）执行严格的路径逃逸校验：

1. 必须为**非空相对路径**；
2. 明确拒绝包含 `..`（上级目录）、`/` 或 `\` 开头（根路径）以及 Windows 盘符/UNC 前缀（如 `C:\...`、`\\server\...`）的路径；
3. 对 `<plugin_dir>` 与 `<plugin_dir>/<entry>` 同时做符号链接展开规范化（`canonicalize`），强制要求规范化后的目标路径**严格位于 `<plugin_dir>` 目录树内部**，且必须为已存在的普通文件（禁止借符号链接逃逸至插件目录之外）。

---

## 3. `plugin.json` 清单 Schema

### 3.1 完整示例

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

### 3.2 顶层字段说明

| 字段 | 类型 | 必填 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- | :--- |
| `api_version` | `integer` | 是 | — | 固定为 `1` |
| `id` | `string` | 是 | — | 插件唯一标识（`[A-Za-z0-9_-]+`） |
| `name` | `string` | 是 | — | 在界面中展示的插件名称 |
| `version` | `string` | 是 | — | 插件版本号（如 `"0.2.0"`） |
| `category` | `string` | 否 | `"cloud_drive"` | 分类徽标：`"cloud_drive"`（网盘）、`"social"`（视频/社交平台）、`"assistant"`（半自动助手） |
| `description` | `string` | 否 | `""` | 插件简短说明 |
| `runtime` | `string` | 否 | `"native"` | 运行时白名单：`"native"` \| `"python"` \| `"node"` |
| `entry` | `object` | 是 | — | 平台入口路径对象：`{ "windows"?: string, "unix"?: string }`，当前系统对应键必填且受路径安全约束 |
| `args` | `string[]` | 否 | `[]` | 附加命令行参数，按顺序追加在入口路径之后 |
| `auth` | `object` | 否 | `{ "mode": "none", "login_fields": [] }` | 认证方式与登录表单声明（见 3.3） |
| `upload_fields` | `FieldSchema[]` | 否 | `[]` | 上传弹窗中动态渲染的表单字段列表（见 3.4） |
| `capabilities` | `object` | 否 | `{ "supports_progress": true, "supports_cancel": true }` | 插件能力声明：`supports_progress`（是否上报进度流）、`supports_cancel`（是否响应取消指令） |

### 3.3 `auth` 对象说明

| 字段 | 类型 | 必填 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- | :--- |
| `mode` | `string` | 否 | `"none"` | 认证模式：<br>- `"none"`：免登录（如本地助手）；<br>- `"form"`：表单鉴权（如账号密码、API Token、WebDAV）；<br>- `"qr"`：纯扫码登录；<br>- `"qr_or_cookie"`：支持扫码登录，同时也允许通过登录字段（如 Cookie）直接绑定 |
| `login_fields` | `FieldSchema[]` | 否 | `[]` | 登录/绑定面板动态渲染的表单字段，提交时作为 `auth_login` 请求的 `auth_fields` 下发 |

### 3.4 `FieldSchema` 与全部 7 种字段类型

每个表单字段（用于 `auth.login_fields` 或 `upload_fields`）遵循统一的 `FieldSchema` 结构：

| 字段 | 类型 | 必填 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- | :--- |
| `key` | `string` | 是 | — | 字段键名，对应请求 JSON 中 `auth_fields` 或 `fields` 的属性名 |
| `label` | `string` | 是 | — | 前端表单标签文案 |
| `type` | `string` | 是 | — | 控件类型，见下表 7 种标准类型 |
| `required` | `boolean` | 否 | `false` | 是否必填；为 `true` 时前端在提交前校验非空 |
| `default` | `any` | 否 | `null` | 静态默认值（字符串、数字或布尔值） |
| `default_template` | `string` | 否 | `null` | 支持对局元数据模板变量的动态默认值（见第 6 节），仅在 `upload_fields` 中展开 |
| `placeholder` | `string` | 否 | `null` | 输入框占位提示文本 |
| `options` | `FieldOption[]` | 否 | `[]` | 当 `type == "select"` 时的候选项列表，每项为 `{ "value": string, "label": string }` |

**支持的全部 7 种 `FieldSchema.type`：**

| `type` | 前端渲染控件 | 传入插件的 JSON 值类型 | 典型用途 |
| :--- | :--- | :--- | :--- |
| `"text"` | 单行文本输入框 | `string` | 标题、远端路径、目录 CID、服务器地址（支持 `default_template`） |
| `"password"` | 掩码密码输入框 | `string` | 密码、API Key、Cookie（界面隐藏明文） |
| `"textarea"` | 多行文本输入框 | `string` | 视频简介、投稿说明（支持 `default_template`） |
| `"select"` | 下拉单选框 | `string`（匹配 `options[].value`） | 投稿分区、上传线路、扫码终端类型 |
| `"number"` | 数字输入框 | `number` | 并发数、分片大小、超时秒数 |
| `"checkbox"` | 开关/复选框 | `boolean`（`true` / `false`） | 是否自动截取封面、是否打开浏览器 |
| `"tags"` | 标签文本输入框 | `string`（逗号分隔字符串） | 视频标签（如 `"PUBG,绝地求生,下饭操作"`） |

---

## 4. 环境变量契约与网吧「下机即焚」双目录隔离

每次启动插件子进程，宿主都会注入以下环境变量。插件**必须**通过环境变量定位读写目录，严禁硬编码相对路径或写入系统全局目录：

| 环境变量 | 必传 | 值说明 | 用途与安全规则 |
| :--- | :---: | :--- | :--- |
| `PUBGAUTOREC_API_VERSION` | 是 | `"1"` | 告知插件当前宿主协议版本 |
| `PUBGAUTOREC_PLUGIN_DATA_DIR` | 是 | `<app_root>/plugins/<id>/data` | **仅存非敏感配置**（如服务器 URL、默认远端目录、默认分区/标签）。长期保留在便携目录/U 盘中，开启「下机即焚」也不会被删除。 |
| `PUBGAUTOREC_PLUGIN_SECRET_DIR` | 是 | 视模式动态切换（见下方） | **仅存敏感凭证**（密码、Cookie、OAuth Token、`access_token`、`SESSDATA` 等）。 |
| `PUBGAUTOREC_FFMPEG_BIN` | 否 | 已解析的 `ffmpeg.exe` / `ffmpeg` 绝对路径 | 供需要抽帧做封面（如 B 站插件）或媒体探测的插件复用主程序内置 FFmpeg，避免重复打包。若未设置，插件应优雅跳过相关可选功能而非报错崩溃。 |

### 网吧「下机即焚」隔离机制（`ephemeral_auth_on_exit`）

PUBGAutoRec 专为网吧公共电脑场景将配置与凭证彻底拆分为双目录：

- **常规 U 盘便携模式（`ephemeral_auth_on_exit = false`，默认）**：
  - `PUBGAUTOREC_PLUGIN_SECRET_DIR` 指向 `<app_root>/plugins/<id>/data/secrets`。
- **网吧「下机即焚」模式（`ephemeral_auth_on_exit = true`）**：
  - `PUBGAUTOREC_PLUGIN_SECRET_DIR` 指向本次运行在系统临时目录下创建的随机隔离目录：`%TEMP%\PUBGAutoRec-session-<uuid>\<id>`（Unix 下为 `$TMPDIR/PUBGAutoRec-session-<uuid>/<id>`）。
  - **登录凭证全程永不写入 `./plugins/` 或用户 U 盘**！
  - **退出同步清空**：主程序退出（`RunEvent::Exit`）时先终止所有活跃插件进程树，再同步删除整个 `PUBGAutoRec-session-<uuid>` 会话目录（耗时 < 5ms）。
  - **异常崩溃清扫**：每次主程序启动时自动扫描并清理上次因断电、蓝屏或任务管理器强杀残留的 `%TEMP%\PUBGAutoRec-session-*` 目录；若当前已开启「下机即焚」，同时清理残留的 `./plugins/*/data/secrets`（保留 `./plugins/*/data/settings.json`）。
  - **即时生效**：用户在设置页将「下机即焚」由关闭切换为开启并保存时，宿主立即清除已落盘的 `./plugins/*/data/secrets`。

> **插件开发强制规范**：
> 1. 非敏感配置（推荐文件名 `settings.json`）写 `PUBGAUTOREC_PLUGIN_DATA_DIR`；
> 2. 敏感凭证（推荐文件名 `credential.json`）写 `PUBGAUTOREC_PLUGIN_SECRET_DIR`；
> 3. 收到 `auth_logout` 时，**仅删除 `PUBGAUTOREC_PLUGIN_SECRET_DIR` 中的凭证文件**，保留 `PUBGAUTOREC_PLUGIN_DATA_DIR` 中的用户偏好配置。

---

## 5. JSONL 通信协议（Stdin 动作 & Stdout 事件）

### 5.1 帧格式与流约束

- 编码固定为 **UTF-8**，每条消息必须是**单行紧凑 JSON**，以 `\n` 结尾，消息内部不得包含未转义的换行符 `\n` 或 `\r`。
- 插件每向 `stdout` 输出一条事件后，**必须立即 `flush`**，否则宿主无法实时收到二维码与上传进度。
- `stderr` 内容由宿主收集为诊断日志，不会破坏协议解析；宿主遇到无法解析的非 JSON `stdout` 行时会记录警告并跳过，不会崩溃。
- **Stdin 保持打开语义**：宿主写入首条请求后**不会立即关闭 `stdin`**，以便用户中途点击取消时继续向同一管道写入 `{"action":"cancel"}\n`。插件监听取消指令时，**切勿将正常的 `stdin` EOF 视为取消**（便于独立测试脚本通过单行管道调试插件）。

### 5.2 Stdin 请求动作（宿主 → 插件）

共定义 **5 种**请求动作，以 `"action"` 字段区分：

#### 1) `auth_status` — 探测当前绑定状态（超时：10s）

```json
{"action":"auth_status"}
```

- 插件检查 `PUBGAUTOREC_PLUGIN_SECRET_DIR`（及必要的远端探活）后，输出一条终态 `auth_result` 事件（或 `error`）并退出。
- 免登录插件（`auth.mode = "none"`）应直接返回 `{"type":"auth_result","logged_in":true,"account_name":"免登录本地助手"}`。

#### 2) `auth_login` — 执行登录/绑定（超时：180s）

```json
{"action":"auth_login","auth_fields":{"login_app":"alipaymini","cookie_override":""}}
```

- `auth_fields`：由 `plugin.json` 中 `auth.login_fields` 收集到的键值对对象（可能为空 `{}`）。
- 扫码模式下，插件先输出 `qr` 事件（前端直接渲染为二维码），轮询期间按需输出多条 `qr_status` 事件，最终输出一条终态 `auth_result`（或 `error`）并退出。

#### 3) `auth_logout` — 解除绑定并清除凭证（超时：10s）

```json
{"action":"auth_logout"}
```

- 插件删除 `PUBGAUTOREC_PLUGIN_SECRET_DIR` 下的凭证文件（保留 `PUBGAUTOREC_PLUGIN_DATA_DIR` 配置），输出 `{"type":"auth_result","logged_in":false,"account_name":null,"message":"已清除凭证"}` 并退出。

#### 4) `upload` — 上传导出成片（无固定总超时）

```json
{
  "action": "upload",
  "file_path": "D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4",
  "file_size": 104857600,
  "match_meta": {
    "map_name": "Erangel",
    "kills": 4,
    "rank": 3,
    "label": "Erangel"
  },
  "fields": {
    "target_cid": "0",
    "remote_name": "PUBGAutoRec_2026-12-28_Erangel.mp4"
  }
}
```

- `file_path`（`string`）：本地成片 MP4 绝对路径。
- `file_size`（`u64`）：文件字节大小。
- `match_meta`（`object | null`）：可选的对局元信息（`map_name`、`kills`、`rank`、`label`），若成片无旁路元信息则为 `null`。
- `fields`（`object`）：用户在上传表单中填写的值（已按 `upload_fields` Schema 收集并展开模板默认值）。
- 执行期间可输出 0 到 N 条 `progress` 事件，最终必须输出一条终态 `done` 或 `error` 事件后退出。

#### 5) `cancel` — 取消进行中的任务（运行中追加写入）

```json
{"action":"cancel"}
```

- 当用户在界面点击「取消上传」、「取消扫码」或确认关闭主窗口时，宿主向仍在运行的子进程 `stdin` 写入该行并刷新。
- 插件收到后应尽快中止网络请求/子进程，可选输出 `{"type":"error","code":"cancelled","message":"用户已取消"}` 并以 0 退出码退出。

---

### 5.3 Stdout 事件流（插件 → 宿主）

共定义 **6 种**事件，以 `"type"` 字段区分：

#### 1) `qr` — 二维码内容（中间事件，用于 `auth_login`）

```json
{"type":"qr","qr_content":"https://qrcodeapi.115.com/...","hint":"请使用 115 App 扫描二维码","expires_in_sec":120}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `qr_content` | `string` | 是 | 二维码原始文本或 URL，宿主前端内置轻量二维码库直接绘成高清二维码 |
| `hint` | `string \| null` | 否 | 展示在二维码下方的操作提示 |
| `expires_in_sec` | `u32 \| null` | 否 | 二维码有效期（秒） |

#### 2) `qr_status` — 扫码状态更新（中间事件，用于 `auth_login`）

```json
{"type":"qr_status","status":"scanned","message":"已扫码，请在手机确认"}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `status` | `string` | 是 | 标准状态值：`"waiting"` \| `"scanned"` \| `"confirmed"` \| `"expired"` \| `"cancelled"` |
| `message` | `string \| null` | 否 | 面向用户的中文状态文案 |

#### 3) `auth_result` — 认证结果（`auth_status` / `auth_login` / `auth_logout` 终态事件）

```json
{"type":"auth_result","logged_in":true,"account_name":"115用户_12345","message":"绑定成功"}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `logged_in` | `boolean` | 是 | 当前是否处于有效登录态 |
| `account_name` | `string \| null` | 否 | 界面显示的账号昵称/标识（如 `user@dav.example.com`） |
| `message` | `string \| null` | 否 | 状态说明 |

#### 4) `progress` — 上传进度（中间事件，用于 `upload`）

```json
{"type":"progress","percent":45.2,"uploaded_bytes":47395635,"total_bytes":104857600,"speed_bps":8388608,"stage":"uploading","message":"正在上传分片 5/10"}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `percent` | `f32` | 是 | 百分比进度（`0.0` ~ `100.0`） |
| `uploaded_bytes` | `u64` | 是 | 已处理/已上传字节数 |
| `total_bytes` | `u64` | 是 | 总字节数 |
| `speed_bps` | `u64` | 否（默认 `0`） | 实时速率（Bytes/s），前端换算为 `MB/s` 显示 |
| `stage` | `string` | 否（默认 `""`） | 推荐阶段值：`"hashing"`（校验/秒传计算）、`"uploading"`（传输分片）、`"finalizing"`（合并/投稿提交） |
| `message` | `string \| null` | 否 | 进度详情文字 |

> **节流建议**：建议按 **每 ≥ 256 KB 或每 ≥ 250 ms** 节流推送一次 `progress`，既保证进度条丝滑，又避免大文件上传时产生过多 IPC 刷新。

#### 5) `done` — 上传成功（`upload` 终态事件）

```json
{"type":"done","url":"https://www.bilibili.com/video/BV1xx411c7mD","message":"投稿成功"}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `url` | `string \| null` | 否 | 上传后可访问的链接（展示「复制链接 / 打开链接」按钮） |
| `message` | `string \| null` | 否 | 完成提示（如“上传成功（秒传）”） |

#### 6) `error` — 执行失败（通用终态事件）

```json
{"type":"error","code":"risk_control","message":"触发平台人机验证风控，请稍后重试或切换 App 投稿接口"}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :---: | :--- |
| `code` | `string` | 是 | 标准错误码，见 5.5 节 |
| `message` | `string` | 是 | 面向用户的明确错误原因与建议 |

---

### 5.4 超时规则、取消宽限与 Windows Job Object 进程树回收

| 动作 | 超时规则 | 备注 |
| :--- | :--- | :--- |
| `auth_status` | **10 秒** | 超时后宿主强杀子进程并回报错误 |
| `auth_login` | **180 秒** | 留足扫码与手机确认时间，支持随时通过 `cancel` 中止 |
| `auth_logout` | **10 秒** | 超时后宿主强杀子进程 |
| `upload` | **无固定总超时** | 支持大文件长时间后台上传；受用户主动取消、进程异常退出及 60 秒静默超时保护（上传期间请定期推送 `progress` 心跳） |

**取消与防僵尸进程机制：**
1. 取消动作触发时，宿主先向子进程 `stdin` 写入 `{"action":"cancel"}\n` 并刷新，进入 **2 秒优雅退出宽限期**；
2. 若子进程在 2 秒内仍未退出（或卡死、未响应 `cancel`），宿主立即强制终止进程；
3. 在 Windows 平台上，所有插件子进程在创建后立即绑定至宿主管理的 **Windows Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）**。一旦取消超时、发生超时或主程序异常退出，操作系统内核会自动回收该插件及其拉起的**整棵子进程树**（例如 B 站插件调用的抽帧 `ffmpeg.exe`），确保零僵尸进程残留。

---

### 5.5 标准错误码（`error.code`）

插件在输出 `{"type":"error", ...}` 时，请优先映射到以下 **7 个标准错误码**，便于主程序前端给出统一提示或引导重新绑定：

| 错误码 | 含义 | 典型触发场景 |
| :--- | :--- | :--- |
| `auth_required` | 未登录或凭证已失效 | 凭证文件不存在、HTTP `401`/`403`、B 站 `-101`、115 Cookie 过期 |
| `rate_limited` | 触发频率限制/限流 | HTTP `429`、B 站稿件频控 `406`/`601` |
| `risk_control` | 触发平台风控或验证码拦截 | 网吧公共 IP 触发极验验证码、B 站 `21540`/`21015`/`21545`、账号异常验证 |
| `network` | 网络与服务端异常 | DNS 失败、连接超时、TLS 握手失败、上游 5xx |
| `cancelled` | 任务被取消 | 收到 `{"action":"cancel"}` 后主动中止上传或扫码 |
| `invalid_input` | 参数或输入文件非法 | 缺少必填字段、URL 格式错误、本地视频文件不存在 |
| `unknown` | 未分类错误 | 其他意外异常或子进程未输出终态事件即崩溃退出 |

---

## 6. 表单模板变量（`default_template`）

主程序在导出成片时会将对局元信息原子记录至 `<export_dir>/_export_meta.json`（保留最近 200 条）。当用户打开上传弹窗时，宿主会自动将 `upload_fields` 中声明了 `default_template` 的字段展开为默认值：

| 模板变量 | 数据来源 | 示例值 | 无元信息时的优雅降级行为 |
| :--- | :--- | :--- | :--- |
| `{{map}}` | `_export_meta.json` 的 `map_name` | `Erangel` | 降级为空字符串（不残留 `{{map}}`） |
| `{{kills}}` | `_export_meta.json` 的 `kills` | `4` | 降级为空字符串或 `0` |
| `{{rank}}` | `_export_meta.json` 的 `rank` | `3` | 降级为空字符串 |
| `{{date}}` | 导出时间 `created_at_ms`（本地日期 `YYYY-MM-DD`） | `2026-12-28` | 使用当前本地日期 |
| `{{filename}}` | 成片完整文件名（含扩展名） | `PUBGAutoRec_2026-12-28_Erangel.mp4` | 始终可用（取自文件路径文件名） |
| `{{title}}` | `_export_meta.json` 的 `label` | `Erangel` | 降级为去除扩展名后的文件名 |

> 展开过程保证**不会残留任何未替换的 `{{...}}` 花括号**，即使面对跨局合集或手动放入 `./exports/` 的 MP4 也能生成干净的默认标题与文件名。

---

## 7. 快速上手示例（可直接复制运行）

### 7.1 示例一：极简 Python 插件（`runtime: "python"`，零第三方依赖）

在 `<app_root>/plugins/demo-py/` 下创建以下两个文件即可立即被 PUBGAutoRec 识别：

**1) `plugins/demo-py/plugin.json`**

```json
{
  "api_version": 1,
  "id": "demo-py",
  "name": "示例网盘 (Python)",
  "version": "0.1.0",
  "category": "cloud_drive",
  "description": "零依赖 Python 插件模板，演示双目录密钥隔离与进度/取消协议",
  "runtime": "python",
  "entry": {
    "windows": "main.py",
    "unix": "main.py"
  },
  "args": [],
  "auth": {
    "mode": "form",
    "login_fields": [
      { "key": "endpoint", "label": "上传地址", "type": "text", "required": true, "placeholder": "https://upload.example.com" },
      { "key": "api_token", "label": "API Token", "type": "password", "required": true }
    ]
  },
  "upload_fields": [
    { "key": "remote_name", "label": "远端文件名", "type": "text", "required": true, "default_template": "{{filename}}" },
    { "key": "note", "label": "备注", "type": "text", "required": false, "default_template": "{{map}} {{kills}}杀 ({{date}})" }
  ],
  "capabilities": {
    "supports_progress": true,
    "supports_cancel": true
  }
}
```

**2) `plugins/demo-py/main.py`（约 50 行，零第三方依赖）**

```python
import json, os, sys, threading, time
from pathlib import Path

DATA_DIR = Path(os.environ["PUBGAUTOREC_PLUGIN_DATA_DIR"])
SECRET_DIR = Path(os.environ["PUBGAUTOREC_PLUGIN_SECRET_DIR"])
CFG_FILE, CRED_FILE = DATA_DIR / "settings.json", SECRET_DIR / "credential.json"
cancel_ev = threading.Event()

def emit(evt: dict) -> None:
    print(json.dumps(evt, ensure_ascii=False), flush=True)

def watch_cancel() -> None:
    for raw in sys.stdin:
        try:
            if json.loads(raw).get("action") == "cancel":
                cancel_ev.set()
                break
        except Exception:
            pass

req = json.loads(sys.stdin.readline())
threading.Thread(target=watch_cancel, daemon=True).start()
act = req.get("action")

if act == "auth_status":
    ok = CRED_FILE.is_file()
    emit({"type": "auth_result", "logged_in": ok, "account_name": "DemoAccount" if ok else None})
elif act == "auth_login":
    f = req.get("auth_fields") or {}
    if not f.get("endpoint") or not f.get("api_token"):
        emit({"type": "error", "code": "invalid_input", "message": "请填写上传地址与 API Token"})
    else:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        SECRET_DIR.mkdir(parents=True, exist_ok=True)
        CFG_FILE.write_text(json.dumps({"endpoint": f["endpoint"]}), encoding="utf-8")
        CRED_FILE.write_text(json.dumps({"api_token": f["api_token"]}), encoding="utf-8")
        emit({"type": "auth_result", "logged_in": True, "account_name": "DemoAccount", "message": "绑定成功"})
elif act == "auth_logout":
    CRED_FILE.unlink(missing_ok=True)  # 仅删除凭证，保留 settings.json
    emit({"type": "auth_result", "logged_in": False, "account_name": None, "message": "已解除绑定"})
elif act == "upload":
    if not CRED_FILE.is_file():
        emit({"type": "error", "code": "auth_required", "message": "请先绑定账号"})
    elif not Path(req.get("file_path", "")).is_file():
        emit({"type": "error", "code": "invalid_input", "message": "待上传成片不存在"})
    else:
        total = int(req.get("file_size") or 0)
        for pct in (25, 50, 75, 100):
            if cancel_ev.is_set():
                emit({"type": "error", "code": "cancelled", "message": "上传已取消"})
                sys.exit(0)
            time.sleep(0.2)  # 实际插件请替换为流式 HTTP PUT/POST 分片上传
            emit({"type": "progress", "percent": float(pct), "uploaded_bytes": total * pct // 100,
                  "total_bytes": total, "speed_bps": 5_242_880, "stage": "uploading", "message": f"上传中 {pct}%"})
        emit({"type": "done", "url": "https://upload.example.com/ok", "message": "上传成功"})
```

---

### 7.2 示例二：最小 Rust 原生插件（使用 `pubgautorec-plugin-sdk`）

若希望像官方插件一样编译为 2–4 MB 单文件 `.exe`（零运行时依赖、网吧解压即用），可直接复用工作区内的 `pubgautorec-plugin-sdk`：

**1) `plugin.json`**

```json
{
  "api_version": 1,
  "id": "demo-rust",
  "name": "示例网盘 (Rust)",
  "version": "0.1.0",
  "category": "cloud_drive",
  "description": "基于 pubgautorec-plugin-sdk 的原生单文件上传插件模板",
  "runtime": "native",
  "entry": {
    "windows": "demo-rust-uploader.exe",
    "unix": "demo-rust-uploader"
  },
  "args": [],
  "auth": {
    "mode": "form",
    "login_fields": [
      { "key": "endpoint", "label": "上传地址", "type": "text", "required": true },
      { "key": "api_token", "label": "API Token", "type": "password", "required": true }
    ]
  },
  "upload_fields": [
    { "key": "remote_name", "label": "远端文件名", "type": "text", "required": true, "default_template": "{{filename}}" }
  ],
  "capabilities": {
    "supports_progress": true,
    "supports_cancel": true
  }
}
```

**2) `Cargo.toml`**

```toml
[package]
name = "demo-rust-uploader"
version = "0.1.0"
edition = "2021"

[dependencies]
pubgautorec-plugin-sdk = { path = "../../crates/pubgautorec-plugin-sdk" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "time"] }
```

**3) `src/main.rs`**

```rust
use std::path::Path;
use std::time::Duration;

use pubgautorec_plugin_sdk::{
    emit_event, load_plugin_env, read_initial_request_with_cancel, read_json_optional,
    write_json_atomic, PluginEvent, PluginRequest,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Settings {
    endpoint: String,
}

#[derive(Serialize, Deserialize)]
#[allow(dead_code)]
struct Credential {
    api_token: String,
}

#[tokio::main]
async fn main() {
    let env = match load_plugin_env() {
        Ok(env) => env,
        Err(msg) => {
            emit_event(&PluginEvent::Error { code: "invalid_input".into(), message: msg });
            return;
        }
    };
    let (req, cancel) = match read_initial_request_with_cancel() {
        Ok(pair) => pair,
        Err(msg) => {
            emit_event(&PluginEvent::Error { code: "invalid_input".into(), message: msg });
            return;
        }
    };

    let cfg_path = env.data_dir.join("settings.json");
    let cred_path = env.secret_dir.join("credential.json");

    match req {
        PluginRequest::AuthStatus => {
            let logged_in = read_json_optional::<Credential>(&cred_path).ok().flatten().is_some();
            emit_event(&PluginEvent::AuthResult {
                logged_in,
                account_name: logged_in.then(|| "DemoAccount".into()),
                message: None,
            });
        }
        PluginRequest::AuthLogin { auth_fields } => {
            let endpoint = auth_fields["endpoint"].as_str().unwrap_or("").trim();
            let token = auth_fields["api_token"].as_str().unwrap_or("").trim();
            if endpoint.is_empty() || token.is_empty() {
                emit_event(&PluginEvent::Error {
                    code: "invalid_input".into(),
                    message: "请填写上传地址与 API Token".into(),
                });
                return;
            }
            if let Err(e) = write_json_atomic(&cfg_path, &Settings { endpoint: endpoint.into() })
                .and_then(|_| write_json_atomic(&cred_path, &Credential { api_token: token.into() }))
            {
                emit_event(&PluginEvent::Error { code: "unknown".into(), message: e });
                return;
            }
            emit_event(&PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some("DemoAccount".into()),
                message: Some("绑定成功".into()),
            });
        }
        PluginRequest::AuthLogout => {
            let _ = std::fs::remove_file(&cred_path); // 仅清除 SECRET_DIR 凭证
            emit_event(&PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("已解除绑定".into()),
            });
        }
        PluginRequest::Upload { file_path, file_size, .. } => {
            if read_json_optional::<Credential>(&cred_path).ok().flatten().is_none() {
                emit_event(&PluginEvent::Error { code: "auth_required".into(), message: "请先绑定账号".into() });
                return;
            }
            if !Path::new(&file_path).is_file() {
                emit_event(&PluginEvent::Error { code: "invalid_input".into(), message: "待上传文件不存在".into() });
                return;
            }
            for step in [25u64, 50, 75, 100] {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        emit_event(&PluginEvent::Error { code: "cancelled".into(), message: "上传已取消".into() });
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {}
                }
                emit_event(&PluginEvent::Progress {
                    percent: step as f32,
                    uploaded_bytes: file_size.saturating_mul(step) / 100,
                    total_bytes: file_size,
                    speed_bps: 5_242_880,
                    stage: "uploading".into(),
                    message: Some(format!("上传中 {step}%")),
                });
            }
            emit_event(&PluginEvent::Done {
                url: Some("https://upload.example.com/ok".into()),
                message: Some("上传成功".into()),
            });
        }
        PluginRequest::Cancel => {}
    }
}
```

---

## 8. 本地命令行快速调试

在将插件放入 `./plugins/<id>/` 前，可直接在终端通过环境变量与单行 JSON 管道验证插件行为：

```bash
# 1. 验证 plugin.json 语法
jq . plugins/demo-py/plugin.json > /dev/null

# 2. 测试 auth_login（非敏感配置写 DATA_DIR，凭证写 SECRET_DIR）
echo '{"action":"auth_login","auth_fields":{"endpoint":"https://upload.example.com","api_token":"demo-secret"}}' | \
  PUBGAUTOREC_API_VERSION=1 \
  PUBGAUTOREC_PLUGIN_DATA_DIR=/tmp/demo-data \
  PUBGAUTOREC_PLUGIN_SECRET_DIR=/tmp/demo-secret \
  python3 plugins/demo-py/main.py

# 3. 测试 auth_status
echo '{"action":"auth_status"}' | \
  PUBGAUTOREC_API_VERSION=1 \
  PUBGAUTOREC_PLUGIN_DATA_DIR=/tmp/demo-data \
  PUBGAUTOREC_PLUGIN_SECRET_DIR=/tmp/demo-secret \
  python3 plugins/demo-py/main.py
```

PowerShell 示例（Windows）：

```powershell
$env:PUBGAUTOREC_API_VERSION = "1"
$env:PUBGAUTOREC_PLUGIN_DATA_DIR = "$env:TEMP\demo-data"
$env:PUBGAUTOREC_PLUGIN_SECRET_DIR = "$env:TEMP\demo-secret"
'{"action":"auth_status"}' | .\plugins\webdav\webdav-uploader.exe
```

更多完整实现可参考本仓库 `plugins/` 目录下的 4 个官方插件源码（`webdav`、`pan115`、`bilibili`、`douyin-assist`）。
