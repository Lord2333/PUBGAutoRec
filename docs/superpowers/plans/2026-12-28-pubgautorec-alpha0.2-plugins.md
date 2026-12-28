# PUBGAutoRec (`alpha0.2`) External Upload Plugin System Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Version:** Display `alpha0.2` / Internal SemVer `0.2.0-alpha.2` (synced across workspace `Cargo.toml`, `crates/pubgautorec-core`, `crates/pubgautorec-plugin-sdk`, `plugins/*`, `src-tauri`, `package.json`, `tauri.conf.json`, `CHANGELOG.md`, and release ZIPs including `PUBGAutoRec-plugins-alpha0.2-win-x64.zip`)

**Goal:** Extend `Lord2333/PUBGAutoRec` (`alpha0.1`) to `alpha0.2` with a language-agnostic JSONL external upload plugin host, netcafe "下机即焚" credential isolation, Schema-driven non-blocking upload UI, 4 lightweight native Rust reference plugins (`webdav`, `pan115`, `bilibili`, `douyin-assist`), developer protocol docs, and standalone portable plugin packaging.

**Architecture:** Adds a pure-Rust plugin host module (`crates/pubgautorec-core/src/plugins.rs`) and shared lightweight SDK crate (`crates/pubgautorec-plugin-sdk`) plus 4 standalone binary crates under `plugins/` in the existing Cargo workspace. The host launches short-lived plugin subprocesses (native binaries or allowlisted `python`/`node` scripts strictly inside `<plugin_dir>`), wraps them in Windows Job Objects for leak-free cancellation, isolates non-sensitive settings (`PUBGAUTOREC_PLUGIN_DATA_DIR`) from sensitive credentials (`PUBGAUTOREC_PLUGIN_SECRET_DIR`, redirected to a per-run `%TEMP%` directory when "下机即焚" is enabled), and bridges live QR/progress events through `src-tauri` to a non-blocking React `UploadModal`, `TopBar` background upload pill, and `SettingsModal` plugin manager.

**Tech Stack:** Rust (`>= 1.85`), `tokio`, `tokio-util`, `serde`/`serde_json`, `reqwest` (rustls, streaming), `sha1`, `md-5`, `hmac`, `p224`, `aes`, `cbc`, `lz4_flex`, `crc32fast`, `base64`, `urlencoding`, `windows-sys` (Job Object on Windows target); React 19, TypeScript 5, Tailwind CSS v4, Zustand, `qrcode`, Lucide Icons, Vitest + Testing Library; PowerShell `package-portable.ps1` + GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-28-pubgautorec-alpha0.2-plugins-design.md`

## Global Constraints

1. **继承 `alpha0.1` 核心红线**：不破坏零登录、纯离线本体定位；严禁读取游戏内存/注入 DLL；主程序 `full`（≤ 180 MB）与 `lite`（≤ 95 MB）便携包保持零膨胀。
2. **版本号同步**：对外展示版本升级为 **`alpha0.2`**，软件内部 SemVer 统一同步为 **`0.2.0-alpha.2`**（覆盖根 `Cargo.toml`、`crates/pubgautorec-core`、`src-tauri`、4 个官方插件 crate、`package.json`、`src-tauri/tauri.conf.json`、`APP_DISPLAY_VERSION` / `APP_SEMVER`、`CHANGELOG.md` 与所有发布 ZIP 包名）。
3. **协议语言无关性**：插件宿主通信严格基于 UTF-8 标准输入/输出的单行 JSON（JSONL，`\n` 分隔）；`stderr` 仅作为诊断日志收集，绝不作为协议消息解析。
4. **无插件零感知兼容**：当 `./plugins` 不存在或为空时，应用启动无报错；点击「上传」按钮时展示清晰空状态引导（含“打开插件目录”与协议文档入口）。
5. **向后兼容 `config.json`**：新增的 `plugins` 配置块必须带 `#[serde(default)]`，老用户的 `alpha0.1` `config.json` 无需迁移即可直接启动。
6. **便携分包上限**：`PUBGAutoRec-plugins-alpha0.2-win-x64.zip` 压缩后控制在 **≤ 25 MB**；主包 `full`（≤ 180 MB）与 `lite`（≤ 95 MB）体积上限保持不变。
7. **网吧安全红线**：严格区分 `PUBGAUTOREC_PLUGIN_DATA_DIR`（非敏感配置）与 `PUBGAUTOREC_PLUGIN_SECRET_DIR`（敏感密钥）；开启「下机即焚」时，密钥仅存 `%TEMP%\PUBGAutoRec-session-<uuid>\<id>`，永不写入用户 U 盘或注册表/`%APPDATA%`。

## Review Focus

1. **Path traversal, bad manifest, or non-JSON/crashing third-party plugin (`plugins.rs`, Task 2):** A `plugin.json` pointing `entry` outside `<plugin_dir>` (e.g. `../../cmd.exe`), declaring `api_version != 1`, or a plugin process printing malformed stdout lines or crashing mid-upload must be safely rejected or reported as an error without panicking the host or leaking processes.
2. **"下机即焚" (`ephemeral_auth_on_exit`) secret isolation & crash-leftover sweep (`config.rs` & `plugins.rs`, Task 1 & Task 2):** With `ephemeral_auth_on_exit = true`, `PUBGAUTOREC_PLUGIN_SECRET_DIR` must resolve under system temp (never inside `<app_root>/plugins/`), graceful exit must wipe the temp session dir while leaving `<app_root>/plugins/<id>/data/settings.json` intact, and startup sweep must delete orphaned `PUBGAutoRec-session-*` dirs from prior crashes.
3. **115 `ec115` wire framing, `status == 7` range-SHA1 retry, & rapid-upload vs. OSS multipart fallback (`plugins/pan115`, Task 5):** `ec115` P-224 ECDH + AES-128-CBC + LZ4 roundtrip, `k_ec` CRC32 token, `GenerateSignature`/`GenerateToken` golden vectors, `status == 7` `sign_check` range retry, `status == 2` instant upload, and Aliyun OSS V1 signed multipart + callback completion must all pass deterministic mock-server tests.
4. **Bilibili BiliTV QR login, multi-chunk `upos` upload, & netcafe risk-control mapping (`plugins/bilibili`, Task 6):** Signed BiliTV `auth_code`/`poll`, chunked `upos` progress streaming, optional `ffmpeg` cover frame upload, `/x/vu/app/add` submission, and mapping `406`/`601` → `rate_limited` and `21540`/`21015` → `risk_control` must all pass deterministic mock-server tests.
5. **Mid-upload cancellation, per-plugin serialization, & closing the main window mid-upload (`plugins.rs`, `commands.rs`, `useAppStore.ts`, Tasks 2, 7, 8):** Cancelling an upload must send `{"action":"cancel"}\n`, force-kill the process tree after 2s grace, and leave the exported MP4 untouched; same-plugin actions serialize while cross-plugin uploads run concurrently; closing the main window with active uploads prompts before cancelling and wiping ephemeral secrets.

---

## File Structure

```text
PUBGAutoRec/
├── Cargo.toml                                        # [Modify] version 0.2.0-alpha.2; add plugin-sdk & 4 plugin workspace members
├── package.json                                      # [Modify] version 0.2.0-alpha.2; add `qrcode` + `@types/qrcode`
├── CHANGELOG.md                                      # [Modify] add [alpha0.2] (0.2.0-alpha.2) release section
├── docs/PLUGIN_PROTOCOL.md                           # [Create] Open Plugin Protocol v1 specification + Python/Node/Rust examples
├── crates/
│   ├── pubgautorec-core/
│   │   ├── Cargo.toml                                # [Modify] add `windows-sys` (target windows, Win32_System_JobObjects)
│   │   └── src/
│   │       ├── lib.rs                                # [Modify] bump APP_DISPLAY_VERSION/APP_SEMVER to alpha0.2; add AppError::Plugin; pub mod plugins
│   │       ├── config.rs                             # [Modify] add PluginsConfig + ResolvedPaths.plugins_dir (backwards-compatible #[serde(default)])
│   │       ├── library.rs                            # [Modify] add ExportMetaRecord + _export_meta.json atomic read/write (last 200 entries)
│   │       └── plugins.rs                            # [Create] PluginManifest, discovery, runtime resolver, template expansion, secret isolation, Job Object JSONL runner
│   └── pubgautorec-plugin-sdk/                       # [Create] shared Rust SDK for official & community Rust plugins
│       ├── Cargo.toml
│       └── src/lib.rs                                # Protocol v1 request/event types, env dir helpers, JSONL I/O & cancel watcher
├── plugins/
│   ├── webdav/                                       # [Create] Official WebDAV / OpenList streaming uploader
│   │   ├── Cargo.toml
│   │   ├── plugin.json
│   │   └── src/main.rs
│   ├── douyin-assist/                                # [Create] Official Douyin zero-risk semi-auto assistant
│   │   ├── Cargo.toml
│   │   ├── plugin.json
│   │   └── src/main.rs
│   ├── pan115/                                       # [Create] Official 115 QR + ec115 rapid + Aliyun OSS multipart uploader
│   │   ├── Cargo.toml
│   │   ├── plugin.json
│   │   └── src/{main.rs, ec115.rs, client.rs, oss.rs}
│   └── bilibili/                                     # [Create] Official Bilibili BiliTV QR + upos + /x/vu/app/add uploader
│       ├── Cargo.toml
│       ├── plugin.json
│       └── src/{main.rs, auth.rs, upos.rs, submit.rs}
├── src-tauri/
│   ├── tauri.conf.json                               # [Modify] version 0.2.0-alpha.2, title "PUBGAutoRec alpha0.2"
│   └── src/
│       ├── commands.rs                               # [Modify] UploadJobRegistry, PluginSessionManager, 8 plugin/upload IPC commands, _export_meta write in start_export
│       └── lib.rs                                    # [Modify] register new commands, startup temp sweep, CloseRequested upload guard, RunEvent::Exit secret cleanup
├── src/
│   ├── types/ipc.ts                                  # [Modify] PluginManifest, FieldSchema, PluginAuthState, UploadJobState, PluginQrEvent, PluginsConfig
│   ├── lib/ipc.ts                                    # [Modify] plugin/upload invoke wrappers + upload/qr/close-request event listeners
│   ├── store/useAppStore.ts                          # [Modify] plugins, pluginAuth, uploadJobs, activeUploadModalTarget, qrSession, closeConfirmOpen
│   ├── App.tsx                                       # [Modify] mount UploadModal, close-with-active-uploads confirm dialog, subscribe to plugin/upload events
│   └── components/
│       ├── TopBar.tsx                                # [Modify] add background upload progress pill clicking into UploadModal
│       ├── ExportProgressModal.tsx                   # [Modify] add "一键上传" CTA button in completed footer
│       ├── FoldersView.tsx                           # [Modify] add "上传" action button per exported MP4 row
│       ├── UploadModal.tsx                           # [Create] plugin picker, QR/form login, Schema dynamic form, progress/background/cancel, URL copy/open
│       └── SettingsModal.tsx                         # [Modify] add 5th tab "上传插件" (refresh, open plugins dir, bind/unbind, 下机即焚 toggle)
├── scripts/package-portable.ps1                      # [Modify] default Version alpha0.2; add -Variant plugins -> PUBGAutoRec-plugins-alpha0.2-win-x64.zip + SHA256SUMS
└── .github/workflows/build-windows.yml               # [Modify] default alpha0.2; test workspace + plugins; build/upload plugins ZIP alongside full/lite/obs
```

---

### Task 1: Version Bump (`alpha0.2`), Config/ExportMeta Extensions & `pubgautorec-plugin-sdk`

**Files:**
- Modify: `Cargo.toml`
- Modify: `package.json`
- Modify: `src-tauri/tauri.conf.json`
- Modify: `crates/pubgautorec-core/src/lib.rs`
- Modify: `crates/pubgautorec-core/src/config.rs`
- Modify: `crates/pubgautorec-core/src/library.rs`
- Create: `crates/pubgautorec-plugin-sdk/Cargo.toml`
- Create: `crates/pubgautorec-plugin-sdk/src/lib.rs`
- Test: `crates/pubgautorec-core/src/config.rs`, `crates/pubgautorec-core/src/library.rs`, `crates/pubgautorec-plugin-sdk/src/lib.rs`

**Interfaces:**
- Consumes: Existing `AppConfig`, `ResolvedPaths`, `AppError`, atomic write helper in `library.rs`.
- Produces:
  - `pubgautorec_core`: `APP_DISPLAY_VERSION = "alpha0.2"`, `APP_SEMVER = "0.2.0-alpha.2"`, `AppError::Plugin(String)`.
  - `pubgautorec_core::config`:
    - `pub struct PluginsConfig { pub ephemeral_auth_on_exit: bool, pub last_plugin_id: Option<String> }` (added as `#[serde(default)] pub plugins: PluginsConfig` on `AppConfig`)
    - `ResolvedPaths.plugins_dir: PathBuf` (`<app_root>/plugins`, created lazily or on open)
  - `pubgautorec_core::library`:
    - `pub struct ExportMetaRecord { pub file_name: String, pub map_name: Option<String>, pub kills: Option<u32>, pub rank: Option<u32>, pub label: String, pub created_at_ms: i64 }`
    - `pub fn record_export_meta(export_dir: &Path, entry: ExportMetaRecord) -> Result<(), AppError>` (atomic `_export_meta.json`, capped at newest 200 entries)
    - `pub fn find_export_meta(export_dir: &Path, file_name: &str) -> Option<ExportMetaRecord>`
  - `pubgautorec_plugin_sdk`:
    - `pub const PROTOCOL_API_VERSION: u32 = 1;`
    - `pub enum PluginRequest` (`AuthStatus`, `AuthLogin { auth_fields }`, `AuthLogout`, `Upload { file_path, file_size, match_meta, fields }`, `Cancel`) (`#[serde(tag = "action", rename_all = "snake_case")]`)
    - `pub enum PluginEvent` (`Qr { qr_content, hint, expires_in_sec }`, `QrStatus { status, message }`, `AuthResult { logged_in, account_name, message }`, `Progress { percent, uploaded_bytes, total_bytes, speed_bps, stage, message }`, `Done { url, message }`, `Error { code, message }`) (`#[serde(tag = "type", rename_all = "snake_case")]`)
    - `pub struct MatchMetaPayload { pub map_name: Option<String>, pub kills: Option<u32>, pub rank: Option<u32>, pub label: Option<String> }`
    - `pub struct PluginEnv { pub data_dir: PathBuf, pub secret_dir: PathBuf, pub ffmpeg_bin: Option<PathBuf> }`
    - `pub fn load_plugin_env() -> Result<PluginEnv, String>`
    - `pub fn emit_event(evt: &PluginEvent)` (flushes single-line JSON to stdout)
    - `pub fn read_initial_request() -> Result<PluginRequest, String>`
    - `pub fn spawn_cancel_listener() -> tokio_util::sync::CancellationToken` (watches remaining stdin lines for `{"action":"cancel"}`)

- [ ] **Step 1: Write failing tests for backwards-compatible `alpha0.1` `config.json`, `_export_meta.json` cap, and SDK JSONL serialization**

In `crates/pubgautorec-core/src/config.rs`:
```rust
#[test]
fn alpha01_config_without_plugins_field_deserializes_with_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    // Write minimal alpha0.1 config.json omitting "plugins"
    std::fs::write(tmp.path().join("config.json"), r#"{"schema_version":1,"obs_ws_port":44551}"#).unwrap();
    let loaded = load_or_init_config(tmp.path()).unwrap();
    assert!(!loaded.config.plugins.ephemeral_auth_on_exit);
    assert_eq!(loaded.config.plugins.last_plugin_id, None);
    assert_eq!(loaded.paths.plugins_dir, tmp.path().join("plugins"));
}
```
In `crates/pubgautorec-core/src/library.rs`:
- `export_meta_roundtrips_and_caps_at_200_entries`: write 205 entries, assert `find_export_meta` finds entry 205 (with `map_name`, `kills`, `rank`) and evicts entry 1.
In `crates/pubgautorec-plugin-sdk/src/lib.rs`:
- `protocol_request_and_event_jsonl_roundtrip`: assert `PluginRequest::Upload`, `PluginEvent::Qr`, `PluginEvent::Progress`, `PluginEvent::Error` serialize as single-line JSON without embedded newlines and match Spec §6.3 tags verbatim.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core config::tests && cargo test -p pubgautorec-core library::tests`
Expected: FAIL (missing `plugins` field / `record_export_meta` / SDK crate).

- [ ] **Step 3: Bump versions to `alpha0.2` (`0.2.0-alpha.2`) and implement config, export meta, and `pubgautorec-plugin-sdk`**

Update `Cargo.toml` (`version = "0.2.0-alpha.2"`, add `"crates/pubgautorec-plugin-sdk"` to `members`), `package.json`, `src-tauri/tauri.conf.json` (`"version": "0.2.0-alpha.2"`, title `"PUBGAutoRec alpha0.2"`), and `crates/pubgautorec-core/src/lib.rs`. Implement `PluginsConfig`, `ResolvedPaths.plugins_dir`, `_export_meta.json` atomic store, and `crates/pubgautorec-plugin-sdk`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core -p pubgautorec-plugin-sdk`
Expected: PASS (all existing `alpha0.1` tests + new tests pass).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml package.json src-tauri/tauri.conf.json crates/pubgautorec-core crates/pubgautorec-plugin-sdk
git commit -m "feat(alpha0.2): bump version, add PluginsConfig, export metadata sidecar, and plugin SDK"
```

---

### Task 2: Host Plugin Engine (`crates/pubgautorec-core/src/plugins.rs`)

**Files:**
- Create: `crates/pubgautorec-core/src/plugins.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod plugins;`)
- Modify: `crates/pubgautorec-core/Cargo.toml` (add `[target.'cfg(windows)'.dependencies] windows-sys = { version = "0.59", features = ["Win32_Foundation", "Win32_System_JobObjects", "Win32_System_Threading"] }`)
- Test: `crates/pubgautorec-core/src/plugins.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `AppError` (`lib.rs`), `PluginsConfig` (`config.rs`), `ExportMetaRecord` (`library.rs`), `PluginRequest`, `PluginEvent`, `MatchMetaPayload`, `PROTOCOL_API_VERSION` (`pubgautorec_plugin_sdk`).
- Produces (`pubgautorec_core::plugins`):
  - `pub enum PluginRuntime { Native, Python, Node }` (`#[serde(rename_all = "snake_case")]`)
  - `pub enum PluginCategory { CloudDrive, Social, Assistant }` (`#[serde(rename_all = "snake_case")]`)
  - `pub enum AuthMode { None, Form, Qr, QrOrCookie }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct FieldOption { pub value: String, pub label: String }`
  - `pub struct FieldSchema { pub key: String, pub label: String, #[serde(rename = "type")] pub field_type: String, pub required: bool, pub default: Option<serde_json::Value>, pub default_template: Option<String>, pub placeholder: Option<String>, pub options: Vec<FieldOption> }`
  - `pub struct PluginManifest` (exact Spec §6.1 schema)
  - `pub struct DiscoveredPlugin { pub manifest: PluginManifest, pub dir: PathBuf, pub entry_path: PathBuf }`
  - `pub struct PluginDiscoveryResult { pub plugins: Vec<DiscoveredPlugin>, pub warnings: Vec<String> }`
  - `pub struct SecretDirManager` (creates per-run `%TEMP%/PUBGAutoRec-session-<uuid>` when ephemeral mode enabled; resolves `secret_dir_for(plugin_id, ephemeral)`; `cleanup_ephemeral_session()`; `sweep_stale_sessions(temp_root, plugins_dir, ephemeral_enabled)`)
  - `pub fn discover_plugins(plugins_dir: &Path) -> PluginDiscoveryResult`
  - `pub fn render_template(template: &str, meta: Option<&ExportMetaRecord>, file_name: &str) -> String`
  - `pub struct PluginHost { ... }` (holds `Arc<SecretDirManager>`, per-plugin `Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>`, `ffmpeg_bin: Option<PathBuf>`):
    - `pub async fn run_action<F>(&self, plugin: &DiscoveredPlugin, request: PluginRequest, ephemeral: bool, timeout: Option<Duration>, cancel: CancellationToken, on_event: F) -> Result<PluginEvent, AppError> where F: Fn(PluginEvent) + Send + Sync`

- [ ] **Step 1: Write failing host engine tests (covering Review Focus #1, #2, #5)**

In `crates/pubgautorec-core/src/plugins.rs`, write tests:
```rust
#[test]
fn rejects_path_traversal_and_unsupported_api_version() {
    // Plugin A: entry.unix/windows = "../../bin/sh" -> rejected with warning, not in plugins list.
    // Plugin B: api_version = 2 -> rejected with warning.
    // Plugin C: valid native entry inside plugin dir -> loaded cleanly.
}

#[test]
fn ephemeral_secret_dir_never_writes_under_plugins_and_sweeps_stale_temp_dirs() {
    // Create fake stale dir "<temp>/PUBGAutoRec-session-old-crash/pan115/credential.json"
    // and "<plugins>/webdav/data/settings.json" + "<plugins>/webdav/data/secrets/cred.json".
    // Run sweep_stale_sessions(&temp, &plugins, true):
    // assert stale temp dir deleted, secrets/ deleted, BUT settings.json PRESERVED!
    // Assert secret_dir_for("pan115", true) starts with temp_root and NOT plugins_dir!
    // Run cleanup_ephemeral_session() -> assert current session temp dir deleted!
}

#[test]
fn renders_upload_field_templates_with_and_without_match_meta() {
    // "{{map}} {{kills}}杀 #{{rank}} - {{filename}}" with Erangel/4/Some(3) -> "Erangel 4杀 #3 - clip.mp4".
    // With meta = None -> falls back cleanly without leaving raw "{{...}}" braces.
}

#[tokio::test]
async fn subprocess_runner_handles_progress_garbage_stdout_cancel_and_serialization() {
    // Spawn tiny cross-platform test script (sh/python or compiled test helper) that:
    // (a) emits non-JSON noise line + valid Progress + Done -> host ignores noise, forwards Progress, returns Done.
    // (b) sleeps waiting for cancel -> cancelling CancellationToken sends {"action":"cancel"}\n and exits cleanly (or kills after grace) returning AppError::Cancelled.
    // (c) two concurrent calls on same plugin_id execute sequentially without overlapping timestamps.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core plugins::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `crates/pubgautorec-core/src/plugins.rs`**

Implement:
- `validate_entry_path(plugin_dir, rel)`: reject `Component::ParentDir`, `Component::RootDir`, `Component::Prefix`, canonicalize both and assert `canon_entry.starts_with(&canon_dir)`.
- `build_command(plugin)`: for `Native`, execute `entry_path`; for `Python`, find `python3`/`python` (or `py -3` on Windows) and pass `entry_path`; for `Node`, run `node` with `entry_path`. Set `current_dir(&plugin.dir)` and inject `PUBGAUTOREC_API_VERSION=1`, `PUBGAUTOREC_PLUGIN_DATA_DIR`, `PUBGAUTOREC_PLUGIN_SECRET_DIR`, and `PUBGAUTOREC_FFMPEG_BIN`.
- Windows `#[cfg(windows)]` `JobObjectGuard`: calls `CreateJobObjectW` + `SetInformationJobObject` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + `AssignProcessToJobObject(job, child.raw_handle())`; dropping guard terminates entire child tree cleanly.
- `run_action`: acquire per-plugin `Arc<tokio::sync::Mutex<()>>`, spawn child with piped stdin/stdout/stderr, write request JSON line, stream stdout lines with `tokio::select!` against `cancel.cancelled()` and optional timeout (on cancel, write `{"action":"cancel"}\n`, wait up to 2s, then kill & drop `JobObjectGuard`), log stderr lines via `tracing::warn!`, skip unparseable stdout lines with warning rather than crashing, and return terminal `AuthResult` / `Done` / `AppError::Plugin`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core plugins::tests`
Expected: PASS (all 4 tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core
git commit -m "feat(alpha0.2): implement language-agnostic JSONL plugin host and ephemeral secret isolation"
```

---

### Task 3: Official Plugin #1 — `plugins/webdav` (Universal WebDAV / OpenList Uploader)

**Files:**
- Create: `plugins/webdav/Cargo.toml`
- Create: `plugins/webdav/plugin.json`
- Create: `plugins/webdav/src/main.rs`
- Modify: `Cargo.toml` (add `"plugins/webdav"` to workspace `members`)
- Test: `plugins/webdav/src/main.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `pubgautorec_plugin_sdk` (`PluginRequest`, `PluginEvent`, `PluginEnv`).
- Produces:
  - `plugins/webdav/plugin.json` (`id: "webdav"`, `category: "cloud_drive"`, `auth.mode: "form"`, `login_fields`: `base_url`, `username`, `password`, `default_remote_dir`; `upload_fields`: `remote_dir`, `remote_name`).
  - Single binary `webdav-uploader(.exe)` storing non-secret `settings.json` (`base_url`, `username`, `default_remote_dir`) in `PUBGAUTOREC_PLUGIN_DATA_DIR` and `credential.json` (`password`) in `PUBGAUTOREC_PLUGIN_SECRET_DIR`.

- [ ] **Step 1: Write failing WebDAV plugin tests against a local `tokio` mock HTTP server**

In `plugins/webdav/src/main.rs`, write tests:
- `auth_login_saves_settings_and_secret_in_separate_dirs`: mock server responds `207 Multi-Status` to `PROPFIND`; assert `data_dir/settings.json` contains `base_url` (and NOT `password`), `secret_dir/credential.json` contains `password`, and `auth_status` returns `logged_in: true`.
- `upload_creates_nested_dirs_and_streams_put_with_progress`: mock server expects `MKCOL /PUBGAutoRec`, `MKCOL /PUBGAutoRec/Erangel`, then `PUT /PUBGAutoRec/Erangel/clip.mp4`; assert byte content matches, `Progress` events emitted monotonically up to 100%, and `Done` returns final remote URL.
- `upload_cancellation_aborts_cleanly_without_touching_source_file`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p webdav-uploader`
Expected: FAIL.

- [ ] **Step 3: Implement `plugins/webdav`**

Use `reqwest` (`rustls-tls`, `stream`) + `tokio_util::io::ReaderStream` wrapped in a progress-counting stream throttling `PluginEvent::Progress` every ≥ 256 KB or 250ms; normalize slashes and URL-encode path segments; ignore `405`/`301` on `MKCOL`. Write `plugins/webdav/plugin.json`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p webdav-uploader`
Expected: PASS (3 passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml plugins/webdav
git commit -m "feat(alpha0.2): add official WebDAV/OpenList streaming uploader plugin"
```

---

### Task 4: Official Plugin #4 — `plugins/douyin-assist` (Zero-Risk Semi-Auto Douyin Assistant)

**Files:**
- Create: `plugins/douyin-assist/Cargo.toml`
- Create: `plugins/douyin-assist/plugin.json`
- Create: `plugins/douyin-assist/src/main.rs`
- Modify: `Cargo.toml` (add `"plugins/douyin-assist"` to workspace `members`)
- Test: `plugins/douyin-assist/src/main.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `pubgautorec_plugin_sdk`.
- Produces:
  - `plugins/douyin-assist/plugin.json` (`id: "douyin-assist"`, `category: "assistant"`, `auth.mode: "none"`, `upload_fields`: `title` with `default_template: "{{map}} {{kills}}杀实战/下饭时刻"`, `hashtags` with default `"#PUBG #绝地求生 #下饭操作 #吃鸡"`, `open_browser` checkbox default `true`, `reveal_file` checkbox default `true`).
  - Binary `douyin-assist(.exe)` exposing testable `trait AssistPlatform { fn copy_clipboard(&self, text: &str) -> Result<(), String>; fn open_url(&self, url: &str) -> Result<(), String>; fn reveal_file(&self, path: &Path) -> Result<(), String>; }`.

- [ ] **Step 1: Write failing unit tests for caption formatting & platform action dispatch**

Test `build_caption("Erangel 4杀", "#PUBG 吃鸡")` normalizes `#` prefixes cleanly, and test `handle_upload` with `MockPlatform` verifies clipboard received full caption, browser opened `https://creator.douyin.com/creator-micro/content/upload`, explorer revealed `file_path`, and `PluginEvent::Done` emitted.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p douyin-assist`
Expected: FAIL.

- [ ] **Step 3: Implement `plugins/douyin-assist`**

Implement Windows `RealPlatform` (`clip.exe` / PowerShell `Set-Clipboard` with UTF-8 pipe, `cmd /C start "" <url>`, `explorer.exe /select,<path>`) and Unix fallback, plus `plugin.json`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p douyin-assist`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml plugins/douyin-assist
git commit -m "feat(alpha0.2): add zero-risk Douyin semi-auto publishing assistant plugin"
```

---

### Task 5: Official Plugin #2 — `plugins/pan115` (115 Netdisk QR + `ec115` Rapid + Aliyun OSS Multipart)

**Files:**
- Create: `plugins/pan115/Cargo.toml`
- Create: `plugins/pan115/plugin.json`
- Create: `plugins/pan115/src/ec115.rs`
- Create: `plugins/pan115/src/oss.rs`
- Create: `plugins/pan115/src/client.rs`
- Create: `plugins/pan115/src/main.rs`
- Modify: `Cargo.toml` (add `"plugins/pan115"` to workspace `members`)
- Test: `plugins/pan115/src/{ec115.rs, oss.rs, client.rs}` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `pubgautorec_plugin_sdk`.
- Produces:
  - `plugins/pan115/plugin.json` matching Spec §6.1 verbatim (`id: "pan115"`, `auth.mode: "qr_or_cookie"`, `login_app` select defaulting to `alipaymini`, optional `cookie_override`, `target_cid`, optional `subfolder_name`, `remote_name`).
  - `ec115::EcdhCipher`: P-224 ECDH against 115's 56-byte server pubkey (`SheltonZhu/115driver` reference), `encode_token(ts_sec)`, `encrypt(&[u8])`, `decrypt(&[u8])` (AES-128-CBC + PKCS7 + LZ4 decompress).
  - `client::Pan115Client`: configurable `Endpoints` struct (defaulting to real `*.115.com` URLs, overridable to local mock URLs in tests), implementing `qr_start`, `qr_poll`, `qr_login_with_app`, `verify_cookie`, `upload_info` (`POST` with `GET` fallback on 405), `ensure_subfolder`, `init_upload` (`GenerateSignature`, `GenerateToken`, `status == 7` `sign_check` range SHA1 retry, `status == 2` rapid hit), `get_oss_token`.
  - `oss::upload_multipart`: Aliyun OSS V1 HMAC-SHA1 signed Initiate / UploadPart (10 MB chunks with progress callback & `CancellationToken`) / CompleteMultipartUpload (sending `x-oss-callback` & `x-oss-callback-var`).

- [ ] **Step 1: Write failing tests for `ec115`, signatures, `status==7` retry, rapid upload, and OSS multipart (Review Focus #3)**

Write unit tests:
1. `ec115::tests::token_framing_and_encrypt_decrypt_roundtrip`: verify 48-byte `k_ec` base64 length, CRC32 checksum with `crc_salt = "^j>WD3Kr?J2gLFjD4W2y@"`, and AES+XOR+LZ4 encrypt/decrypt roundtrip.
2. `client::tests::signature_and_token_match_115driver_golden_vectors`: assert `generate_signature(user_id, userkey, file_sha1, "U_1_0")` and `generate_token(...)` match exact `115driver` reference outputs.
3. `client::tests::qr_login_emits_qr_and_saves_cookie_only_in_secret_dir`: mock `qrcodeapi`/`passportapi` returning `status 0 -> 1 -> 2` and `UID/CID/SEID/KID`; verify `Qr` + `QrStatus` + `AuthResult` events and `secret_dir/credential.json` written.
4. `client::tests::init_upload_handles_status_7_range_sha1_then_status_2_rapid_hit`: mock `initupload.php` returns encrypted `status=7, sign_check="0-1023"` on call 1, validates `sign_val` uppercase SHA1 on call 2, and returns `status=2` (instant upload).
5. `client::tests::non_rapid_upload_streams_aliyun_oss_multipart_with_callback`: mock `initupload.php` returns `status=1` with bucket/object/callback, mock `gettoken.php` returns STS keys, mock OSS server verifies `Authorization: OSS ...`, `x-oss-security-token`, part ETag XML, and `x-oss-callback` headers.
6. Add `#[ignore]` live smoke test `live_pan115_cookie_check` reading `PAN115_TEST_COOKIE` env var for manual pre-release verification.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pan115-uploader`
Expected: FAIL.

- [ ] **Step 3: Implement `ec115.rs`, `oss.rs`, `client.rs`, `main.rs`, and `plugin.json`**

Use pure-Rust crates (`p224`, `aes`, `cbc`, `lz4_flex`, `crc32fast`, `sha1`, `md-5`, `hmac`, `base64`, `reqwest` with `rustls-tls`, `quick-xml` or clean XML builder for OSS CompleteMultipartUpload). Persist non-secret `target_cid`/`subfolder_name` defaults in `data_dir/settings.json` and Cookie credentials strictly in `secret_dir/credential.json`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pan115-uploader`
Expected: PASS (5 unit tests pass; 1 ignored live smoke test).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml plugins/pan115
git commit -m "feat(alpha0.2): add official 115 Netdisk QR, ec115 rapid, and OSS multipart plugin"
```

---

### Task 6: Official Plugin #3 — `plugins/bilibili` (BiliTV QR + `upos` + App Submit)

**Files:**
- Create: `plugins/bilibili/Cargo.toml`
- Create: `plugins/bilibili/plugin.json`
- Create: `plugins/bilibili/src/auth.rs`
- Create: `plugins/bilibili/src/upos.rs`
- Create: `plugins/bilibili/src/submit.rs`
- Create: `plugins/bilibili/src/main.rs`
- Modify: `Cargo.toml` (add `"plugins/bilibili"` to workspace `members`)
- Test: `plugins/bilibili/src/{auth.rs, upos.rs, submit.rs}` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `pubgautorec_plugin_sdk` (including `PluginEnv.ffmpeg_bin` for optional auto-cover extraction).
- Produces:
  - `plugins/bilibili/plugin.json` (`id: "bilibili"`, `category: "social"`, `auth.mode: "qr"`, `upload_fields`: `title` with `default_template: "PUBG {{map}} {{kills}}杀下饭/高光实录"`, `tid` select `171` 电子竞技 / `65` 网络游戏 / `17` 单机游戏, `tag` default `"PUBG,绝地求生,下饭操作"`, `desc`, `upcdn` select `auto/bda2/qn/ws`, `auto_cover` checkbox default `true`, `submit_api` select `app` / `web` default `"app"`).
  - Signed BiliTV MD5 payload signer (`appkey = "4409e2ce8ffd12b8"`, `appsec = "59b43e04ad6965f34319062b478f83dd"`), `BiliEndpoints` (injectable for mock tests), `upos` 2-concurrent chunk uploader, optional `ffmpeg` cover frame uploader, and `/x/vu/app/add` (default) + `/x/vu/web/add/v3` (optional fallback) submitter.

- [ ] **Step 1: Write failing Bilibili plugin tests (covering Review Focus #4)**

Write unit tests against local `tokio` mock HTTP server:
1. `auth::tests::bilitv_sign_and_qr_poll_persists_access_token_and_cookies`: verifies sorted query MD5 signature, QR `auth_code` generation, `poll` returning `86039` (waiting) → `0` (success with `access_token` + `cookie_info`), and credential persistence strictly in `secret_dir/credential.json`.
2. `upos::tests::multi_chunk_upload_reports_progress_and_completes`: verifies `preupload` → `POST ?uploads` → chunk `PUT` with `X-Upos-Auth` → `POST` merge returning filename, emitting monotonic `Progress` events.
3. `submit::tests::submits_via_app_add_and_maps_rate_limit_and_risk_control_codes`: verifies `code: 0` returns `https://www.bilibili.com/video/BV1xx411c7mD`; `code: 406`/`601` maps to `Error { code: "rate_limited" }`; `code: 21540`/`21015` maps to `Error { code: "risk_control" }`.
4. Add `#[ignore]` live smoke test `live_bilibili_nav_check` reading `BILI_TEST_CRED_PATH` for manual pre-release check.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p bilibili-uploader`
Expected: FAIL.

- [ ] **Step 3: Implement `auth.rs`, `upos.rs`, `submit.rs`, `main.rs`, and `plugin.json`**

Use `cookie_info` (`SESSDATA`/`bili_jct`/`DedeUserID`) from the BiliTV login response for `preupload` and `cover/up`, and `access_token` + BiliTV MD5 signing for default `/x/vu/app/add` submission (falling back to cookie + `csrf` when user chooses `submit_api: "web"`). Ensure `auto_cover` gracefully skips cover upload (with a warning message, never failing the video upload) if `PUBGAUTOREC_FFMPEG_BIN` is absent or frame extraction fails.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p bilibili-uploader`
Expected: PASS (3 unit tests pass; 1 ignored live test).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml plugins/bilibili
git commit -m "feat(alpha0.2): add official Bilibili BiliTV QR, upos chunk, and app-submit plugin"
```

---

### Task 7: Tauri v2 IPC Commands, Upload Registry, Export Metadata Hook & Window Close Guard

**Files:**
- Modify: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/commands.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `plugins::*`, `library::record_export_meta`, `library::find_export_meta`, `config::PluginsConfig` (`pubgautorec_core`).
- Produces (Tauri IPC commands & events):
  - New event constants: `EVENT_UPLOAD_PROGRESS = "upload-progress"`, `EVENT_UPLOAD_FINISHED = "upload-finished"`, `EVENT_PLUGIN_QR = "plugin-qr"`, `EVENT_CLOSE_CONFIRM_NEEDED = "close-confirm-needed"`.
  - Structs:
    - `pub struct UploadRequest { pub plugin_id: String, pub file_path: String, pub fields: serde_json::Value }`
    - `pub struct UploadStarted { pub job_id: String, pub plugin_id: String, pub file_path: String }`
    - `pub struct UploadProgressPayload { pub job_id: String, pub plugin_id: String, pub percent: f32, pub uploaded_bytes: u64, pub total_bytes: u64, pub speed_bps: u64, pub stage: String, pub message: Option<String> }`
    - `pub struct UploadFinishedPayload { pub job_id: String, pub plugin_id: String, pub success: bool, pub cancelled: bool, pub url: Option<String>, pub error_code: Option<String>, pub message: Option<String> }`
    - `pub struct PluginQrPayload { pub session_id: String, pub plugin_id: String, pub event_type: String, pub qr_content: Option<String>, pub status: Option<String>, pub hint: Option<String>, pub expires_in_sec: Option<u32>, pub message: Option<String> }`
    - `pub struct PluginAuthResultPayload { pub plugin_id: String, pub logged_in: bool, pub account_name: Option<String>, pub message: Option<String> }`
  - Commands:
    - `list_plugins() -> PluginDiscoveryResult`
    - `plugin_auth_status(plugin_id: String) -> PluginAuthResultPayload`
    - `plugin_auth_login(plugin_id: String, auth_fields: serde_json::Value) -> PluginAuthResultPayload` (streams `EVENT_PLUGIN_QR` events while polling; cancellable via `cancel_plugin_auth(plugin_id)`)
    - `cancel_plugin_auth(plugin_id: String) -> ()`
    - `plugin_auth_logout(plugin_id: String) -> PluginAuthResultPayload`
    - `start_upload(req: UploadRequest) -> UploadStarted`
    - `cancel_upload(job_id: String) -> ()`
    - `get_export_meta(file_path: String) -> Option<ExportMetaRecord>`
    - `confirm_exit_cancel_uploads() -> ()` (cancels active uploads, waits up to 2s, cleans ephemeral secrets, exits app)
  - Update `open_folder`: support `kind == "plugins"` (creates `<app_root>/plugins` if missing and opens in Explorer).
  - Update `save_app_config`: when `plugins.ephemeral_auth_on_exit` transitions from `false` → `true` mid-session, immediately wipe any persisted `<app_root>/plugins/*/data/secrets` directories.
  - Update `start_export`: on export success, write `ExportMetaRecord` via `library::record_export_meta` using the source match's `map_name`/`kills`/`rank` when all segments belong to one match (or `label` for cross-match montages).

- [ ] **Step 1: Add unit tests for `UploadJobRegistry` & close-guard state helper**

In `src-tauri/src/commands.rs` (or `crates/pubgautorec-core/src/plugins.rs` if tested without WebKit on Linux), verify `UploadJobRegistry::active_count()`, `cancel_all()`, and `ExportMetaRecord` derivation from single-match vs. multi-match `ExportRequest`.

- [ ] **Step 2: Implement IPC commands in `commands.rs` and lifecycle hooks in `lib.rs`**

In `src-tauri/src/lib.rs`:
1. On startup: run `SecretDirManager::sweep_stale_sessions` before spawning background tasks; store `Arc<PluginHost>` and `Arc<UploadJobRegistry>` in `AppState`.
2. Register all new commands in `tauri::generate_handler![...]`.
3. Add `.on_window_event`: on `WindowEvent::CloseRequested { api, .. }`, if `upload_jobs.active_count() > 0 && !force_exiting`, call `api.prevent_close()` and emit `EVENT_CLOSE_CONFIRM_NEEDED`; otherwise proceed.
4. Change `.run(...)` to `.build(...)?.run(|app_handle, event| { if let tauri::RunEvent::Exit = event { /* cancel_all + synchronous cleanup_ephemeral_session() */ } })`.

- [ ] **Step 3: Verify Rust core & plugin workspace tests**

Run: `cargo test --workspace --exclude pubgautorec` (and `cargo check --manifest-path src-tauri/Cargo.toml` on Windows or Linux with `libwebkit2gtk-4.1-dev`).
Expected: PASS (all core, SDK, and 4 plugin test suites pass with 0 errors).

- [ ] **Step 4: Commit**

```bash
git add src-tauri crates/pubgautorec-core
git commit -m "feat(alpha0.2): wire plugin/upload Tauri IPC, export meta hook, and close-window guard"
```

---

### Task 8: Frontend Types, IPC Bridge, Store & Close-Confirmation Integration

**Files:**
- Modify: `package.json` (`qrcode`, `@types/qrcode`)
- Modify: `src/types/ipc.ts`
- Modify: `src/lib/ipc.ts`
- Modify: `src/store/useAppStore.ts`
- Modify: `src/App.tsx`
- Test: `src/store/__tests__/useAppStore.test.ts`

**Interfaces:**
- Consumes: Tauri IPC commands & events from Task 7.
- Produces (`src/types/ipc.ts` & `useAppStore`):
  - Types: update `OpenFolderKind = 'clips' | 'exports' | 'cache' | 'plugins' | 'reveal_file'`, add `PluginsConfig` to `AppConfig`, add `plugins_dir: string` to `ResolvedPaths`, plus `PluginManifest`, `FieldSchema`, `PluginDiscoveryResult`, `PluginAuthResult`, `ExportMetaRecord`, `UploadRequest`, `UploadStarted`, `UploadJobState`, `PluginQrEvent`.
  - Store state: `plugins: PluginManifest[]`, `pluginWarnings: string[]`, `pluginAuth: Record<string, PluginAuthResult>`, `uploadJobs: Record<string, UploadJobState>`, `uploadModalOpen: boolean`, `uploadTargetPath: string | null`, `uploadTargetMeta: ExportMetaRecord | null`, `activeQr: PluginQrEvent | null`, `closeConfirmOpen: boolean`.
  - Actions: `refreshPlugins()`, `checkPluginAuth(pluginId)`, `loginPlugin(pluginId, authFields)`, `cancelPluginLogin(pluginId)`, `logoutPlugin(pluginId)`, `openUploadModal(filePath)`, `closeUploadModal()`, `startUpload(req)`, `cancelUpload(jobId)`, `handleUploadProgress(evt)`, `handleUploadFinished(evt)`, `handlePluginQr(evt)`, `confirmForceExit()`.

- [ ] **Step 1: Install `qrcode` dependency & write failing store tests (Review Focus #5)**

Run `pnpm add qrcode && pnpm add -D @types/qrcode`.
In `src/store/__tests__/useAppStore.test.ts`, add tests:
- `background_upload_tracks_multiple_jobs_independently_and_survives_modal_close`
- `close_confirm_needed_event_sets_closeConfirmOpen_and_confirmForceExit_invokes_backend`

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts`
Expected: FAIL.

- [ ] **Step 3: Implement TypeScript types, IPC wrappers/subscriptions, store actions, and close-confirm modal in `App.tsx`**

Ensure `bootstrap()` calls `refreshPlugins()` silently (zero errors if `./plugins` is empty) and `App.tsx` subscribes to `upload-progress`, `upload-finished`, `plugin-qr`, and `close-confirm-needed`, rendering a concise dark-amber close confirmation modal when `closeConfirmOpen == true`.

- [ ] **Step 4: Run tests & typecheck**

Run: `pnpm test && pnpm exec tsc --noEmit`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add package.json pnpm-lock.yaml src/types/ipc.ts src/lib/ipc.ts src/store src/App.tsx
git commit -m "feat(alpha0.2): add frontend plugin/upload types, IPC bridge, and background upload store"
```

---

### Task 9: `UploadModal`, `TopBar` Background Pill, `ExportProgressModal` & `FoldersView` Upload Hooks

**Files:**
- Create: `src/components/UploadModal.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/ExportProgressModal.tsx`
- Modify: `src/components/FoldersView.tsx`
- Modify: `src/App.tsx` (mount `<UploadModal />`)
- Test: `src/components/__tests__/UploadFlow.test.tsx`

**Interfaces:**
- Consumes: `useAppStore` plugin/upload state & actions, `qrcode` (`QRCode.toDataURL`).
- Produces: Complete end-to-end upload UI matching V3 `#0F1116` / `#181B23` / `#F5A623` aesthetic.

- [ ] **Step 1: Write failing UI tests for UploadModal & background pill**

In `src/components/__tests__/UploadFlow.test.tsx`, test:
- Empty plugins state shows guidance + clickable「打开插件目录」calling `openFolder('plugins')`.
- Selecting `pan115` when logged out renders `login_fields` (`alipaymini` select + optional Cookie input) and clicking「扫码绑定」renders `<img alt="登录二维码" />` upon receiving `activeQr`.
- Selecting logged-in `bilibili` renders Schema `upload_fields` with `{{map}}`/`{{kills}}` pre-filled from `uploadTargetMeta`, submitting calls `startUpload`, and clicking「后台运行」closes modal while `TopBar` renders the active upload progress pill.
- Clicking「一键上传」in `ExportProgressModal` (completed state) and「上传」in `FoldersView` both open `UploadModal` targeting that MP4 path.

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/components/__tests__/UploadFlow.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `UploadModal.tsx` and update `TopBar.tsx`, `ExportProgressModal.tsx`, `FoldersView.tsx`, `App.tsx`**

- `UploadModal`: Left/top plugin pills (category badge + green/gray auth dot); auth card (QR canvas/dataURL + status text + cancel button OR form fields); dynamic Schema form renderer supporting `text`/`password`/`textarea`/`select`/`number`/`checkbox`/`tags`; active upload view (stage label, progress bar, `MB/s` speed,「后台运行」,「取消上传」); completed view (URL display +「复制链接」+「打开链接」).
- `TopBar`: When any upload job is `running` (or recently `completed`/`error` and unread), render a compact amber/green pill (e.g. `上传中 42%` / `上传完成`) clicking to reopen `UploadModal`.

- [ ] **Step 4: Run tests & typecheck**

Run: `pnpm test && pnpm exec tsc --noEmit`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/components src/App.tsx
git commit -m "feat(alpha0.2): add UploadModal, TopBar upload pill, and export/folder upload buttons"
```

---

### Task 10: `SettingsModal` 5th Tab「上传插件」

**Files:**
- Modify: `src/components/SettingsModal.tsx`
- Test: `src/components/__tests__/SettingsAndMontage.test.tsx`

**Interfaces:**
- Consumes: `useAppStore` (`plugins`, `pluginAuth`, `refreshPlugins`, `loginPlugin`, `logoutPlugin`, `openFolder`), `AppConfig.plugins`.
- Produces: 5th tab (`id: 'plugins'`, label `'上传插件'`) inside `SettingsModal`.

- [ ] **Step 1: Write failing Settings plugin tab test**

In `src/components/__tests__/SettingsAndMontage.test.tsx`, add test:
- Opening Settings → switching to「上传插件」tab displays discovered plugins, lets user toggle「退出软件时自动清空所有插件登录凭证（下机即焚）」, and clicking Save sends `config.plugins.ephemeral_auth_on_exit === true` to `save_app_config`.

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/components/__tests__/SettingsAndMontage.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement the「上传插件」tab in `SettingsModal.tsx`**

Include: top action bar（「刷新插件列表」、「打开 `./plugins/` 目录」）、installed plugin cards (name, version, category, auth status,「绑定/重登」/「解绑」buttons, warning list for invalid manifests), and the prominent netcafe safety toggle `ephemeral_auth_on_exit` with clear description ("开启后，插件登录凭证仅保存在系统临时目录，永不写入 U 盘，关闭软件时自动清空").

- [ ] **Step 4: Run full frontend tests & production build**

Run: `pnpm test && pnpm exec tsc --noEmit && pnpm build`
Expected: PASS (0 errors).

- [ ] **Step 5: Commit**

```bash
git add src/components/SettingsModal.tsx src/components/__tests__/SettingsAndMontage.test.tsx
git commit -m "feat(alpha0.2): add Upload Plugins tab and ephemeral netcafe toggle to SettingsModal"
```

---

### Task 11: Developer Protocol Docs (`PLUGIN_PROTOCOL.md`), Portable Plugins Packager, CI & Changelog

**Files:**
- Create: `docs/PLUGIN_PROTOCOL.md`
- Modify: `scripts/package-portable.ps1`
- Modify: `.github/workflows/build-windows.yml`
- Modify: `CHANGELOG.md`
- Modify: `README.md`

**Interfaces:**
- Consumes: Release binaries `target/release/{webdav-uploader,pan115-uploader,bilibili-uploader,douyin-assist}.exe` + `plugins/*/plugin.json`.
- Produces:
  - `PUBGAutoRec-plugins-alpha0.2-win-x64.zip` (≤ 25 MB, top-level `plugins/<id>/` merging cleanly when extracted alongside `PUBGAutoRec.exe`, included in `SHA256SUMS.txt` and GitHub Releases).
  - Complete external developer documentation (`docs/PLUGIN_PROTOCOL.md`) with copy-pasteable 30-line Python (`runtime: "python"`) and Rust SDK starter examples.

- [ ] **Step 1: Write `docs/PLUGIN_PROTOCOL.md`**

Document Protocol v1 manifest schema, `runtime: native | python | node` rules, `PUBGAUTOREC_PLUGIN_DATA_DIR` vs `PUBGAUTOREC_PLUGIN_SECRET_DIR` security rules, all 4 stdin actions & 6 stdout event types, template variables, error codes, and a working minimal Python + Rust example plugin.

- [ ] **Step 2: Extend `scripts/package-portable.ps1` and `.github/workflows/build-windows.yml`**

In `scripts/package-portable.ps1`:
- Update default `$Version = "alpha0.2"`, add `$MaxPluginsZipSizeMB = 25`, expand `[ValidateSet("all", "full", "lite", "obs", "plugins")]`.
- When `$BuildPlugins` (`-Variant all` or `-Variant plugins`): verify all 4 plugin release `.exe`s + `plugin.json` exist, assemble `plugins/{webdav,pan115,bilibili,douyin-assist}/`, zip into **`PUBGAutoRec-plugins-$Version-win-x64.zip`**, assert ≤ 25 MB, and append SHA-256 to `SHA256SUMS.txt`.
- Also ensure `full` and `lite` create an empty `plugins/` directory (without bundling plugin binaries, keeping main packages zero-bloat).
In `.github/workflows/build-windows.yml`:
- Update fallback `RELEASE_VERSION` to `alpha0.2`;
- In Ubuntu `test` job: run `cargo test --workspace --exclude pubgautorec` + `pnpm test && pnpm exec tsc --noEmit && pnpm build`;
- In Windows `build-windows-portable` job: build all 4 plugin release binaries (`cargo build --release -p webdav-uploader -p pan115-uploader -p bilibili-uploader -p douyin-assist`), build Tauri app, run `package-portable.ps1 -Version "$env:RELEASE_VERSION" -Variant all`, and upload `PUBGAutoRec-plugins-*-win-x64.zip` in both workflow artifacts and GitHub Releases.

- [ ] **Step 3: Update `CHANGELOG.md` and `README.md` for `alpha0.2`**

Add `## [alpha0.2] (0.2.0-alpha.2) - 2026-12-28` section to `CHANGELOG.md` and document plugin installation & `docs/PLUGIN_PROTOCOL.md` link in `README.md`.

- [ ] **Step 4: Run full local verification suite**

Run:
```bash
jq . plugins/webdav/plugin.json plugins/pan115/plugin.json plugins/bilibili/plugin.json plugins/douyin-assist/plugin.json > /dev/null
cargo test --workspace --exclude pubgautorec
pnpm test && pnpm exec tsc --noEmit && pnpm build
```
Expected: All 4 plugin manifests valid JSON, all Rust workspace core + SDK + 4 plugin tests PASS, all Vitest suites PASS, TypeScript & Vite production build succeed with 0 errors.

- [ ] **Step 5: Commit**

```bash
git add docs/PLUGIN_PROTOCOL.md scripts/package-portable.ps1 .github/workflows/build-windows.yml CHANGELOG.md README.md
git commit -m "chore(alpha0.2): add plugin protocol docs, plugins portable packager, CI, and changelog"
```
