# PUBGAutoRec (`alpha0.1`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Version:** Display `alpha0.1` / Internal SemVer `0.1.0-alpha.1` (synced across `Cargo.toml`, `crates/pubgautorec-core/Cargo.toml`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `package.json`, UI version badge, and release ZIP `PUBGAutoRec-alpha0.1-win-x64-portable.zip`)

**Goal:** Build `PUBGAutoRec` (`alpha0.1`), a lightweight, offline, login-free portable Windows desktop recorder and Outplayed-style sparse-timeline highlight/fail clip editor for PUBG with automatic post-match rough-cutting, verified cache cleanup, cross-match montages, and custom text/image watermarks.

**Architecture:** Cargo workspace separating a pure-Rust, platform-independent `crates/pubgautorec-core` engine (config, PUBG `Demos` parser, event clustering planner, atomic match/montage library, FFmpeg rough-cut/export/watermark builder, portable OBS controller, and recording state machine) from a thin Tauri v2 desktop shell (`src-tauri/`) and React 19 + TypeScript + Tailwind v4 UI (`src/`). All core business logic, FFmpeg filtergraphs, OBS config generation, and React timeline math are fully TDD-verified on Linux and Windows, while `scripts/package-portable.ps1` and GitHub Actions (`windows-latest`) assemble the final ~110–140 MB portable Windows ZIP bundling slimmed OBS Studio `30.2.3` and `ffmpeg.exe`.

**Tech Stack:** Rust (`>= 1.85`), Tauri v2 (`tauri`, `tauri-plugin-dialog`, `tauri-plugin-global-shortcut`, `tauri-plugin-opener`), `serde` + `serde_json` (`preserve_order`), `tokio`, `tokio-tungstenite`, `base64`, `chrono`, `sysinfo`, `thiserror`; React 19, TypeScript 5, Tailwind CSS v4, Vite 6, Zustand, Lucide Icons, Vitest + Testing Library; OBS Studio `30.2.3` Portable + `obs-websocket` v5; FFmpeg essentials.

**Spec:** `docs/superpowers/specs/2026-12-28-pubgautorec-design.md` (with approved V3 UI layout reference at `docs/superpowers/specs/assets/ui-v3-reference.jpg`)

## Global Constraints

1. **核心技术栈**：Rust (`>= 1.85`) + Tauri v2 + React 19 + TypeScript + Tailwind CSS v4 + Vite 6。
2. **目标运行环境**：Windows 10 (1903+) / Windows 11 x64（复用系统 Edge WebView2）。
3. **绝对安全合规**：严禁读取 `TslGame.exe` 内存或编写自定义注入 DLL；仅读取 `%LocalAppData%\TslGame\Saved\Demos` 磁盘文件，录屏完全交给官方签名的 OBS Studio（默认 Game Capture，支持一键切换 Display Capture）。
4. **便携配置优先**：`config.json` 默认读写在 `PUBGAutoRec.exe` 同级目录；缓存/素材/导出目录默认值均为相对路径 `./cache`、`./clips`、`./exports`，用户可在设置中改为任意绝对路径。
5. **Windows 路径安全**：所有生成的文件夹名与文件名不得包含 Windows 非法字符（`/ \ : * ? " < > |`）；对局素材目录统一命名为：`YYYY-MM-DD_HH-MM-SS_<MapName>_<Kills>K_#Rank`（排名缺失时省略 `_#Rank`，例如 `2026-12-28_20-15-30_Erangel_4K_#3`）。
6. **编码器与字体降级策略**：OBS 录制按 `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264` 自动探测降级；FFmpeg 导出优先 `h264_nvenc`，自动探测不可用时无缝回退 `libx264 -preset veryfast`；中文字体渲染优先检测系统 `msyh.ttc` / `simhei.ttf`，确保中文文字水印不乱码。
7. **OBS 便携版本与隔离配置**：内置精简官方 **OBS Studio `30.2.3`**，启动参数 `--portable --minimize-to-tray --disable-updater --multi`，WebSocket v5 监听独立端口 `127.0.0.1:44551`，关键帧间隔固定 `1s` 以保证无损粗剪精度。
8. **软件版本号同步规范**：对外展示版本 **`alpha0.1`**，内部 SemVer 统一 **`0.1.0-alpha.1`**（覆盖根目录及子 crate `Cargo.toml`、`package.json`、`src-tauri/tauri.conf.json`、`APP_DISPLAY_VERSION = "alpha0.1"` / `APP_SEMVER = "0.1.0-alpha.1"`、界面版本标识及打包产物 `PUBGAutoRec-alpha0.1-win-x64-portable.zip`）。

## Review Focus

1. **Missing netcafe drive/path or missing watermark image (`config.rs`, Task 1):** If `config.json` references an absolute `cache_dir`/`clips_dir`/`export_dir` or `watermark.image_path` whose drive or parent path does not exist on a different netcafe PC, `load_or_init_config` must never panic—fall back directories to `<app_root>/cache|clips|exports`, keep app bootable with a structured warning, and disable/clear the missing image watermark cleanly.
2. **PUBG patch key-renaming, live/incomplete Demo, or missing `ReplaySummary` (`pubg_demo.rs`, Task 2):** Base64 event JSON with renamed keys must still resolve instigator/victim via `IndexMap` positional fallback `[1]`/`[3]`, classify self-inflicted knocks/deaths (`instigator == "" || instigator == me`), derive fallback kills/rank without `ReplaySummary`, and report `bIsLive == true || LengthInMS == 0` as `DemoReadiness::NotReady` so OBS is never stopped mid-match.
3. **Partial rough-cut failure, 0-byte clip, or out-of-range video offset (`recorder_loop.rs`, Task 7):** If FFmpeg fails mid-batch, produces a 0-byte MP4, or clock skew puts planned clips outside the cache video duration, `recorder_loop` MUST preserve the cache file untouched and surface an error event.
4. **Windows `drawtext` special-character escaping & audio-less clip concat (`ffmpeg.rs`, Task 5):** Chinese watermark text with colons, quotes, backslashes, and `%` combined with a Windows font path (`C:\Windows\Fonts\msyh.ttc`) must produce valid escaped `drawtext` filters, and concatenating a clip lacking an audio stream alongside clips with audio must synthesize `anullsrc` so FFmpeg never fails.
5. **Pre-BR TDM `F8` marks & 45-minute idle/non-Demo rolling segment (`recorder_loop.rs`, Task 7):** When `F8` marks occur before a BR match starts in the same OBS recording, rough-cutting the BR match must first export those pre-match `F8` marks into a separate `*_Manual_0K` folder before deleting the cache file; and a recording running past `max_cache_segment_min` without a BR Demo must rotate cleanly without losing `F8` marks or filling the disk.

---

## File Structure

```text
PUBGAutoRec/
├── Cargo.toml                                    # Workspace root: crates/pubgautorec-core + src-tauri
├── package.json                                  # React 19 + Vite 6 + Tailwind v4 + Vitest scripts
├── tsconfig.json                                 # Strict TS config with @/ path alias
├── vite.config.ts                                # Vite + Tailwind v4 + Vitest jsdom setup
├── index.html                                    # Dark-theme HTML entry
├── crates/pubgautorec-core/
│   ├── Cargo.toml                                # Pure-Rust core crate (zero GUI/WebKit deps)
│   └── src/
│       ├── lib.rs                                # Re-exports all core modules & shared AppError
│       ├── config.rs                             # AppConfig, EventWindow, WatermarkConfig, portable path resolution & fallback
│       ├── pubg_demo.rs                          # UE4 JSON unwrapper, PUBG.replayinfo, groggy/kill/ReplaySummary parser, map table, folder naming
│       ├── planner.rs                            # Raw-gap clustering, rough-cut windows, midpoint anti-overlap clamping, video offset mapping
│       ├── library.rs                            # Atomic events.json & _montage_draft.json I/O, match scanner, trim/select/delete, export file listing
│       ├── ffmpeg.rs                             # -c copy rough-cut args, trim/concat/anullsrc, text/image watermark filtergraph, NVENC fallback, progress parser
│       ├── obs_controller.rs                     # Dynamic basic.ini/scene generator, encoder probe, trait-based OBS WebSocket v5 client & process host
│       └── recorder_loop.rs                      # TslGame.exe monitor, Demos readiness loop, pre-BR F8 preservation, 45min rotation, verified cache cleanup
├── src-tauri/
│   ├── Cargo.toml                                # Tauri v2 binary crate depending on pubgautorec-core
│   ├── tauri.conf.json                           # Window (1280x760), assetProtocol enabled, CSP with asset.localhost, no installer bundle
│   ├── capabilities/default.json                 # Tauri v2 capabilities (core, dialog, global-shortcut, opener)
│   ├── build.rs                                  # tauri_build::build()
│   └── src/
│       ├── main.rs                               # Windows subsystem entry calling pubgautorec_lib::run()
│       ├── lib.rs                                # Tauri builder, AppState, dynamic asset_protocol_scope sync, global F8 shortcut, background recorder spawn
│       └── commands.rs                           # All #[tauri::command] IPC handlers + export cancellation registry + Explorer open
├── src/
│   ├── main.tsx                                  # React root
│   ├── index.css                                 # Tailwind v4 theme tokens matching V3 (#0F1116, #181B23, #F5A623)
│   ├── App.tsx                                   # TopBar + LeftRail + active view (Library / Montage / Folders) + SettingsModal + ExportModal + Toasts
│   ├── types/ipc.ts                              # TypeScript types mirroring Rust config/events/montage/status/progress contracts
│   ├── lib/ipc.ts                                # Typed invoke() + listen() wrappers + convertFileSrc helper
│   ├── lib/timelineMath.ts                       # Pure sparse-timeline coordinate, zoom, snap, auto-skip, and time-format math
│   ├── store/useAppStore.ts                      # Zustand store for config, matches, active match/clip, playback, montage draft, export progress, warnings
│   ├── assets/maps/index.ts                      # Lightweight inline SVG/data-URI map thumbnails (< 200 KB total, zero network)
│   └── components/
│       ├── TopBar.tsx                            # Brand logo, F8 badge, cache/clips storage stats, OBS status pill, window controls
│       ├── LeftRail.tsx                          # 56px left rail: 素材库 / 合集 / 文件夹 + bottom OBS toggle & 设置
│       ├── MatchStrip.tsx                        # Horizontal scrollable match cards (map thumbnail, time, map, mode, kills, rank, delete)
│       ├── ClipActionBar.tsx                     # Active clip label, ☆ favorite, 🗑 delete, 合并保留 前/后 inputs, selected summary, 合成导出 MP4 CTA
│       ├── VideoStage.tsx                        # 16:9 <video> player with Range seeking + live CSS text/image watermark overlay preview
│       ├── SparseTimeline.tsx                    # Outplayed full-match sparse timeline (black empty zones, bright clip blocks, event pins, trim handles, zoom)
│       ├── MontageView.tsx                       # Cross-match 合集 view: match/☆ picker, ordered clip queue, isolated trim, export CTA
│       ├── FoldersView.tsx                       # 文件夹 view: quick-open clips/exports/cache in Explorer + exported MP4 list & preview
│       ├── SettingsModal.tsx                     # Tabbed settings modal: storage, event windows & merge gap, OBS/audio/hotkey, custom text/image watermark
│       └── ExportProgressModal.tsx               # Live 0–100% FFmpeg export progress modal with cancel button & Reveal-in-Explorer on completion
├── obs-templates/
│   ├── portable_mode.txt                         # Forces OBS portable mode
│   ├── global.ini                                # Minimal OBS 30.2.3 global config (disables auto-update & first-run wizard)
│   ├── obs-websocket-config.json                 # Pre-enables obs-websocket v5 on 127.0.0.1:44551 without auth prompt
│   └── scene-template.json                       # Base PUBGAutoRec scene collection (Game Capture / Display Capture + Desktop Audio + Mic)
├── scripts/
│   └── package-portable.ps1                      # Downloads/slims OBS 30.2.3 + Gyan FFmpeg, copies templates & PUBGAutoRec.exe -> portable ZIP
└── .github/workflows/
    └── build-windows.yml                         # CI tests (Linux/Windows cargo test + pnpm test) + Windows portable ZIP build artifact
```

---

### Task 1: Workspace Scaffold & Portable Config Manager

**Files:**
- Create: `Cargo.toml`
- Create: `crates/pubgautorec-core/Cargo.toml`
- Create: `crates/pubgautorec-core/src/lib.rs`
- Create: `crates/pubgautorec-core/src/config.rs`
- Create: `package.json`, `tsconfig.json`, `vite.config.ts`, `index.html`
- Create: `src-tauri/Cargo.toml`, `src-tauri/build.rs`, `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`
- Test: `crates/pubgautorec-core/src/config.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: None (foundation task).
- Produces (`pubgautorec_core::config`):
  - `pub struct EventWindow { pub enabled: bool, pub pre_sec: u32, pub post_sec: u32 }`
  - `pub struct EventWindowsConfig { pub knockout: EventWindow, pub kill: EventWindow, pub knocked: EventWindow, pub death: EventWindow, pub manual: EventWindow }`
  - `pub enum WatermarkMode { Text, Image }` (`#[serde(rename_all = "snake_case")]`)
  - `pub enum WatermarkPosition { TopLeft, TopRight, BottomLeft, BottomRight }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct WatermarkConfig { pub enabled: bool, pub mode: WatermarkMode, pub text: String, pub font_size: u32, pub color: String, pub font_path: Option<String>, pub image_path: Option<String>, pub scale_percent: u32, pub position: WatermarkPosition, pub margin_x: u32, pub margin_y: u32, pub opacity: f32 }`
  - `pub enum CaptureMode { Game, Display }` (`#[serde(rename_all = "snake_case")]`)
  - `pub enum RecordResolution { NativeCap1080p, Native }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct AppConfig` (all fields matching Spec §6.1 verbatim)
  - `pub struct ResolvedPaths { pub app_root: PathBuf, pub cache_dir: PathBuf, pub clips_dir: PathBuf, pub export_dir: PathBuf, pub demos_dir: Option<PathBuf>, pub watermark_image: Option<PathBuf> }`
  - `pub struct LoadedConfig { pub config: AppConfig, pub paths: ResolvedPaths, pub warnings: Vec<String> }`
  - `pub const APP_DISPLAY_VERSION: &str = "alpha0.1";`
  - `pub const APP_SEMVER: &str = "0.1.0-alpha.1";`
  - `pub fn load_or_init_config(app_root: &Path) -> Result<LoadedConfig, AppError>`
  - `pub fn save_config(app_root: &Path, config: &AppConfig) -> Result<(), AppError>`
  - `pub fn resolve_paths(app_root: &Path, config: &mut AppConfig) -> Result<(ResolvedPaths, Vec<String>), AppError>`
  - `pub fn copy_watermark_image(app_root: &Path, src: &Path) -> Result<String, AppError>` (validates `.png`/`.webp`/`.jpg`, copies to `<app_root>/assets/watermark.<ext>`, returns `./assets/watermark.<ext>`)

- [ ] **Step 1: Initialize git repo & workspace manifest files**

Create root `Cargo.toml` (workspace with `members = ["crates/pubgautorec-core", "src-tauri"]` and `[workspace.package] version = "0.1.0-alpha.1"`), `crates/pubgautorec-core/Cargo.toml` (`version.workspace = true`; deps: `serde`, `serde_json` with `preserve_order`, `thiserror`, `chrono`, `base64`, `tokio`, `tokio-tungstenite`, `futures-util`, `sysinfo`, `tracing`; dev-deps: `tempfile`), frontend `package.json` (`"version": "0.1.0-alpha.1"`), `tsconfig.json`, `vite.config.ts`, `index.html`, and `src-tauri/tauri.conf.json` (`"version": "0.1.0-alpha.1"`, `assetProtocol.enable: true`, `scope: []` for dynamic allowlisting, CSP allowing `asset: https://asset.localhost`, `bundle.active: false`, window `1280x760`, title `PUBGAutoRec alpha0.1`) with stub `src-tauri/src/main.rs` + `src-tauri/Cargo.toml` (`version.workspace = true`). Initialize git with `.gitignore` excluding `target/`, `node_modules/`, `dist/`, `cache/`, `clips/`, `exports/`.

- [ ] **Step 2: Write failing config tests (including Review Focus #1)**

In `crates/pubgautorec-core/src/config.rs`, write unit tests:
```rust
#[test]
fn init_creates_default_portable_config_and_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let loaded = load_or_init_config(tmp.path()).unwrap();
    assert_eq!(loaded.config.schema_version, 1);
    assert_eq!(loaded.config.obs_ws_port, 44551);
    assert_eq!(loaded.config.merge_gap_sec, 25);
    assert_eq!(loaded.config.max_cache_segment_min, 45);
    assert_eq!(loaded.config.event_windows.knockout, EventWindow { enabled: true, pre_sec: 30, post_sec: 10 });
    assert_eq!(loaded.config.watermark.enabled, false);
    assert!(tmp.path().join("config.json").exists());
    assert!(loaded.paths.cache_dir.ends_with("cache") && loaded.paths.cache_dir.is_dir());
    assert!(loaded.paths.clips_dir.ends_with("clips") && loaded.paths.clips_dir.is_dir());
    assert!(loaded.paths.export_dir.ends_with("exports") && loaded.paths.export_dir.is_dir());
    assert!(loaded.warnings.is_empty());
}

#[test]
fn missing_custom_dir_and_watermark_image_fall_back_with_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = AppConfig::default();
    // Simulate a non-existent root / unmounted netcafe drive path that cannot be created
    cfg.clips_dir = "/nonexistent_root_drive_z_pubgautorec/clips".into();
    cfg.watermark.enabled = true;
    cfg.watermark.mode = WatermarkMode::Image;
    cfg.watermark.image_path = Some("/nonexistent_root_drive_z_pubgautorec/logo.png".into());
    save_config(tmp.path(), &cfg).unwrap();

    let loaded = load_or_init_config(tmp.path()).unwrap();
    assert_eq!(loaded.paths.clips_dir, tmp.path().join("clips"));
    assert!(loaded.paths.clips_dir.is_dir());
    assert_eq!(loaded.config.clips_dir, "./clips");
    assert_eq!(loaded.paths.watermark_image, None);
    assert!(!loaded.config.watermark.enabled);
    assert!(loaded.warnings.len() >= 2);
}

#[test]
fn save_and_reload_roundtrips_watermark_and_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = AppConfig::default();
    cfg.watermark.enabled = true;
    cfg.watermark.text = "下饭时刻".into();
    cfg.watermark.opacity = 0.6;
    cfg.event_windows.death.pre_sec = 45;
    save_config(tmp.path(), &cfg).unwrap();

    let reloaded = load_or_init_config(tmp.path()).unwrap();
    assert_eq!(reloaded.config.watermark.text, "下饭时刻");
    assert_eq!(reloaded.config.event_windows.death.pre_sec, 45);
}

#[test]
fn copy_watermark_image_copies_allowed_format_and_rejects_invalid_ext() {
    let tmp = tempfile::tempdir().unwrap();
    let src_png = tmp.path().join("src.png");
    std::fs::write(&src_png, b"fake-png").unwrap();
    let rel = copy_watermark_image(tmp.path(), &src_png).unwrap();
    assert_eq!(rel, "./assets/watermark.png");
    assert!(tmp.path().join("assets/watermark.png").exists());

    let bad = tmp.path().join("bad.exe");
    std::fs::write(&bad, b"nope").unwrap();
    assert!(copy_watermark_image(tmp.path(), &bad).is_err());
}
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core config::tests`
Expected: FAIL (module / functions not yet implemented).

- [ ] **Step 4: Implement `AppError` in `lib.rs` and portable config logic in `config.rs`**

Implement all structs with `#[serde(default)]` on `AppConfig` so partial/upgraded `config.json` files deserialize cleanly. In `resolve_paths`, resolve relative paths against `app_root`; attempt `fs::create_dir_all` on custom directories and, on error (e.g., missing drive or permission denied), reset the field to its default relative `./cache|clips|exports`, create the fallback under `app_root`, and push a descriptive Chinese warning. For `WatermarkMode::Image` when `enabled == true`, verify the resolved image path exists as a file; if missing, set `watermark.enabled = false`, `watermark_image = None`, and append a warning. Write `save_config` atomically (`config.json.tmp` → rename).

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core config::tests`
Expected: PASS (4 passed, 0 failed).

- [ ] **Step 6: Commit**

```bash
git add .gitignore Cargo.toml crates/pubgautorec-core package.json tsconfig.json vite.config.ts index.html src-tauri
git commit -m "feat: scaffold workspace and portable config with netcafe path fallback"
```

---

### Task 2: PUBG `Demos` Parser & Readiness Checker

**Files:**
- Create: `crates/pubgautorec-core/src/pubg_demo.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod pubg_demo;`)
- Test: `crates/pubgautorec-core/src/pubg_demo.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `AppError` from `lib.rs`.
- Produces (`pubgautorec_core::pubg_demo`):
  - `pub enum EventType { Knockout, Kill, Knocked, Death, Manual }` (`#[serde(rename_all = "snake_case")]`)
  - `pub enum DemoReadiness { Ready, NotReady(String) }`
  - `pub struct RawDemoEvent { pub event_type: EventType, pub match_time_sec: f64, pub actor: String, pub target: String, pub self_inflicted: bool }`
  - `pub struct ParsedDemo { pub match_id: String, pub started_at_ms: i64, pub match_duration_sec: f64, pub map_raw: String, pub map_name: String, pub mode: String, pub player_name: String, pub kills: u32, pub rank: Option<u32>, pub events: Vec<RawDemoEvent> }`
  - `pub fn check_demo_readiness(demo_dir: &Path) -> DemoReadiness`
  - `pub fn parse_demo_dir(demo_dir: &Path, nickname_override: Option<&str>) -> Result<ParsedDemo, AppError>`
  - `pub fn map_codename_to_display(map_raw: &str) -> String`
  - `pub fn sanitize_windows_name(input: &str) -> String`
  - `pub fn format_match_folder_name(started_at_ms: i64, map_name: &str, kills: u32, rank: Option<u32>) -> String`

- [ ] **Step 1: Write failing tests for PUBG replay parsing (including Review Focus #2)**

In `crates/pubgautorec-core/src/pubg_demo.rs`, write fixture helper `write_ue4_json(path, json_str)` (4-byte LE length + JSON + `\0`) and `write_legacy_obfuscated(path, json_str)` (4-byte LE length + `byte.wrapping_sub(1)` + `\0`), then write tests:
```rust
#[test]
fn live_or_zero_length_demo_reports_not_ready() {
    let tmp = tempfile::tempdir().unwrap();
    write_ue4_json(&tmp.path().join("PUBG.replayinfo"), r#"{"FriendlyName":"m1","Timestamp":1798460130000,"LengthInMS":0,"bIsLive":true,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#);
    assert!(matches!(check_demo_readiness(tmp.path()), DemoReadiness::NotReady(_)));
}

#[test]
fn parses_renamed_base64_keys_self_inflicted_events_and_summary_fallback() {
    // Fixture: PUBG.replayinfo (Baltic_Main, bAllDeadOrWin=false, RecordUserNickName="PlayerA"),
    // events/groggy0 (renamed keys {"k0":"id1","k1":"PlayerA","k2":"id2","k3":"EnemyB"} -> knockout),
    // events/kill0   (renamed keys {"a":"id1","b":"PlayerA","c":"id2","d":"EnemyB"} -> kill),
    // events/groggy1 ({"k0":"","k1":"","k2":"id1","k3":"PlayerA"} -> knocked, self_inflicted=true),
    // events/kill1   ({"k0":"id1","k1":"PlayerA","k2":"id1","k3":"PlayerA"} -> death, self_inflicted=true),
    // events/kill2   ({"k0":"id3","k1":"EnemyX","k2":"id4","k3":"EnemyY"} -> ignored, not self),
    // NO ReplaySummary file -> kills falls back to 1, rank is None.
    let parsed = parse_demo_dir(tmp.path(), None).unwrap();
    assert_eq!(parsed.map_name, "Erangel");
    assert_eq!(parsed.kills, 1);
    assert_eq!(parsed.rank, None);
    assert_eq!(parsed.events.len(), 4);
    assert_eq!(parsed.events[0].event_type, EventType::Knockout);
    assert_eq!(parsed.events[1].event_type, EventType::Kill);
    assert_eq!(parsed.events[2].event_type, EventType::Knocked);
    assert!(parsed.events[2].self_inflicted);
    assert_eq!(parsed.events[3].event_type, EventType::Death);
    assert!(parsed.events[3].self_inflicted);
}

#[test]
fn parses_legacy_data_shift_and_replay_summary_rank() {
    // Fixture with events/ReplaySummary + legacy data/ReplaySummary (+1 deobfuscation)
    // containing playerStateSummaries for PlayerA with ranking=3, numKills=4.
    let parsed = parse_demo_dir(tmp.path(), None).unwrap();
    assert_eq!(parsed.kills, 4);
    assert_eq!(parsed.rank, Some(3));
}

#[test]
fn map_codenames_and_windows_safe_folder_names() {
    assert_eq!(map_codename_to_display("Baltic_Main"), "Erangel");
    assert_eq!(map_codename_to_display("Neon_Main"), "Rondo");
    assert_eq!(map_codename_to_display("Custom:Map/2_Main"), "Custom_Map_2");
    let with_rank = format_match_folder_name(1798460130000, "Erangel", 4, Some(3));
    assert!(with_rank.ends_with("_Erangel_4K_#3"));
    assert!(!with_rank.chars().any(|c| r#"/\:*?"<>|"#.contains(c)));
    let no_rank = format_match_folder_name(1798460130000, "Rondo", 0, None);
    assert!(no_rank.ends_with("_Rondo_0K"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core pubg_demo::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `pubg_demo.rs`**

Implement:
- `extract_json_slice(bytes: &[u8]) -> Result<&str, AppError>`: locate first `{` and last `}`.
- `deobfuscate_legacy_data(bytes: &[u8]) -> Result<String, AppError>`: skip 4-byte LE length when valid, strip trailing `\0`, shift each byte `b.wrapping_add(1)`, extract `{...}`.
- `check_demo_readiness`: verifies `PUBG.replayinfo` exists, parses `bIsLive == false && bIncomplete == false && LengthInMS > 0`.
- `parse_event_payload`: decode Base64 `DataOverview.data` (or fall back to `data/<filename>` legacy deobfuscation), parse into `serde_json::Map<String, Value>` (ordered via `preserve_order`), extract `(actor, target)` by known key names (`instigatorName`/`killerName`, `victimName`) first and fallback to ordered values `[1]` and `[3]`.
- Apply self & self-inflicted matching rules verbatim from Spec §7.2; parse `ReplaySummary` from either `events/ReplaySummary*` Base64 `data` or `data/ReplaySummary*` with fallback to `kill` count + `bAllDeadOrWin` rank=1 heuristic; sort `events` by `match_time_sec`.
- Map table covering all 10 codenames in Spec §7.2 + `_Main` strip + Windows invalid-char replacement with `_`. Use local timezone (`chrono::Local`) when formatting `YYYY-MM-DD_HH-MM-SS`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core pubg_demo::tests`
Expected: PASS (all 4 tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/pubg_demo.rs
git commit -m "feat: implement PUBG Demos parser with patch-drift and readiness handling"
```

---

### Task 3: Event Clustering, Rough-Cut Windowing & Disjoint Clamping Planner

**Files:**
- Create: `crates/pubgautorec-core/src/planner.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod planner;`)
- Test: `crates/pubgautorec-core/src/planner.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `AppConfig`, `EventWindow` (`config.rs`); `EventType`, `RawDemoEvent` (`pubg_demo.rs`).
- Produces (`pubgautorec_core::planner`):
  - `pub struct PlannedEvent { pub id: String, pub event_type: EventType, pub match_time_sec: f64, pub offset_in_clip_sec: f64, pub actor: String, pub target: String, pub self_inflicted: bool }`
  - `pub struct PlannedClip { pub id: String, pub file: String, pub match_start_sec: f64, pub match_end_sec: f64, pub video_start_sec: f64, pub video_end_sec: f64, pub duration_sec: f64, pub trim_start_sec: f64, pub trim_end_sec: f64, pub events: Vec<PlannedEvent> }`
  - `pub struct PlanInput<'a> { pub match_started_at_ms: i64, pub match_duration_sec: f64, pub recording_start_utc_ms: i64, pub video_duration_sec: Option<f64>, pub demo_events: &'a [RawDemoEvent], pub manual_marks_ms: &'a [i64], pub config: &'a AppConfig }`
  - `pub struct PlanOutput { pub clips: Vec<PlannedClip>, pub out_of_range_events: usize }`
  - `pub fn build_rough_cut_plan(input: PlanInput<'_>) -> PlanOutput`
  - `pub fn partition_manual_marks(recording_start_utc_ms: i64, match_started_at_ms: i64, match_duration_sec: f64, manual_marks_ms: &[i64]) -> (Vec<i64>, Vec<i64>)` (returns `(in_match_marks, pre_match_orphan_marks)`)
  - `pub fn compute_default_trim(duration_sec: f64, events: &[PlannedEvent], pre_sec: f64, post_sec: f64) -> (f64, f64)`

- [ ] **Step 1: Write failing planner tests**

In `crates/pubgautorec-core/src/planner.rs`, write tests:
```rust
#[test]
fn clusters_within_merge_gap_and_computes_default_trim() {
    // Two events at 300s (knockout, pre=30/post=10) and 318s (kill, pre=30/post=10)
    // with merge_gap_sec=25 -> single clip [270.0, 328.0], duration 58.0,
    // default export pre=15/post=5 -> trim_start=15.0, trim_end=53.0.
    // Recording started 100s before match -> video_start=370.0, video_end=428.0.
}

#[test]
fn unmerged_adjacent_clusters_clamp_at_midpoint_for_strict_disjointness() {
    // Event A at 100s, Event B at 140s (gap 40s > merge_gap_sec 25s -> 2 separate clips).
    // Desired rough windows [70, 110] and [110, 150]; now test A=100s, B=130s (gap 30s > 25s):
    // Desired [70, 110] and [100, 140] overlap -> clamped at mid=115.0:
    // clip_01.match_end_sec <= 115.0, clip_02.match_start_sec >= 115.0,
    // and assert clip_01.match_end_sec <= clip_02.match_start_sec!
}

#[test]
fn disabled_event_types_are_filtered_and_out_of_range_video_is_flagged() {
    // Disable death in config -> death event ignored.
    // If video_duration_sec = Some(60.0) and all events map to video_sec > 65.0,
    // clips is empty and out_of_range_events > 0.
}

#[test]
fn partitions_pre_br_tdm_f8_marks_from_in_match_marks() {
    let (in_match, orphans) = partition_manual_marks(1000_000, 1600_000, 1200.0, &[1200_000, 1700_000]);
    assert_eq!(in_match, vec![1700_000]);
    assert_eq!(orphans, vec![1200_000]);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core planner::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `planner.rs`**

Implement Spec §7.3 algorithm:
1. Filter `demo_events` by `config.event_windows.<type>.enabled`; merge in-match `manual_marks_ms` (when `event_windows.manual.enabled`) converting `match_time_sec = (mark_ms - match_started_at_ms) as f64 / 1000.0`; sort ascending by `match_time_sec`.
2. Group consecutive events where `e[j].match_time_sec - e[j-1].match_time_sec <= config.merge_gap_sec as f64`.
3. Compute each cluster's desired rough-cut `[first.match_time_sec - pre(first), last.match_time_sec + post(last)]` clamped to `[0.0, match_duration_sec]`.
4. Clamp adjacent clusters at `mid = (prev.last_event_time + next.first_event_time) / 2.0` whenever `prev.end > next.start`.
5. Project match bounds to video seconds using `match_offset_in_video = (match_started_at_ms - recording_start_utc_ms) as f64 / 1000.0`; clamp video bounds to `[0.0, video_duration_sec]` (if `Some`), counting events whose video time falls outside `[0.0, video_dur + 5.0]` into `out_of_range_events` and skipping empty/inverted ranges (`end - start < 1.0`).
6. Assign `clip_01`, `clip_02`..., `evt_1`, `evt_2`..., and compute `trim_start_sec`/`trim_end_sec` via `compute_default_trim`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core planner::tests`
Expected: PASS (4 passed).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/planner.rs
git commit -m "feat: implement event clustering and non-overlapping rough-cut planner"
```

---

### Task 4: Match Library, Atomic `events.json` & Montage Draft Persistence

**Files:**
- Create: `crates/pubgautorec-core/src/library.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod library;`)
- Test: `crates/pubgautorec-core/src/library.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `EventType` (`pubg_demo.rs`), `PlannedClip` / `compute_default_trim` (`planner.rs`).
- Produces (`pubgautorec_core::library`):
  - `pub struct ClipEvent` & `pub struct MatchClip` & `pub struct MatchManifest` (exact Spec §6.2 JSON schema)
  - `pub struct MontageItem { pub id: String, pub match_folder: String, pub clip_id: String, pub trim_start_sec: f64, pub trim_end_sec: f64 }`
  - `pub struct MontageDraft { pub schema_version: u32, pub items: Vec<MontageItem> }`
  - `pub struct ExportedVideoInfo { pub file_name: String, pub full_path: String, pub size_bytes: u64, pub modified_ms: i64 }`
  - `pub struct StorageStats { pub cache_bytes: u64, pub clips_bytes: u64, pub exports_bytes: u64 }`
  - `pub fn write_match_manifest(match_dir: &Path, manifest: &MatchManifest) -> Result<(), AppError>`
  - `pub fn list_matches(clips_dir: &Path) -> Result<Vec<MatchManifest>, AppError>`
  - `pub fn update_clip_state(clips_dir: &Path, match_folder: &str, clip_id: &str, trim_start_sec: Option<f64>, trim_end_sec: Option<f64>, selected: Option<bool>, favorite: Option<bool>) -> Result<MatchManifest, AppError>`
  - `pub fn apply_match_retain_window(clips_dir: &Path, match_folder: &str, pre_sec: f64, post_sec: f64) -> Result<MatchManifest, AppError>`
  - `pub fn delete_clip(clips_dir: &Path, match_folder: &str, clip_id: &str) -> Result<Option<MatchManifest>, AppError>` (deletes entire match dir if last clip removed, returning `None`)
  - `pub fn delete_match(clips_dir: &Path, match_folder: &str) -> Result<(), AppError>`
  - `pub fn load_montage_draft(clips_dir: &Path) -> Result<MontageDraft, AppError>` (prunes items referencing deleted matches/clips)
  - `pub fn save_montage_draft(clips_dir: &Path, draft: &MontageDraft) -> Result<(), AppError>`
  - `pub fn list_exported_videos(export_dir: &Path) -> Result<Vec<ExportedVideoInfo>, AppError>`
  - `pub fn next_unique_export_path(export_dir: &Path, label: &str, now_ms: i64) -> PathBuf`
  - `pub fn compute_storage_stats(cache_dir: &Path, clips_dir: &Path, export_dir: &Path) -> StorageStats`

- [ ] **Step 1: Write failing library tests**

In `crates/pubgautorec-core/src/library.rs`, write tests:
- `atomic_write_and_list_matches_sorts_newest_first`: writes two match manifests (`started_at_ms` 1000 and 2000), verifies `list_matches` returns newest first and skips corrupt subdirectories gracefully.
- `update_clip_clamps_trim_and_persists_favorite`: updates `trim_start_sec`/`trim_end_sec`/`favorite` and asserts bounds clamp to `0 <= trim_start < trim_end <= duration_sec`.
- `apply_match_retain_window_recomputes_all_clips`: updates pre=10, post=4 and verifies recalculated trims stay inside each clip's rough-cut duration.
- `montage_draft_prunes_deleted_clips_and_keeps_local_trims`: deletes `clip_01`, reloads `_montage_draft.json`, asserts `clip_01` entry pruned while `clip_02` retains its montage-local trim independently of `events.json`.
- `unique_export_path_appends_incrementing_suffix`: creates first file, verifies second call returns `..._2.mp4` and never contains Windows-illegal characters.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core library::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `library.rs`**

Use atomic write helper (`write <path>.tmp` → `fs::rename`) for both `events.json` and `_montage_draft.json`. Guard against path traversal in `match_folder` (reject `..`, `/`, `\`). `next_unique_export_path` formats `PUBGAutoRec_<YYYY-MM-DD_HH-MM-SS>_<sanitized_label>.mp4` and loops `_2`, `_3` while path exists.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core library::tests`
Expected: PASS (5 passed).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/library.rs
git commit -m "feat: add atomic match library and montage draft persistence"
```

---

### Task 5: FFmpeg Rough-Cut, Concat, Watermark Filtergraph & Progress Parser

**Files:**
- Create: `crates/pubgautorec-core/src/ffmpeg.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod ffmpeg;`)
- Test: `crates/pubgautorec-core/src/ffmpeg.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `WatermarkConfig`, `WatermarkMode`, `WatermarkPosition` (`config.rs`).
- Produces (`pubgautorec_core::ffmpeg`):
  - `pub struct ExportSegment { pub clip_path: PathBuf, pub trim_start_sec: f64, pub trim_end_sec: f64, pub has_audio: bool }`
  - `pub enum VideoEncoder { H264Nvenc, Libx264 }`
  - `pub struct ExportProgress { pub percent: f32, pub out_time_sec: f64, pub total_sec: f64 }`
  - `pub fn build_rough_cut_args(input: &Path, start_sec: f64, end_sec: f64, output: &Path) -> Vec<String>`
  - `pub fn escape_drawtext_text(text: &str) -> String`
  - `pub fn escape_filter_path(path: &str) -> String`
  - `pub fn build_export_args(segments: &[ExportSegment], watermark: &WatermarkConfig, resolved_font: Option<&Path>, resolved_image: Option<&Path>, encoder: VideoEncoder, output: &Path) -> Result<Vec<String>, AppError>`
  - `pub fn parse_progress_line(line: &str, total_sec: f64) -> Option<ExportProgress>`
  - `pub fn detect_best_export_encoder(ffmpeg_bin: &Path) -> VideoEncoder`
  - `pub fn detect_default_cjk_font() -> Option<PathBuf>`
  - `pub fn probe_media_info(ffmpeg_bin: &Path, media_path: &Path) -> Result<(f64, bool), AppError>` (returns `(duration_sec, has_audio)` by parsing `ffmpeg -i` stderr so we do NOT even need to bundle a separate `ffprobe.exe`!)
  - `pub async fn run_rough_cut(ffmpeg_bin: &Path, input: &Path, start_sec: f64, end_sec: f64, output: &Path) -> Result<(), AppError>`
  - `pub async fn run_export<F>(ffmpeg_bin: &Path, segments: &[ExportSegment], watermark: &WatermarkConfig, output: &Path, cancel: tokio_util::sync::CancellationToken, on_progress: F) -> Result<(), AppError> where F: Fn(ExportProgress) + Send + Sync`

- [ ] **Step 1: Write failing FFmpeg builder & parser tests (including Review Focus #4)**

In `crates/pubgautorec-core/src/ffmpeg.rs`, write tests:
```rust
#[test]
fn rough_cut_uses_lossless_copy_and_faststart() {
    let args = build_rough_cut_args(Path::new("in.mp4"), 12.5, 52.5, Path::new("clip_01.mp4"));
    assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
    assert!(args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    assert!(args.windows(2).any(|w| w == ["-avoid_negative_ts", "make_zero"]));
}

#[test]
fn escapes_drawtext_cjk_special_chars_and_windows_font_path() {
    let text = escape_drawtext_text(r"绝地求生: 100% '下饭'\台");
    assert_eq!(text, r"绝地求生\: 100%% \'下饭\'\\台");
    let font = escape_filter_path(r"C:\Windows\Fonts\msyh.ttc");
    assert_eq!(font, r"C\:/Windows/Fonts/msyh.ttc");
}

#[test]
fn builds_concat_with_anullsrc_for_audioless_segment_and_text_watermark() {
    let segs = vec![
        ExportSegment { clip_path: "a.mp4".into(), trim_start_sec: 1.0, trim_end_sec: 5.0, has_audio: true },
        ExportSegment { clip_path: "b.mp4".into(), trim_start_sec: 2.0, trim_end_sec: 6.0, has_audio: false },
    ];
    let mut wm = WatermarkConfig::default();
    wm.enabled = true;
    wm.mode = WatermarkMode::Text;
    wm.text = "PUBG: 100%".into();
    let args = build_export_args(&segs, &wm, Some(Path::new(r"C:\Windows\Fonts\msyh.ttc")), None, VideoEncoder::H264Nvenc, Path::new("out.mp4")).unwrap();
    let fc = args.iter().skip_while(|a| *a != "-filter_complex").nth(1).unwrap();
    assert!(fc.contains("anullsrc="));
    assert!(fc.contains("concat=n=2:v=1:a=1[vcat][acat]"));
    assert!(fc.contains("drawtext="));
    assert!(fc.contains(r"fontfile='C\:/Windows/Fonts/msyh.ttc'"));
    assert!(args.contains(&"h264_nvenc".to_string()));
}

#[test]
fn builds_image_watermark_with_scale2ref_and_opacity_overlay() {
    let segs = vec![ExportSegment { clip_path: "a.mp4".into(), trim_start_sec: 0.0, trim_end_sec: 4.0, has_audio: true }];
    let mut wm = WatermarkConfig::default();
    wm.enabled = true;
    wm.mode = WatermarkMode::Image;
    wm.scale_percent = 15;
    wm.opacity = 0.7;
    wm.position = WatermarkPosition::TopRight;
    let args = build_export_args(&segs, &wm, None, Some(Path::new("logo.png")), VideoEncoder::Libx264, Path::new("out.mp4")).unwrap();
    let fc = args.iter().skip_while(|a| *a != "-filter_complex").nth(1).unwrap();
    assert!(fc.contains("scale2ref="));
    assert!(fc.contains("colorchannelmixer=aa=0.70"));
    assert!(fc.contains("overlay=W-w-24:24"));
    assert!(args.contains(&"libx264".to_string()));
}

#[test]
fn parses_ffmpeg_progress_out_time_us_and_media_probe_stderr() {
    let p = parse_progress_line("out_time_us=15000000", 30.0).unwrap();
    assert!((p.percent - 50.0).abs() < 0.01);
    assert!((p.out_time_sec - 15.0).abs() < 0.01);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core ffmpeg::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `ffmpeg.rs`**

Add `tokio-util` to `crates/pubgautorec-core/Cargo.toml`. Implement:
- `build_rough_cut_args`: fast input seek (`-ss` before `-i` or accurate `-ss` + `-t` duration with `-c copy -avoid_negative_ts make_zero -movflags +faststart`).
- `build_export_args`:
  - Per segment `i`: `[i:v]trim=start={s}:end={e},setpts=PTS-STARTPTS[v{i}]`; if `has_audio`, `[i:a]atrim=start={s}:end={e},asetpts=PTS-STARTPTS[a{i}]`, else `anullsrc=channel_layout=stereo:sample_rate=48000,atrim=duration={dur}[a{i}]`.
  - Concat `[v0][a0]...concat=n={K}:v=1:a=1[vcat][acat]`.
  - Text watermark: append `drawtext=text='...':fontsize={}:fontcolor={hex}@{opacity:.2}:x={}:y={}:shadowcolor=black@0.6:shadowx=2:shadowy=2` (+ `fontfile='...'` when resolved).
  - Image watermark: append extra `-i <image>`, `[wm_idx:v]format=rgba,colorchannelmixer=aa={opacity:.2}[wm_a];[wm_a][vcat]scale2ref=w=main_w*{ratio:.4}:h=ow/mdar[wm_s][vbase];[vbase][wm_s]overlay={x}:{y}[vout]`.
  - Include `-progress pipe:1 -nostats` and encode with `h264_nvenc -preset p4 -cq 21` or `libx264 -preset veryfast -crf 21`, `-c:a aac -b:a 192k -movflags +faststart`.
- `probe_media_info`: runs `ffmpeg -hide_banner -i <path>` and parses `Duration: HH:MM:SS.xx` and `Stream #...: Audio:` from stderr (zero `ffprobe.exe` needed!).
- `run_export`: spawns `tokio::process::Command`, reads stdout lines to emit `ExportProgress`, selects against `cancel.cancelled()` (killing child & removing partial temp output on cancel), and retries once with `Libx264` if `H264Nvenc` exits non-zero.
- Add an optional `if which("ffmpeg")` smoke test verifying real synthetic MP4 rough-cut + export if `ffmpeg` is present on PATH.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core ffmpeg::tests`
Expected: PASS (all unit tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/Cargo.toml crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/ffmpeg.rs
git commit -m "feat: add FFmpeg rough-cut, watermark filtergraph, and progress runner"
```

---

### Task 6: Portable OBS Config Generator & `obs-websocket` v5 Controller

**Files:**
- Create: `crates/pubgautorec-core/src/obs_controller.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod obs_controller;`)
- Test: `crates/pubgautorec-core/src/obs_controller.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `AppConfig`, `CaptureMode`, `RecordResolution` (`config.rs`).
- Produces (`pubgautorec_core::obs_controller`):
  - `pub enum ObsEncoder { JimNvenc, AmdAmfH264, ObsQsv11, ObsX264 }`
  - `pub enum ObsConnectionState { Disconnected, Connecting, Idle, Recording { started_at_utc_ms: i64 } }`
  - `pub struct DisplaySize { pub width: u32, pub height: u32 }`
  - `pub fn compute_recording_resolution(display: DisplaySize, mode: RecordResolution) -> (u32, u32)`
  - `pub fn select_obs_encoder(available_encoders: &[String]) -> ObsEncoder`
  - `pub fn render_basic_ini(display: DisplaySize, config: &AppConfig, encoder: ObsEncoder, cache_dir: &Path) -> String`
  - `pub fn render_scene_json(capture_mode: CaptureMode) -> String`
  - `#[async_trait] pub trait ObsClient: Send + Sync`:
    - `async fn set_record_directory(&self, dir: &Path) -> Result<(), AppError>;`
    - `async fn set_mic_muted(&self, muted: bool) -> Result<(), AppError>;`
    - `async fn start_record(&self) -> Result<i64, AppError>;` (returns UTC ms captured from `OBS_WEBSOCKET_OUTPUT_STARTED` or ACK fallback)
    - `async fn stop_record(&self) -> Result<PathBuf, AppError>;` (returns recorded file path from `StopRecord` response `outputPath`)
    - `async fn is_recording(&self) -> Result<bool, AppError>;`
  - `pub struct ObsWsClient` implementing `ObsClient` over `ws://127.0.0.1:<port>` (obs-websocket v5 protocol: Op 0 Hello → Op 1 Identify with optional SHA-256 auth → Op 2 Identified → Op 6 Request / Op 7 RequestResponse + Op 5 Event `RecordStateChanged`).
  - `pub fn obs_launch_args() -> &'static [&'static str]` (`["--portable", "--minimize-to-tray", "--disable-updater", "--multi"]`)

- [ ] **Step 1: Write failing OBS config & WS protocol tests**

In `crates/pubgautorec-core/src/obs_controller.rs`, write tests:
```rust
#[test]
fn resolution_caps_at_1080p_or_1440p_preserving_aspect() {
    assert_eq!(compute_recording_resolution(DisplaySize { width: 2560, height: 1440 }, RecordResolution::NativeCap1080p), (1920, 1080));
    assert_eq!(compute_recording_resolution(DisplaySize { width: 2560, height: 1440 }, RecordResolution::Native), (2560, 1440));
    assert_eq!(compute_recording_resolution(DisplaySize { width: 3840, height: 2160 }, RecordResolution::Native), (2560, 1440));
}

#[test]
fn selects_encoder_in_priority_order() {
    assert_eq!(select_obs_encoder(&["libx264".into(), "h264_nvenc".into()]), ObsEncoder::JimNvenc);
    assert_eq!(select_obs_encoder(&["h264_amf".into(), "h264_qsv".into()]), ObsEncoder::AmdAmfH264);
    assert_eq!(select_obs_encoder(&["h264_qsv".into()]), ObsEncoder::ObsQsv11);
    assert_eq!(select_obs_encoder(&[]), ObsEncoder::ObsX264);
}

#[test]
fn renders_basic_ini_with_1s_keyint_and_scene_json_for_game_vs_display() {
    let cfg = AppConfig::default();
    let ini = render_basic_ini(DisplaySize { width: 2560, height: 1440 }, &cfg, ObsEncoder::JimNvenc, Path::new("D:/cache"));
    assert!(ini.contains("BaseCX=2560") && ini.contains("OutputCX=1920") && ini.contains("OutputCY=1080"));
    assert!(ini.contains("RecEncoder=jim_nvenc"));
    assert!(ini.contains("keyint_sec=1"));
    let game_scene = render_scene_json(CaptureMode::Game);
    assert!(game_scene.contains("\"game_capture\"") && game_scene.contains("TslGame.exe"));
    let disp_scene = render_scene_json(CaptureMode::Display);
    assert!(disp_scene.contains("\"monitor_capture\""));
}

#[tokio::test]
async fn obs_ws_client_completes_v5_handshake_and_captures_output_started_ts() {
    // Bind local tokio TcpListener + tokio_tungstenite mock OBS WS v5 server:
    // sends Op 0 Hello, receives Op 1 Identify, sends Op 2 Identified,
    // responds to StartRecord with Op 5 RecordStateChanged (OBS_WEBSOCKET_OUTPUT_STARTED) + Op 7 OK,
    // responds to StopRecord with {"outputPath": "/tmp/test_rec.mp4"}.
    // Verify start_record() returns valid UTC ms and stop_record() returns PathBuf("/tmp/test_rec.mp4").
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core obs_controller::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `obs_controller.rs`**

Add `async-trait` and `sha2` to `crates/pubgautorec-core/Cargo.toml`. Implement resolution scaling (always even pixel dimensions), encoder priority mapper, `basic.ini` + `scene-template` patcher, and `ObsWsClient` with background reader task multiplexing `Op 7 RequestResponse` by `requestId` and capturing `Op 5 RecordStateChanged` (`OBS_WEBSOCKET_OUTPUT_STARTED`) timestamps via a oneshot/watch channel (500ms fallback to ACK timestamp). Also provide `sync_obs_portable_config(obs_root: &Path, ...)` and `ensure_obs_running(obs_root: &Path)` (Windows spawns `bin/64bit/obs64.exe` with `obs_launch_args()`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core obs_controller::tests`
Expected: PASS (4 passed).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/Cargo.toml crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/obs_controller.rs
git commit -m "feat: add portable OBS 30.2.3 config generator and obs-websocket v5 client"
```

---

### Task 7: Auto-Record & Auto Rough-Cut State Machine (`recorder_loop.rs`)

**Files:**
- Create: `crates/pubgautorec-core/src/recorder_loop.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod recorder_loop;`)
- Test: `crates/pubgautorec-core/src/recorder_loop.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `AppConfig`, `ResolvedPaths` (`config.rs`); `check_demo_readiness`, `parse_demo_dir`, `format_match_folder_name` (`pubg_demo.rs`); `build_rough_cut_plan`, `partition_manual_marks` (`planner.rs`); `write_match_manifest`, `MatchManifest` (`library.rs`); `ObsClient`, `ObsConnectionState` (`obs_controller.rs`).
- Produces (`pubgautorec_core::recorder_loop`):
  - `pub enum RecorderEvent { ObsStateChanged(ObsConnectionState), MatchProcessed(MatchManifest), ManualMarkAdded { timestamp_ms: i64 }, Warning(String), Error(String) }`
  - `#[async_trait] pub trait SystemEnv: Send + Sync { fn now_utc_ms(&self) -> i64; fn is_pubg_running(&self) -> bool; async fn probe_media(&self, path: &Path) -> Result<(f64, bool), AppError>; async fn rough_cut(&self, input: &Path, start: f64, end: f64, output: &Path) -> Result<(), AppError>; }`
  - `pub struct RecorderCoordinator<O: ObsClient, E: SystemEnv>`
  - `impl<O, E> RecorderCoordinator<O, E>`:
    - `pub fn new(obs: Arc<O>, env: Arc<E>, config: AppConfig, paths: ResolvedPaths, tx: broadcast::Sender<RecorderEvent>) -> Self`
    - `pub fn register_manual_mark(&mut self)`
    - `pub async fn toggle_manual_recording(&mut self) -> Result<(), AppError>`
    - `pub fn update_config(&mut self, config: AppConfig, paths: ResolvedPaths)`
    - `pub async fn tick(&mut self) -> Result<(), AppError>` (single deterministic step called every ~2s in production and directly in unit tests!)

- [ ] **Step 1: Write failing state-machine tests (including Review Focus #3 and #5)**

In `crates/pubgautorec-core/src/recorder_loop.rs`, implement lightweight `MockObsClient` and `MockSystemEnv` in `#[cfg(test)]` and write tests:
```rust
#[tokio::test]
async fn failed_or_zero_byte_rough_cut_never_deletes_cache_file() {
    // Cache file exists with dummy bytes. MockSystemEnv::rough_cut succeeds for clip_01
    // (writing non-empty bytes) and either errors or writes 0 bytes for clip_02.
    // Tick until Demo processed -> assert cache_file.exists() == true AND Error event emitted!
}

#[tokio::test]
async fn out_of_range_clock_skew_keeps_cache_file_intact() {
    // Demo events map outside probed video_duration_sec -> assert cache_file.exists() == true
    // and Warning/Error emitted.
}

#[tokio::test]
async fn preserves_pre_br_tdm_f8_marks_as_manual_match_before_deleting_cache() {
    // Recording starts at t=1000s. User presses F8 at t=1120s (TDM warm-up).
    // BR Demo finishes covering [1500s, 2100s] with 1 kill at 1600s.
    // Tick -> asserts BOTH a *_Manual_0K folder (containing the TDM F8 clip + events.json)
    // AND the *_Erangel_1K folder exist and are non-empty, AND cache file is deleted afterwards!
}

#[tokio::test]
async fn rotates_recording_after_max_cache_segment_min_and_warns_after_15min_no_demo() {
    // Advance MockSystemEnv clock past 15 min with TslGame running and no Demo -> asserts Warning event about PUBG Replay setting.
    // Advance past 45 min with one F8 mark -> asserts StopRecord + Manual rough-cut + cache delete + immediate StartRecord!
}

#[tokio::test]
async fn zero_event_match_respects_delete_zero_event_cache_flag() {
    // Demo with 0 self events: when delete_zero_event_cache=true -> cache deleted & no empty match dir created;
    // when false -> cache kept & no empty match dir created.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core recorder_loop::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `recorder_loop.rs`**

Implement `RecorderCoordinator::tick`:
1. Snapshot initial existing subdirectories in `demos_dir` at construction so historical pre-existing PUBG replays are never re-processed.
2. Track `TslGame.exe` transitions: start recording if `auto_record_on_pubg && !recording`; stop & finalize tail segment (cutting any `F8` marks into `Manual` or cleaning zero-event cache) when `TslGame.exe` exits.
3. Poll `demos_dir` for unseen subdirectories: call `check_demo_readiness`; wait until `Ready` (tracking per-folder retry count up to 10 retries before skipping with warning).
4. On `Ready` Demo: stop OBS recording, immediately restart recording if PUBG is still running, probe cache file duration, partition `manual_marks_ms` via `partition_manual_marks`, process orphan `F8` marks (if any) into `*_Manual_0K`, process BR Demo clips into `*_Map_NK_#R`, verify EVERY clip file exists with `metadata.len() > 0` and `events.json` wrote cleanly, and ONLY then delete the cache file (when `delete_cache_after_rough_cut == true`).
5. Enforce 15-minute no-Demo warning (once per PUBG session) and `max_cache_segment_min` rolling rotation.
6. Provide `RealSystemEnv` using `sysinfo::System` (checking `TslGame.exe` case-insensitively), `chrono::Utc::now()`, and `ffmpeg::probe_media_info` / `ffmpeg::run_rough_cut`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core recorder_loop::tests`
Expected: PASS (5 passed).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/recorder_loop.rs
git commit -m "feat: implement auto-record and verified rough-cut coordinator"
```

---

### Task 8: Tauri v2 IPC Commands, Dynamic Asset Scope & Global `F8` Hotkey

**Files:**
- Create: `src-tauri/src/commands.rs`
- Create: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/main.rs`
- Modify: `src-tauri/Cargo.toml`
- Modify: `Cargo.toml` (ensure `src-tauri` included in workspace)
- Test: `src-tauri/src/commands.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: All modules from `pubgautorec_core` (including `config::copy_watermark_image`, `library::*`, `ffmpeg::*`, `obs_controller::*`, `recorder_loop::*`).
- Produces (Tauri IPC payload structs & commands callable from React via `invoke()`):
  - `pub struct BootstrapState { pub app_display_version: String, pub app_semver: String, pub config: AppConfig, pub paths: ResolvedPaths, pub warnings: Vec<String>, pub matches: Vec<MatchManifest>, pub montage_draft: MontageDraft, pub storage_stats: StorageStats, pub obs_state: ObsConnectionState }`
  - `pub struct ExportSegmentInput { pub match_folder: String, pub clip_id: String, pub trim_start_sec: f64, pub trim_end_sec: f64 }`
  - `pub struct ExportRequest { pub label: String, pub segments: Vec<ExportSegmentInput> }`
  - `pub struct ExportStarted { pub job_id: String, pub output_path: String }`
  - Commands:
    - `get_bootstrap_state() -> BootstrapState`
    - `save_app_config(config: AppConfig) -> LoadedConfig` (re-syncs `asset_protocol_scope`, OBS mic mute & record dir, and re-registers global hotkey if changed)
    - `copy_watermark_to_portable(source_path: String) -> String` (delegates to `config::copy_watermark_image`, then re-syncs `asset_protocol_scope`)
    - `list_matches() -> Vec<MatchManifest>`
    - `update_clip(match_folder: String, clip_id: String, trim_start_sec: Option<f64>, trim_end_sec: Option<f64>, selected: Option<bool>, favorite: Option<bool>) -> MatchManifest`
    - `apply_retain_window(match_folder: String, pre_sec: f64, post_sec: f64) -> MatchManifest`
    - `delete_clip(match_folder: String, clip_id: String) -> Option<MatchManifest>`
    - `delete_match(match_folder: String) -> ()`
    - `get_montage_draft() -> MontageDraft`
    - `save_montage_draft(draft: MontageDraft) -> ()`
    - `start_export(req: ExportRequest) -> ExportStarted`
    - `cancel_export(job_id: String) -> ()`
    - `list_exported_videos() -> Vec<ExportedVideoInfo>`
    - `get_storage_stats() -> StorageStats`
    - `open_folder(kind: String, path: Option<String>) -> ()` (`kind`: `"clips" | "exports" | "cache" | "reveal_file"`)
    - `toggle_manual_recording() -> ()`
    - `trigger_manual_mark() -> ()`
- Emitted Tauri events: `"obs-status"`, `"match-processed"`, `"manual-mark"`, `"export-progress"`, `"export-finished"`, `"app-warning"`.

- [ ] **Step 1: Add & test `resolve_export_inputs` helper in `crates/pubgautorec-core/src/library.rs`**

Add `pub fn resolve_clip_paths(clips_dir: &Path, items: &[(String, String, f64, f64)]) -> Result<Vec<(PathBuf, f64, f64)>, AppError>` (rejecting path traversal, missing MP4 files, or invalid `trim_start >= trim_end`) and write its unit test `resolve_clip_paths_validates_files_and_bounds`. Run `cargo test -p pubgautorec-core library::tests` to verify fail → implement → pass.

- [ ] **Step 2: Implement `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, and `src-tauri/src/main.rs`**

Wire `AppState` (`Mutex<LoadedConfig>`, `Mutex<Option<RecorderHandle>>`, `Mutex<HashMap<String, CancellationToken>>`), register `tauri-plugin-dialog`, `tauri-plugin-opener`, and `tauri-plugin-global-shortcut` (binding `config.manual_hotkey` to `trigger_manual_mark`), implement `sync_asset_scope(app: &AppHandle, paths: &ResolvedPaths)` calling `app.asset_protocol_scope().allow_directory(&paths.clips_dir, true)` + `allow_directory(&paths.export_dir, true)` + `allow_file(wm_img)` on startup and whenever config changes, and spawn the 2-second `RecorderCoordinator` loop on startup.

- [ ] **Step 3: Verify Rust workspace tests & compilation**

Run: `cargo test -p pubgautorec-core` (and verify `src-tauri` with `cargo check --manifest-path src-tauri/Cargo.toml` on Windows or Linux with `libwebkit2gtk-4.1-dev` installed).
Expected: PASS with 0 errors.

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml crates/pubgautorec-core/src/library.rs src-tauri
git commit -m "feat: add Tauri v2 IPC commands, asset scope allowlist, and global F8 hotkey"
```

---

### Task 9: Frontend Shell, Design System, Store & Outplayed Layout (`TopBar`, `LeftRail`, `MatchStrip`)

**Files:**
- Create: `src/index.css`
- Create: `src/types/ipc.ts`
- Create: `src/lib/ipc.ts`
- Create: `src/store/useAppStore.ts`
- Create: `src/assets/maps/index.ts`
- Create: `src/components/TopBar.tsx`
- Create: `src/components/LeftRail.tsx`
- Create: `src/components/MatchStrip.tsx`
- Create: `src/App.tsx`
- Create: `src/main.tsx`
- Test: `src/store/__tests__/useAppStore.test.ts`

**Interfaces:**
- Consumes: Tauri IPC commands & events defined in Task 8 (`@tauri-apps/api/core`, `@tauri-apps/api/event`).
- Produces:
  - Strict TypeScript interfaces in `src/types/ipc.ts` matching Rust JSON payloads 1-to-1 (`AppConfig`, `MatchManifest`, `MatchClip`, `ClipEvent`, `MontageDraft`, `ObsConnectionState`, `ExportProgress`, `StorageStats`, `ExportedVideoInfo`).
  - `useAppStore` Zustand store managing `activeNav: 'library' | 'montage' | 'folders'`, `matches`, `activeMatchFolder`, `activeClipId`, `eventFilter`, `montageDraft`, `settingsOpen`, `exportJob`, `warnings`, `obsState`, plus optimistic actions that call `ipc.*`.
  - `getMapThumbnail(mapName: string): string` returning lightweight offline SVG data-URI cards for Erangel, Miramar, Sanhok, Vikendi, Taego, Deston, Rondo, Paramo, Karakin, Haven, Manual.

- [ ] **Step 1: Install frontend dependencies & configure Vitest**

Run: `pnpm install` (installing `react`, `react-dom`, `zustand`, `lucide-react`, `@tauri-apps/api`, `@tauri-apps/plugin-dialog`, `tailwindcss`, `@tailwindcss/vite`, `typescript`, `vite`, `vitest`, `jsdom`, `@testing-library/react`, `@testing-library/jest-dom`).

- [ ] **Step 2: Write failing store & navigation tests**

In `src/store/__tests__/useAppStore.test.ts`, mock `src/lib/ipc.ts` and test:
- `bootstrap_selects_newest_match_and_first_clip`
- `match_processed_event_prepends_new_match_without_duplicating`
- `toggle_clip_selected_updates_selected_count_and_total_trimmed_duration`

- [ ] **Step 3: Run test to verify it fails**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts`
Expected: FAIL.

- [ ] **Step 4: Implement design tokens, IPC bridge, store, map SVGs, and shell components**

Strictly match `docs/superpowers/specs/assets/ui-v3-reference.jpg`:
- Palette: `#0F1116` app background, `#14171F` rails/bars, `#181B23` match cards, `#F5A623` amber accent, `#22C55E` green OBS ready dot, `#EF4444` red recording/death indicator.
- `TopBar`: `P` brand badge + `PUBGAutoRec` + subtle `alpha0.1` version pill + `F8 手动标记` pill on left; `缓存 X · 素材 Y` + clickable `OBS 待命/录制中/未连接` pill on right.
- `LeftRail` (56px): top 3 items (`素材库` / `合集` / `文件夹`) with amber active bar; bottom `OBS` status toggle + `设置` gear button.
- `MatchStrip`: horizontal scrollable cards showing map thumbnail, `对局 NN · HH:MM`, `<MapName> · <Mode>`, `Kills: N · Rank: #R 🏆` (when `rank <= 3`), amber active border, hover delete icon with confirm.

- [ ] **Step 5: Run tests & TypeScript typecheck to verify they pass**

Run: `pnpm test && pnpm exec tsc --noEmit`
Expected: PASS (0 TS errors, all tests pass).

- [ ] **Step 6: Commit**

```bash
git add package.json pnpm-lock.yaml src/
git commit -m "feat: build Outplayed-style frontend shell, store, and match strip"
```

---

### Task 10: `VideoStage` (Live Watermark Preview) & Outplayed `SparseTimeline`

**Files:**
- Create: `src/lib/timelineMath.ts`
- Create: `src/components/ClipActionBar.tsx`
- Create: `src/components/VideoStage.tsx`
- Create: `src/components/SparseTimeline.tsx`
- Modify: `src/App.tsx` (mount `ClipActionBar`, `VideoStage`, `SparseTimeline` in `library` view)
- Test: `src/lib/__tests__/timelineMath.test.ts`
- Test: `src/components/__tests__/SparseTimeline.test.tsx`

**Interfaces:**
- Consumes: `MatchManifest`, `MatchClip`, `WatermarkConfig` (`types/ipc.ts`), `useAppStore` (`store/useAppStore.ts`), `toAssetUrl` (`lib/ipc.ts`).
- Produces (`src/lib/timelineMath.ts`):
  - `export type EventFilter = 'all' | EventType`
  - `export function matchTimeToPercent(sec: number, matchDurationSec: number): number`
  - `export function percentToMatchTime(pct: number, matchDurationSec: number): number`
  - `export function findClipAtMatchTime(clips: MatchClip[], matchSec: number): MatchClip | null`
  - `export function findNextPlayableClip(clips: MatchClip[], currentClipId: string, filter: EventFilter): MatchClip | null`
  - `export function clampTrimDrag(clip: MatchClip, handle: 'start' | 'end', nextLocalSec: number, minLenSec?: number): { trim_start_sec: number; trim_end_sec: number }`
  - `export function computeTicks(matchDurationSec: number, zoom: number): number[]`
  - `export function formatMatchClock(sec: number): string` (`MM:SS`)

- [ ] **Step 1: Write failing timeline math & SparseTimeline interaction tests**

In `src/lib/__tests__/timelineMath.test.ts`:
- Test `findClipAtMatchTime` returns `null` inside blackened empty zones (e.g. `100s` between clip `[10, 50]` and `[200, 260]`) and returns the clip inside `[200, 260]`.
- Test `findNextPlayableClip` skips clips excluded by `eventFilter` and returns `null` after the last clip.
- Test `clampTrimDrag` enforces `0 <= trim_start <= trim_end - 1.0 <= duration_sec`.
In `src/components/__tests__/SparseTimeline.test.tsx`:
- Render `SparseTimeline` with 2 clips on a 1660s match; assert clicking the blackened empty track does NOT invoke `onSeek`; clicking clip 2's bright block invokes `onSelectClip('clip_02')`; clicking clip 1's checkbox toggles selection; clicking event filter chip `击倒` dims non-matching clips.

- [ ] **Step 2: Run tests to verify they fail**

Run: `pnpm test src/lib/__tests__/timelineMath.test.ts src/components/__tests__/SparseTimeline.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `timelineMath.ts`, `ClipActionBar.tsx`, `VideoStage.tsx`, `SparseTimeline.tsx`**

- `ClipActionBar`: active clip event summary + match range (`击倒 + 击杀 (04:45 - 05:30)`), `☆` favorite button, `🗑` delete clip button, inline `合并保留: 前 [15s] 后 [5s]` with Enter/Apply calling `apply_retain_window`, right-aligned `已选 N 段 · MM:SS` + amber `合成导出 MP4` CTA.
- `VideoStage`: 16:9 `<video>` bound to `convertFileSrc(clipFullPath)`; enforces playback within `[clip.trim_start_sec, clip.trim_end_sec]` and automatically advances to `findNextPlayableClip` upon reaching `trim_end_sec`; renders live CSS watermark overlay (text with font-size/color/opacity/shadow OR image via `convertFileSrc(watermark_image)` with width `%` and opacity) positioned at `position` + `margin_x`/`margin_y` (`pointer-events-none`).
- `SparseTimeline`: controls row (Play/Pause, global `MM:SS / MM:SS` clock, filter chips `全部 / 击倒 / 击杀 / 被击倒 / 阵亡 / F8`, volume mute/slider, reset-trim scissor icon, zoom slider `1x–10x`); track row rendered inside scrollable container of width `${zoom * 100}%`, `#090A0E` unplayable dark base, bright interactive clip blocks at `[match_start_sec, match_end_sec]` with shaded trimmed-out rough-cut margins, amber left/right pointer-drag trim handles (committing `update_clip` on pointerup), checkboxes, event icons positioned by `offset_in_clip_sec`, white vertical playhead, and adaptive `0m / 5m / ...` ruler ticks.

- [ ] **Step 4: Run tests & typecheck to verify they pass**

Run: `pnpm test && pnpm exec tsc --noEmit`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib/timelineMath.ts src/lib/__tests__ src/components/ClipActionBar.tsx src/components/VideoStage.tsx src/components/SparseTimeline.tsx src/components/__tests__ src/App.tsx
git commit -m "feat: implement VideoStage watermark preview and Outplayed sparse timeline"
```

---

### Task 11: `MontageView` (`合集`), `FoldersView` (`文件夹`), `SettingsModal` & `ExportProgressModal`

**Files:**
- Create: `src/components/MontageView.tsx`
- Create: `src/components/FoldersView.tsx`
- Create: `src/components/SettingsModal.tsx`
- Create: `src/components/ExportProgressModal.tsx`
- Modify: `src/App.tsx` (connect `montage` / `folders` views, `SettingsModal`, `ExportProgressModal`, and toast warnings)
- Test: `src/components/__tests__/SettingsAndMontage.test.tsx`

**Interfaces:**
- Consumes: All IPC helpers (`src/lib/ipc.ts`), `useAppStore`, `VideoStage`.
- Produces: Complete end-to-end UI for cross-match montages, Explorer/exported-video browser, settings (including custom text/image watermark & portable asset copy), and cancellable export progress modal.

- [ ] **Step 1: Write failing tests for Settings watermark controls & Montage queue isolation**

In `src/components/__tests__/SettingsAndMontage.test.tsx`:
- Test switching watermark mode between `文字水印` and `图片水印` renders the corresponding fields (text/font-size/color vs image picker/scale%), updates opacity slider, and invokes `save_app_config` with matching `WatermarkConfig`.
- Test adding two clips from different matches in `MontageView`, reordering them, adjusting clip 1's local trim, and clicking `合成导出合集 MP4` calls `save_montage_draft` (NOT `update_clip`) and `start_export` with segments in the reordered sequence.

- [ ] **Step 2: Run tests to verify they fail**

Run: `pnpm test src/components/__tests__/SettingsAndMontage.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `MontageView`, `FoldersView`, `SettingsModal`, `ExportProgressModal`**

- `MontageView`: Left/top browser of all matches with `仅看收藏 ☆` filter chip and `+ 加入合集` per clip; right/bottom ordered queue showing sequence index, match badge, local trim start/end sliders (clamped to `[0, clip.duration_sec]`, saved to `_montage_draft.json`), move up/down/remove buttons, inline `VideoStage` preview of active queue item, and `合成导出合集 MP4` CTA.
- `FoldersView`: 3 quick-action cards (`打开素材文件夹`, `打开导出文件夹`, `打开缓存文件夹` via `open_folder`) + grid/list of exported MP4s from `list_exported_videos()` with file size, timestamp, inline preview modal, and `在文件夹中显示`.
- `SettingsModal`: Clean 4-tab modal matching dark amber theme:
  1. **存储路径**：`cache_dir`, `clips_dir`, `export_dir`, optional `pubg_demos_dir` (all with Tauri folder picker + reset-to-portable button), `粗剪成功后自动删除缓存原片`, `无事件对局自动删缓存`.
  2. **事件与粗剪**：5 event rows (`knockout`/`kill`/`knocked`/`death`/`manual`) with toggle + `前 [s]` + `后 [s]`, `相邻事件自动合并间隔 (merge_gap_sec)`, `默认精剪保留 前/后`.
  3. **录制与热键**：`自动检测 PUBG 启停录屏`, `捕获模式 (游戏捕获 / 显示器捕获)`, `录制分辨率 (1080p60 / 原生最高1440p60)`, `录制麦克风`, `手动标记热键 (默认 F8)`, `单段最长缓存保护 (45分钟)`, optional `玩家昵称兜底`.
  4. **自定义水印**：Enable toggle, `文字水印` / `图片水印` switch, text input / font size / hex color OR image file picker (with checkbox `复制到便携目录 ./assets/` calling `copy_watermark_to_portable`) / width scale `%`, 4-corner position grid (`左上/右上/左下/右下`), `margin_x`/`margin_y`, opacity slider `0–100%`, and live mini 16:9 watermark preview card.
- `ExportProgressModal`: Subscribes to `export-progress` / `export-finished`, shows percentage bar, current/total seconds, `取消导出` button calling `cancel_export`, and `打开导出文件夹` button when complete.

- [ ] **Step 4: Run full frontend tests & production build**

Run: `pnpm test && pnpm build`
Expected: PASS (all Vitest suites pass, Vite production bundle emits to `dist/` with 0 errors).

- [ ] **Step 5: Commit**

```bash
git add src/
git commit -m "feat: add MontageView, FoldersView, SettingsModal with custom watermark, and export modal"
```

---

### Task 12: Portable OBS `30.2.3` Templates, Windows Packager & GitHub Actions CI

**Files:**
- Create: `obs-templates/portable_mode.txt`
- Create: `obs-templates/global.ini`
- Create: `obs-templates/obs-websocket-config.json`
- Create: `obs-templates/scene-template.json`
- Create: `scripts/package-portable.ps1`
- Create: `.github/workflows/build-windows.yml`
- Create: `README.md`

**Interfaces:**
- Consumes: `src-tauri` release binary (`target/release/PUBGAutoRec.exe`), `obs_controller.rs` expected directory layout (`obs-portable/bin/64bit/obs64.exe`, `obs-portable/config/obs-studio/basic/profiles/PUBGAutoRec/basic.ini`, `obs-portable/config/obs-studio/basic/scenes/PUBGAutoRec.json`, `obs-portable/config/obs-studio/plugin_config/obs-websocket/config.json`, `bin/ffmpeg.exe`).
- Produces: Reproducible `PUBGAutoRec-alpha0.1-win-x64-portable.zip` (~110–140 MB) built automatically on GitHub Actions `windows-latest`.

- [ ] **Step 1: Create slimmed OBS `30.2.3` portable templates**

Write `obs-templates/`:
- `portable_mode.txt`: empty marker file.
- `global.ini`: sets `Profile=PUBGAutoRec`, `SceneCollection=PUBGAutoRec`, `FirstRun=true`, `EnableAutoUpdates=false`, `MinimizeToTray=true`.
- `obs-websocket-config.json`: `{ "server_enabled": true, "server_port": 44551, "auth_required": false, "alerts_enabled": false }`.
- `scene-template.json`: clean OBS scene JSON matching `obs_controller::render_scene_json`.

- [ ] **Step 2: Write `scripts/package-portable.ps1`**

Implement PowerShell script accepting `-Version "alpha0.1"` and `-OutputZip "PUBGAutoRec-alpha0.1-win-x64-portable.zip"` (defaulting to `alpha0.1`):
1. Verifies `target/release/pubgautorec.exe` (or `src-tauri/target/release/pubgautorec.exe`) exists and copies it to `dist-portable/PUBGAutoRec.exe`.
2. Downloads official `OBS-Studio-30.2.3-Windows.zip` from GitHub releases (cached in temp dir), extracts into `dist-portable/obs-portable/`, and strips heavy unused components: `obs-plugins/64bit/obs-browser*`, `libcef.dll`, `chrome_elf.dll`, `icudtl.dat`, `v8_context_snapshot.bin`, `obs-virtualcam*`, `win-dshow*`, `obs-vst*`, `obs-transitions*`, `obs-filters*` (except essentials), and locales other than `en-US.ini` / `zh-CN.ini`.
3. Copies `obs-templates/*` into `dist-portable/obs-portable/` config paths.
4. Downloads Gyan `ffmpeg-release-essentials.zip` and extracts only `bin/ffmpeg.exe` into `dist-portable/bin/ffmpeg.exe`.
5. Creates `PUBGAutoRec-$Version-win-x64-portable.zip` (default `PUBGAutoRec-alpha0.1-win-x64-portable.zip`) via `Compress-Archive` and prints final MB size (asserting < 180 MB sanity guard).

- [ ] **Step 3: Write `.github/workflows/build-windows.yml` and concise `README.md`**

Workflow jobs:
1. `test` (`ubuntu-latest`): `cargo test -p pubgautorec-core` + `pnpm install --frozen-lockfile && pnpm test && pnpm build`.
2. `build-windows-portable` (`windows-latest`, needs `test`): installs Rust + Node 22 + pnpm, runs `cargo test --workspace`, runs `pnpm tauri build --no-bundle`, executes `pwsh scripts/package-portable.ps1 -Version alpha0.1`, and uploads `PUBGAutoRec-alpha0.1-win-x64-portable.zip` as a workflow artifact (and attaches to GitHub Releases on `v*` / `alpha*` tags).

- [ ] **Step 4: Validate YAML/JSON templates & run full local verification suite**

Run:
```bash
jq . obs-templates/obs-websocket-config.json obs-templates/scene-template.json > /dev/null
cargo test -p pubgautorec-core
pnpm test && pnpm build
```
Expected: All JSON templates valid, all Rust core tests PASS, all Vitest tests PASS, frontend builds cleanly.

- [ ] **Step 5: Commit**

```bash
git add obs-templates scripts/package-portable.ps1 .github/workflows/build-windows.yml README.md
git commit -m "chore: add OBS 30.2.3 portable templates, packager script, and Windows CI workflow"
```
