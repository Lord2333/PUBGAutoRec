# PUBGAutoRec (`alpha0.3`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `PUBGAutoRec alpha0.3` (`0.3.0-alpha.3`) on top of `Lord2333/PUBGAutoRec` `alpha0.2`, fixing OBS black-screen capture and post-match rough-cut races, adding PUBG Replay (`bUseClientReplay`) startup auto-check/auto-enable, Windows system tray residency, independent desktop/mic device selection, multi-track recording & export track exclusion, persisted Library rough-cut queue UI, and Approach A mirror-aware self-updater.

**Architecture:** All new core logic (`pubg_settings.rs`, `rough_cut_queue.rs`, `updater.rs`, extended `obs_controller.rs`, `ffmpeg.rs`, `recorder_loop.rs`) lives in platform-testable `crates/pubgautorec-core` with trait-injected I/O (`ObsClient`, `SystemEnv`) so Ubuntu CI verifies every branch deterministically. `src-tauri` adds a focused `tray.rs` module and orchestrates startup `--cleanup-old`, PUBG replay check, silent update check, managed portable OBS restart/shutdown, and full-workload exit confirmation. The React + Zustand frontend surfaces TopBar PUBG status, LeftRail/About update red dots, persisted rough-cut queue progress, PUBG replay alert modal, audio device pickers, and per-export audio track exclusion.

**Tech Stack:** Rust (2021, workspace `0.3.0-alpha.3`, `reqwest 0.12` `rustls-tls`, `semver 1`, `sha2`, `tokio-tungstenite`, `sysinfo`), Tauri v2 (`protocol-asset`, `tray-icon`), React 19 + TypeScript + Zustand 5 + Vitest + Testing Library, OBS Studio `30.2.3` (`obs-websocket` v5), FFmpeg, PowerShell + GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-28-pubgautorec-alpha0.3-design.md`

---

## Global Constraints

- **Version sync (`alpha0.3` / `0.3.0-alpha.3`):** Update `APP_DISPLAY_VERSION = "alpha0.3"` and `APP_SEMVER = "0.3.0-alpha.3"` across workspace `Cargo.toml`, `crates/pubgautorec-core/src/lib.rs`, `package.json`, `src-tauri/tauri.conf.json` (window title `"PUBGAutoRec alpha0.3"`), `plugins/*/plugin.json`, `.github/workflows/build-windows.yml`, `CHANGELOG.md`, and `README.md`.
- **Backward compatibility (`#[serde(default)]`):** Every new field on `AppConfig` and `MatchClip` must deserialize cleanly from existing `alpha0.1`/`alpha0.2` `config.json` and `events.json` without migration failure.
- **OBS `encode_dstr` escaping:** `PUBG_OBS_WINDOW` MUST be `"PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe"` (`#` → `#22`, `:` → `#3A`) in both `obs_controller.rs` and `obs-templates/scene-template.json`.
- **No destructive edits to `GameUserSettings.ini` or running-game writes:** Never re-serialize PUBG's `GameUserSettings.ini` with a generic INI crate; never write to it while `TslGame.exe` is running; preserve UTF-8/UTF-8-BOM/UTF-16LE-BOM, CRLF/LF, repeated keys, and read-only attribute (backing up `.pubgautorec.bak` once).
- **OBS runtime ownership boundary:** Never overwrite `basic.ini` or `PUBGAutoRec.json` while managed portable `obs64.exe` is running; never mutate scenes or terminate external bring-your-own OBS (`collection != "PUBGAutoRec"`).
- **Zero-brick Approach A updater & offline safety:** Host `latest.json` on floating non-prerelease tag `latest-manifest` (`https://github.com/Lord2333/PUBGAutoRec/releases/download/latest-manifest/latest.json`); enforce SHA-256 verification before launching `PUBGAutoRec_<ver>.exe`; delete the old `.exe` ONLY after the new `.exe` starts up (`--cleanup-old`), strictly confined inside `app_root`; swallow offline/timeout errors silently on startup auto-check.
- **Rough-cut cache safety invariant:** Never delete a raw cache video unless all planned rough-cut clips and `events.json` are verified non-empty with zero out-of-range events; persist failure reasons and retry context in `<cache_dir>/_rough_cut_queue.json`.

## Review Focus

1. **UTF-16LE BOM + Read-Only PUBG `GameUserSettings.ini` with repeated keys (`PreloadingMaps`) & huge `CustomInputSettins`:** Must surgically replace only `bUseClientReplay=...`, keep all other bytes/encoding/line-endings intact, create `.pubgautorec.bak`, and restore the read-only bit (pinned in Task 2).
2. **Legacy single-track (`alpha0.1`/`alpha0.2`) clips exported with `ExcludeMic` or `GameOnly`:** Missing `0:a:1`/`0:a:3` must automatically fall back to `0:a:0` with a user-facing warning instead of crashing FFmpeg (pinned in Task 4).
3. **`StopRecord` MP4 `moov` write lag + PUBG exiting before `Demos` flushes:** Must wait for file-size stability + valid `probe_media_info` before rough-cutting, hold a 15-second `pending_tail_recording` slot on PUBG exit to pair late Demos, and recover interrupted `_rough_cut_queue.json` jobs on startup (pinned in Task 5).
4. **Malformed/traversal `--cleanup-old` path or SHA-256 mismatch during Approach A self-update:** Must refuse to delete anything outside `app_root`, non-`.exe`, or `current_exe()`, and must delete `.part` on hash mismatch without touching existing executables (pinned in Task 6).
5. **External bring-your-own OBS (`lite` user) vs Managed Portable OBS during config save or exit:** Structural config changes or Tray `退出` must gracefully close/restart ONLY managed portable `obs64.exe` and never modify or kill an external OBS with a different scene collection (pinned in Task 3 & Task 7).

---

## File Map

| Area | Create | Modify |
| :--- | :--- | :--- |
| Version & Schemas | — | `Cargo.toml`, `crates/pubgautorec-core/Cargo.toml`, `src-tauri/Cargo.toml`, `package.json`, `src-tauri/tauri.conf.json`, `plugins/*/plugin.json`, `crates/pubgautorec-core/src/{lib.rs,config.rs,library.rs}` |
| PUBG Replay Check | `crates/pubgautorec-core/src/pubg_settings.rs` | `crates/pubgautorec-core/src/lib.rs` |
| OBS Fix & Audio | — | `crates/pubgautorec-core/src/obs_controller.rs`, `obs-templates/scene-template.json` |
| FFmpeg Multi-Track | — | `crates/pubgautorec-core/src/ffmpeg.rs` |
| Rough-Cut Queue & Loop | `crates/pubgautorec-core/src/rough_cut_queue.rs` | `crates/pubgautorec-core/src/{lib.rs,recorder_loop.rs}` |
| Self-Updater Core | `crates/pubgautorec-core/src/updater.rs` | `crates/pubgautorec-core/src/lib.rs` |
| Tauri Tray & IPC | `src-tauri/src/tray.rs` | `src-tauri/src/{commands.rs,lib.rs,main.rs}` |
| Frontend IPC & Store | — | `src/types/ipc.ts`, `src/lib/ipc.ts`, `src/store/useAppStore.ts`, `src/store/__tests__/useAppStore.test.ts` |
| Frontend Workbench | `src/components/{RoughCutQueuePanel.tsx,PubgReplayAlertModal.tsx}` | `src/components/{TopBar.tsx,LeftRail.tsx,ClipActionBar.tsx,MontageView.tsx}`, `src/App.tsx`, `src/components/__tests__/Alpha03Workbench.test.tsx` |
| Frontend Settings | — | `src/components/SettingsModal.tsx`, `src/components/__tests__/SettingsAndMontage.test.tsx` |
| Packaging & Release CI | — | `scripts/package-portable.ps1`, `.github/workflows/build-windows.yml`, `CHANGELOG.md`, `README.md` |

---

### Task 1: Version Sync (`alpha0.3` / `0.3.0-alpha.3`) & Backward-Compatible Config/Manifest Schemas

**Files:**
- Modify: `Cargo.toml:10-14`
- Modify: `crates/pubgautorec-core/Cargo.toml:6-24`
- Modify: `src-tauri/Cargo.toml:12-26`
- Modify: `package.json:1-6`
- Modify: `src-tauri/tauri.conf.json:1-16`
- Modify: `plugins/webdav/plugin.json`, `plugins/pan115/plugin.json`, `plugins/bilibili/plugin.json`, `plugins/douyin-assist/plugin.json`
- Modify: `crates/pubgautorec-core/src/lib.rs`
- Modify: `crates/pubgautorec-core/src/config.rs:117-220`
- Modify: `crates/pubgautorec-core/src/library.rs:32-105`

**Interfaces:**
- Consumes: Existing `AppConfig`, `CaptureMode`, `MatchClip` in `pubgautorec-core`.
- Produces:
  - `pub const APP_DISPLAY_VERSION: &str = "alpha0.3";`
  - `pub const APP_SEMVER: &str = "0.3.0-alpha.3";`
  - `CaptureMode::{Game, GameFullscreen, Display}` (`#[serde(rename_all = "snake_case")]`)
  - `ExportAudioMode::{All, ExcludeMic, GameOnly, Mute}` (`#[serde(rename_all = "snake_case")]`, default `All`)
  - `UpdateSource::{Github, Mirror}`, `MirrorPreset::{GhProxy, GhFast, Custom}`
  - `UpdaterConfig { auto_check_on_startup: bool, include_prerelease: bool, source: UpdateSource, mirror_preset: MirrorPreset, custom_mirror_url: String }`
  - `AppConfig` new defaulted fields: `close_to_tray: bool` (`true`), `auto_enable_pubg_replay: bool` (`true`), `desktop_audio_device_id: String` (`"default"`), `mic_audio_device_id: String` (`"default"`), `capture_pubg_audio_track: bool` (`false`), `default_export_audio_mode: ExportAudioMode` (`All`), `updater: UpdaterConfig`
  - `MatchClip` new defaulted fields: `audio_track_count: u8` (`1`), `audio_track_labels: Vec<String>` (`vec![]`)

- [ ] **Step 1: Write failing schema & version tests in `config.rs` and `library.rs`**

```rust
// crates/pubgautorec-core/src/config.rs (in #[cfg(test)])
#[test]
fn version_constants_match_alpha03_and_legacy_alpha02_config_deserializes() {
    assert_eq!(APP_DISPLAY_VERSION, "alpha0.3");
    assert_eq!(APP_SEMVER, "0.3.0-alpha.3");

    let legacy_json = r#"{
        "schema_version": 1,
        "capture_mode": "game",
        "obs_ws_port": 44551,
        "record_mic": true
    }"#;
    let cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
    assert!(cfg.close_to_tray);
    assert!(cfg.auto_enable_pubg_replay);
    assert_eq!(cfg.desktop_audio_device_id, "default");
    assert_eq!(cfg.mic_audio_device_id, "default");
    assert!(!cfg.capture_pubg_audio_track);
    assert_eq!(cfg.default_export_audio_mode, ExportAudioMode::All);
    assert!(cfg.updater.auto_check_on_startup);
    assert!(cfg.updater.include_prerelease);
    assert_eq!(cfg.updater.source, UpdateSource::Github);
    assert_eq!(cfg.updater.mirror_preset, MirrorPreset::GhProxy);

    let mode: CaptureMode = serde_json::from_str("\"game_fullscreen\"").unwrap();
    assert_eq!(mode, CaptureMode::GameFullscreen);
}

// crates/pubgautorec-core/src/library.rs (in #[cfg(test)])
#[test]
fn legacy_match_clip_without_audio_track_fields_defaults_to_single_track() {
    let raw = r#"{
        "id": "clip_01", "file": "clip_01.mp4",
        "match_start_sec": 10.0, "match_end_sec": 50.0,
        "duration_sec": 40.0, "trim_start_sec": 5.0, "trim_end_sec": 35.0,
        "selected": true, "favorite": false, "events": []
    }"#;
    let clip: MatchClip = serde_json::from_str(raw).unwrap();
    assert_eq!(clip.audio_track_count, 1);
    assert!(clip.audio_track_labels.is_empty());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core version_constants_match_alpha03 legacy_match_clip_without_audio_track`
Expected: FAIL (compile error: missing fields/types and old version string).

- [ ] **Step 3: Bump versions, add Cargo dependencies, and extend `AppConfig` & `MatchClip`**

1. Set workspace version `0.3.0-alpha.3` in `Cargo.toml`, `package.json`, `src-tauri/tauri.conf.json` (and window title `"PUBGAutoRec alpha0.3"`), and all 4 `plugins/*/plugin.json`.
2. In `crates/pubgautorec-core/Cargo.toml`, add `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls", "json", "stream"] }` and `semver = "1"`.
3. In `src-tauri/Cargo.toml`, update `tauri = { version = "2", features = ["protocol-asset", "tray-icon"] }`.
4. Update `APP_DISPLAY_VERSION` / `APP_SEMVER` in `crates/pubgautorec-core/src/lib.rs`.
5. Implement the enums/structs and `#[serde(default)]` fields in `config.rs` and `library.rs` (add `default_audio_track_count() -> u8 { 1 }` and populate defaults in `From<PlannedClip> for MatchClip`).

- [ ] **Step 4: Run workspace tests to verify they pass**

Run: `cargo test -p pubgautorec-core`
Expected: PASS (all existing + new schema tests pass).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/pubgautorec-core/ src-tauri/Cargo.toml src-tauri/tauri.conf.json package.json plugins/*/plugin.json
git commit -m "feat(core): bump version to alpha0.3 and extend config/clip schemas"
```

---

### Task 2: PUBG Replay (`bUseClientReplay`) Startup Check & Surgical INI Patcher

**Files:**
- Create: `crates/pubgautorec-core/src/pubg_settings.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod pubg_settings;`)

**Interfaces:**
- Consumes: `crate::AppError`.
- Produces:
  - `pub enum PubgReplayCheckStatus { Enabled, AutoEnabled, DisabledWhileRunning, Disabled, NotConfigured, FileNotFound, Error }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct PubgReplayCheckResult { pub status: PubgReplayCheckStatus, pub ini_path: String, pub was_readonly_restored: bool, pub message: String }`
  - `pub fn resolve_pubg_settings_path(demos_dir: Option<&Path>, local_app_data: Option<&Path>) -> Option<PathBuf>`
  - `pub fn inspect_pubg_replay_setting(ini_path: &Path) -> Result<Option<bool>, AppError>`
  - `pub fn enable_pubg_replay_setting(ini_path: &Path, force_insert_if_missing: bool) -> Result<bool /* was_readonly_restored */, AppError>`
  - `pub fn check_and_fix_pubg_replay_on_startup(ini_path: Option<&Path>, pubg_running: bool, auto_enable: bool, force_insert_if_missing: bool) -> PubgReplayCheckResult`

- [ ] **Step 1: Write failing unit tests covering UTF-16LE BOM, read-only lock, repeated UE4 keys, running-game guard, and duplicate keys**

```rust
// crates/pubgautorec-core/src/pubg_settings.rs (in #[cfg(test)])
#[test]
fn derives_settings_ini_from_custom_demos_dir_or_local_app_data() {
    let demos = Path::new("/tmp/TslGame/Saved/Demos");
    assert_eq!(
        resolve_pubg_settings_path(Some(demos), None).unwrap(),
        PathBuf::from("/tmp/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini")
    );
    let local = Path::new("/tmp/LocalAppData");
    assert_eq!(
        resolve_pubg_settings_path(None, Some(local)).unwrap(),
        PathBuf::from("/tmp/LocalAppData/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini")
    );
}

#[test]
fn surgical_patch_preserves_utf16le_bom_crlf_repeated_keys_readonly_and_creates_bak() {
    let dir = tempfile::tempdir().unwrap();
    let ini = dir.path().join("GameUserSettings.ini");
    let raw_text = concat!(
        "[/Script/TslGame.TslGameUserSettings]\r\n",
        "CustomInputSettins=(ActionKeyList=((ActionName=\"Jump\",Keys=((Key=SpaceBar)))))\r\n",
        "bUseClientReplay=False\r\n",
        "PreloadingMaps=Level_1-1\r\n",
        "PreloadingMaps=Level_1-2\r\n",
        "bUseClientReplay=False\r\n",
    );
    let mut bytes = vec![0xFFu8, 0xFE];
    for u in raw_text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&ini, &bytes).unwrap();
    let mut perms = std::fs::metadata(&ini).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&ini, perms).unwrap();

    let res = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, false);
    assert_eq!(res.status, PubgReplayCheckStatus::AutoEnabled);
    assert!(res.was_readonly_restored);
    assert!(std::fs::metadata(&ini).unwrap().permissions().readonly());
    assert!(dir.path().join("GameUserSettings.ini.pubgautorec.bak").is_file());

    let updated = std::fs::read(&ini).unwrap();
    assert_eq!(&updated[..2], &[0xFF, 0xFE]); // UTF-16LE BOM preserved
    let units: Vec<u16> = updated[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let decoded = String::from_utf16(&units).unwrap();
    assert!(decoded.contains("CustomInputSettins=(ActionKeyList=((ActionName=\"Jump\",Keys=((Key=SpaceBar)))))"));
    assert_eq!(decoded.matches("PreloadingMaps=").count(), 2);
    assert_eq!(decoded.matches("bUseClientReplay=True").count(), 2);
    assert!(!decoded.contains("bUseClientReplay=False"));
    assert!(decoded.contains("\r\n"));
}

#[test]
fn never_writes_ini_while_pubg_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let ini = dir.path().join("GameUserSettings.ini");
    let orig = "[/Script/TslGame.TslGameUserSettings]\r\nbUseClientReplay=False\r\n";
    std::fs::write(&ini, orig).unwrap();

    let res = check_and_fix_pubg_replay_on_startup(Some(&ini), true, true, false);
    assert_eq!(res.status, PubgReplayCheckStatus::DisabledWhileRunning);
    assert_eq!(std::fs::read_to_string(&ini).unwrap(), orig);
}

#[test]
fn force_insert_appends_key_inside_tsl_section_when_missing() {
    let dir = tempfile::tempdir().unwrap();
    let ini = dir.path().join("GameUserSettings.ini");
    std::fs::write(&ini, "[/Script/TslGame.TslGameUserSettings]\nGamma=100.0\n\n[Other]\nA=1\n").unwrap();

    assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), None);
    let res = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, false);
    assert_eq!(res.status, PubgReplayCheckStatus::NotConfigured);

    let res_force = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, true);
    assert_eq!(res_force.status, PubgReplayCheckStatus::AutoEnabled);
    assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(true));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pubgautorec-core pubg_settings`
Expected: FAIL (module not found).

- [ ] **Step 3: Implement `crates/pubgautorec-core/src/pubg_settings.rs`**

Implementation requirements:
- Detect encoding from leading bytes (`Utf16LeBom`, `Utf8Bom`, `Utf8`) and line ending (`\r\n` if present else `\n`).
- Track active `[section]` header case-insensitively; target section matches `/Script/TslGame.TslGameUserSettings` or `TslGameUserSettings`.
- On `enable_pubg_replay_setting`:
  1. Replace every `bUseClientReplay=...` line in the target section with `bUseClientReplay=True` (if none found and `force_insert_if_missing`, insert `bUseClientReplay=True` right before the next `[section]` header or EOF).
  2. Write raw original bytes to `<ini_path>.pubgautorec.bak` only if the `.bak` file does not already exist.
  3. Record `was_readonly = fs::metadata(ini_path)?.permissions().readonly()`. Write patched bytes to `<ini_path>.pubgautorec.tmp`. If `was_readonly`, temporarily clear read-only on `ini_path`. Rename `.tmp` over `ini_path` (fallback to `fs::write` + delete `.tmp` if rename returns an error), then restore read-only when `was_readonly` was `true`.
- On `check_and_fix_pubg_replay_on_startup`: return `FileNotFound` silently if file missing; `DisabledWhileRunning` if `Some(false)` and `pubg_running == true`; `Disabled` if `Some(false)` and `!auto_enable`; `AutoEnabled` after surgical write; `Enabled` if `Some(true)`. Populate clear Chinese `message` strings matching Spec §5.6.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core pubg_settings`
Expected: PASS (4/4 tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/pubg_settings.rs crates/pubgautorec-core/src/lib.rs
git commit -m "feat(core): add PUBG GameUserSettings replay auto-check and surgical patcher"
```

---

### Task 3: OBS Black-Screen Root-Cause Fix, Managed Ownership Boundary, Audio Device Enumeration & Multi-Track Recording

**Files:**
- Modify: `crates/pubgautorec-core/src/obs_controller.rs`
- Modify: `obs-templates/scene-template.json`

**Interfaces:**
- Consumes: `AppConfig`, `CaptureMode`, `DisplaySize`, `RecordResolution` from Task 1.
- Produces:
  - `pub const PUBG_OBS_WINDOW: &str = "PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe";`
  - `pub const OBS_GAME_CAPTURE_NAME: &str = "PUBG Game Capture";`
  - `pub const OBS_DISPLAY_CAPTURE_NAME: &str = "PUBG Display Capture";`
  - `pub const OBS_PUBG_AUDIO_NAME: &str = "PUBG Game Audio";`
  - `pub struct ObsAudioDevice { pub id: String, pub name: String }`
  - `pub struct ObsAudioDevices { pub desktop: Vec<ObsAudioDevice>, pub mic: Vec<ObsAudioDevice> }`
  - `pub fn render_scene_json(display: DisplaySize, config: &AppConfig) -> String`
  - `pub fn obs_config_requires_restart(prev: &AppConfig, next: &AppConfig) -> bool`
  - `pub fn parse_obs_property_items(payload: &serde_json::Value) -> Vec<ObsAudioDevice>`
  - `pub fn resolve_fallback_device_id(saved_id: &str, available: &[ObsAudioDevice]) -> (String, bool /* fell_back */)`
  - `pub fn ensure_obs_running(obs_root: &Path) -> Result<Option<u32>, AppError>` (returns spawned PID on Windows so caller tracks managed portable OBS; `Ok(None)` when absent or non-Windows)
  - `pub fn terminate_managed_obs(pid: u32, wait_timeout: Duration) -> bool` (graceful `WM_CLOSE` on Windows + wait up to `wait_timeout`, no-op on non-Windows)
  - Extended `ObsClient` trait methods:
    - `async fn current_scene_collection(&self) -> Result<String, AppError>`
    - `async fn list_audio_devices(&self) -> Result<ObsAudioDevices, AppError>`
    - `async fn set_audio_device(&self, input_name: &str, device_id: &str) -> Result<(), AppError>`
    - `async fn apply_capture_mode(&self, mode: CaptureMode) -> Result<(), AppError>`

- [ ] **Step 1: Write failing tests in `obs_controller.rs` for `#3A` escape, bounds, multi-track `RecTracks`/`mixers`, restart detection, device fallback, and external OBS guard**

```rust
#[test]
fn render_scene_json_escapes_pubg_colon_sets_bounds_and_multi_track_mixers() {
    let mut cfg = AppConfig::default();
    cfg.desktop_audio_device_id = "{0.0.0.00000000}.{desktop-guid}".into();
    cfg.mic_audio_device_id = "{0.0.1.00000000}.{mic-guid}".into();
    cfg.capture_pubg_audio_track = true;
    let display = DisplaySize { width: 2560, height: 1440 };

    let raw = render_scene_json(display, &cfg);
    let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let sources = doc["sources"].as_array().unwrap();

    let gc = sources.iter().find(|s| s["name"] == OBS_GAME_CAPTURE_NAME).unwrap();
    assert_eq!(gc["settings"]["window"], PUBG_OBS_WINDOW);
    assert_eq!(gc["settings"]["capture_mode"], "window");

    assert!(sources.iter().any(|s| s["name"] == OBS_DISPLAY_CAPTURE_NAME && s["id"] == "monitor_capture"));

    let desktop = sources.iter().find(|s| s["name"] == OBS_DESKTOP_AUDIO_NAME).unwrap();
    assert_eq!(desktop["mixers"], 3); // Track 1 + Track 2
    assert_eq!(desktop["settings"]["device_id"], cfg.desktop_audio_device_id);

    let mic = sources.iter().find(|s| s["name"] == OBS_MIC_INPUT_NAME).unwrap();
    assert_eq!(mic["mixers"], 5); // Track 1 + Track 3
    assert_eq!(mic["settings"]["device_id"], cfg.mic_audio_device_id);

    let game_audio = sources.iter().find(|s| s["name"] == OBS_PUBG_AUDIO_NAME).unwrap();
    assert_eq!(game_audio["id"], "wasapi_process_output_capture");
    assert_eq!(game_audio["settings"]["window"], PUBG_OBS_WINDOW);
    assert_eq!(game_audio["mixers"], 8); // Track 4 ONLY (never Track 1!)

    let scene = sources.iter().find(|s| s["name"] == OBS_SCENE_NAME).unwrap();
    let gc_item = scene["settings"]["items"].as_array().unwrap().iter()
        .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME).unwrap();
    assert_eq!(gc_item["bounds_type"], 2);
    assert_eq!(gc_item["bounds"]["x"], 2560.0);
    assert_eq!(gc_item["bounds"]["y"], 1440.0);
}

#[test]
fn render_basic_ini_sets_rec_tracks_7_or_15_and_tracks_bitrates() {
    let mut cfg = AppConfig::default();
    let ini_3 = render_basic_ini(DisplaySize::default(), &cfg, ObsEncoder::JimNvenc, Path::new("./cache"));
    assert!(ini_3.contains("RecTracks=7"));
    assert!(ini_3.contains("Track2Bitrate=192"));
    assert!(ini_3.contains("Track3Bitrate=192"));

    cfg.capture_pubg_audio_track = true;
    let ini_4 = render_basic_ini(DisplaySize::default(), &cfg, ObsEncoder::JimNvenc, Path::new("./cache"));
    assert!(ini_4.contains("RecTracks=15"));
    assert!(ini_4.contains("Track4Bitrate=192"));
}

#[test]
fn restart_detection_distinguishes_hot_ws_settings_from_structural_settings() {
    let a = AppConfig::default();
    let mut hot = a.clone();
    hot.capture_mode = CaptureMode::Display;
    hot.desktop_audio_device_id = "dev2".into();
    hot.mic_audio_device_id = "mic2".into();
    hot.record_mic = false;
    assert!(!obs_config_requires_restart(&a, &hot));

    let mut structural = a.clone();
    structural.capture_pubg_audio_track = true;
    assert!(obs_config_requires_restart(&a, &structural));

    let mut fps_change = a.clone();
    fps_change.record_fps = 30;
    assert!(obs_config_requires_restart(&a, &fps_change));
}

#[test]
fn parse_obs_audio_property_items_and_fallback_missing_device_id() {
    let payload = serde_json::json!({
        "propertyItems": [
            { "itemName": "Default", "itemValue": "default" },
            { "itemName": "Voicemeeter Input (VB-Audio)", "itemValue": "{guid-vm}" }
        ]
    });
    let devices = parse_obs_property_items(&payload);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[1].id, "{guid-vm}");

    assert_eq!(resolve_fallback_device_id("{guid-vm}", &devices), ("{guid-vm}".into(), false));
    assert_eq!(resolve_fallback_device_id("{gone-netcafe-id}", &devices), ("default".into(), true));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core obs_controller`
Expected: FAIL (compile errors for missing constants/functions/signatures).

- [ ] **Step 3: Implement OBS fixes, multi-track config, device WS queries, and Windows `WM_CLOSE` termination**

1. Update `obs-templates/scene-template.json` to use `PUBG#3A BATTLEGROUNDS:UnrealWindow:TslGame.exe`, `mixers: 3` on `Desktop Audio`, `mixers: 5` on `Mic/Aux`, and include `PUBG Display Capture` (`visible: false`).
2. In `render_basic_ini`: set `RecTracks=7` (`15` when `config.capture_pubg_audio_track`), plus `Track1..4Bitrate=192` and descriptive `Track1..4Name`.
3. In `render_scene_json(display, config)`:
   - Always include both `PUBG Game Capture` (`game_capture`, `capture_mode` `"window"` for `Game` or `"any_fullscreen"` for `GameFullscreen`, `window: PUBG_OBS_WINDOW`, `priority: 2`) AND `PUBG Display Capture` (`monitor_capture`, `method: 0`, `monitor: 0`), setting scene item `visible` according to `config.capture_mode` and writing `bounds_type: 2`, `bounds_align: 0`, `bounds: { x: base_cx, y: base_cy }`, `align: 5` on both items.
   - Set `Desktop Audio` `device_id` + `mixers: 3`; `Mic/Aux` `device_id` + `mixers: 5`; conditionally include `PUBG Game Audio` (`wasapi_process_output_capture`, `window: PUBG_OBS_WINDOW`, `mixers: 8`) when `config.capture_pubg_audio_track == true`.
4. Implement `ObsWsClient` methods via obs-websocket v5:
   - `current_scene_collection`: `GetSceneCollectionList` → `currentSceneCollectionName`.
   - `list_audio_devices`: `GetInputPropertiesListPropertyItems` for `OBS_DESKTOP_AUDIO_NAME` & `OBS_MIC_INPUT_NAME` (`propertyName: "device_id"`).
   - `set_audio_device`: `SetInputSettings` (`{ inputName, inputSettings: { device_id }, overlay: true }`).
   - `apply_capture_mode`: look up `GetSceneItemId` for `OBS_GAME_CAPTURE_NAME` & `OBS_DISPLAY_CAPTURE_NAME` in `OBS_SCENE_NAME`, update `PUBG Game Capture` settings (`capture_mode: "window"` or `"any_fullscreen"`, `window: PUBG_OBS_WINDOW`), and toggle `SetSceneItemEnabled`.
5. Update `ensure_obs_running` to return `Ok(Some(child.id()))` on Windows, and implement `terminate_managed_obs` using `windows-sys` (`EnumWindows` / `GetWindowThreadProcessId` / `PostMessageW(hwnd, WM_CLOSE, 0, 0)` + poll `OpenProcess`/`WaitForSingleObject` up to `wait_timeout`; add `Win32_UI_WindowsAndMessaging` feature to `windows-sys` in `crates/pubgautorec-core/Cargo.toml`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core obs_controller`
Expected: PASS (all existing + new `obs_controller` tests pass; update any mock `ObsClient` in `recorder_loop.rs` tests to stub the new trait methods).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/Cargo.toml crates/pubgautorec-core/src/obs_controller.rs crates/pubgautorec-core/src/recorder_loop.rs obs-templates/scene-template.json
git commit -m "fix(obs): escape PUBG window colon, restore bounds, add multi-track & audio device APIs"
```

---

### Task 4: FFmpeg Multi-Track Preservation in Rough-Cut & Track Exclusion in Export

**Files:**
- Modify: `crates/pubgautorec-core/src/ffmpeg.rs`

**Interfaces:**
- Consumes: `ExportAudioMode`, `WatermarkConfig` from `crate::config`.
- Produces:
  - `pub struct MediaInfo { pub duration_sec: f64, pub audio_stream_count: u8 }`
  - `pub fn parse_probe_stderr_info(stderr: &str) -> Result<MediaInfo, AppError>`
  - `pub fn probe_media_streams(ffmpeg_bin: &Path, media_path: &Path) -> Result<MediaInfo, AppError>`
  - `ExportSegment { pub clip_path: PathBuf, pub trim_start_sec: f64, pub trim_end_sec: f64, pub has_audio: bool, pub audio_stream_count: u8 }`
  - `pub struct ExportCommandPlan { pub args: Vec<String>, pub fallback_warnings: Vec<String> }`
  - `pub fn build_rough_cut_args(input: &Path, start_sec: f64, end_sec: f64, output: &Path) -> Vec<String>` (now includes `-map 0:v:0 -map 0:a?`)
  - `pub fn build_export_args(segments: &[ExportSegment], watermark: &WatermarkConfig, resolved_font: Option<&Path>, resolved_watermark_image: Option<&Path>, encoder: VideoEncoder, audio_mode: ExportAudioMode, output: &Path) -> Result<ExportCommandPlan, AppError>`
  - Updated `run_export` accepting `audio_mode: ExportAudioMode` and returning `Result<Vec<String> /* fallback_warnings */, AppError>` (or taking `ExportCommandPlan`).

- [ ] **Step 1: Write failing tests in `ffmpeg.rs` for multi-track rough-cut, stream counting, track selection, mute, and legacy single-track fallback**

```rust
#[test]
fn rough_cut_args_map_video_and_all_audio_streams() {
    let args = build_rough_cut_args(Path::new("in.mp4"), 10.0, 45.0, Path::new("out.mp4"));
    let joined = args.join(" ");
    assert!(joined.contains("-map 0:v:0 -map 0:a?"));
    assert!(joined.contains("-c copy"));
}

#[test]
fn parse_probe_stderr_info_counts_multiple_audio_streams() {
    let stderr = "  Duration: 00:05:12.50, start: 0.000000\n\
      Stream #0:0[0x1]: Video: h264\n\
      Stream #0:1[0x2]: Audio: aac, 48000 Hz, stereo\n\
      Stream #0:2[0x3]: Audio: aac, 48000 Hz, stereo\n\
      Stream #0:3[0x4]: Audio: aac, 48000 Hz, stereo\n";
    let info = parse_probe_stderr_info(stderr).unwrap();
    assert!((info.duration_sec - 312.5).abs() < 0.01);
    assert_eq!(info.audio_stream_count, 3);
}

#[test]
fn build_export_args_selects_track_for_exclude_mic_game_only_mute_and_legacy_fallback() {
    let seg_4 = ExportSegment {
        clip_path: PathBuf::from("c1.mp4"),
        trim_start_sec: 0.0,
        trim_end_sec: 5.0,
        has_audio: true,
        audio_stream_count: 4,
    };
    let wm = WatermarkConfig::default();

    // ExcludeMic -> 0:a:1
    let p_ex = build_export_args(&[seg_4.clone()], &wm, None, None, VideoEncoder::Libx264, ExportAudioMode::ExcludeMic, Path::new("o.mp4")).unwrap();
    assert!(p_ex.args.join(" ").contains("[0:a:1]atrim="));
    assert!(p_ex.fallback_warnings.is_empty());

    // GameOnly -> 0:a:3
    let p_game = build_export_args(&[seg_4.clone()], &wm, None, None, VideoEncoder::Libx264, ExportAudioMode::GameOnly, Path::new("o.mp4")).unwrap();
    assert!(p_game.args.join(" ").contains("[0:a:3]atrim="));
    assert!(p_game.fallback_warnings.is_empty());

    // Mute -> concat v=1:a=0 + -an
    let p_mute = build_export_args(&[seg_4], &wm, None, None, VideoEncoder::Libx264, ExportAudioMode::Mute, Path::new("o.mp4")).unwrap();
    let mute_joined = p_mute.args.join(" ");
    assert!(mute_joined.contains("concat=n=1:v=1:a=0[vcat]"));
    assert!(p_mute.args.contains(&"-an".to_string()));
    assert!(!mute_joined.contains("[acat]"));

    // Legacy 1-track clip with ExcludeMic -> falls back to 0:a:0 + warning (Review Focus #2)
    let legacy_seg = ExportSegment {
        clip_path: PathBuf::from("old.mp4"),
        trim_start_sec: 0.0,
        trim_end_sec: 5.0,
        has_audio: true,
        audio_stream_count: 1,
    };
    let p_fb = build_export_args(&[legacy_seg], &wm, None, None, VideoEncoder::Libx264, ExportAudioMode::ExcludeMic, Path::new("o.mp4")).unwrap();
    assert!(p_fb.args.join(" ").contains("[0:a:0]atrim="));
    assert!(!p_fb.fallback_warnings.is_empty());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pubgautorec-core ffmpeg`
Expected: FAIL (compile error: missing `MediaInfo`, `parse_probe_stderr_info`, `ExportCommandPlan`, `audio_mode` param).

- [ ] **Step 3: Implement multi-track probing, rough-cut `-map`, and export audio-track routing in `ffmpeg.rs`**

1. Insert `"-map", "0:v:0", "-map", "0:a?"` right before `"-c", "copy"` in `build_rough_cut_args`.
2. Implement `parse_probe_stderr_info` counting matching `Stream #... Audio:` lines into `audio_stream_count: u8` (saturating), and wrap `parse_probe_stderr` / `probe_media_info` on top of it for compatibility.
3. In `build_export_args`:
   - When `audio_mode == ExportAudioMode::Mute`: omit all audio trim filters, use `concat=n={k}:v=1:a=0[vcat]`, map only `final_video_label`, and append `"-an"`.
   - Otherwise resolve target audio index: `All => 0`, `ExcludeMic => 1`, `GameOnly => 3`. For each segment with `has_audio && audio_stream_count > 0`, if `target_idx < audio_stream_count`, map `[{i}:a:{target_idx}]`; else fall back to `[{i}:a:0]` and record a single deduplicated Chinese warning in `fallback_warnings`. If `!has_audio || audio_stream_count == 0`, keep `anullsrc`.

- [ ] **Step 4: Run tests (including real FFmpeg integration tests on Ubuntu) to verify they pass**

Run: `cargo test -p pubgautorec-core ffmpeg`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/ffmpeg.rs
git commit -m "feat(ffmpeg): preserve all audio tracks in rough-cut and support export track exclusion"
```

---

### Task 5: Disk-Persisted Rough-Cut Queue, Race Fixes (`moov` Wait + 15s Tail Slot) & Post-Exit PUBG Replay Recheck

**Files:**
- Create: `crates/pubgautorec-core/src/rough_cut_queue.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod rough_cut_queue;`)
- Modify: `crates/pubgautorec-core/src/recorder_loop.rs`

**Interfaces:**
- Consumes: `MediaInfo`, `probe_media_streams` (Task 4), `check_and_fix_pubg_replay_on_startup`, `resolve_pubg_settings_path`, `PubgReplayCheckResult` (Task 2), `ObsClient` (Task 3).
- Produces:
  - `pub const ROUGH_CUT_QUEUE_FILE: &str = "_rough_cut_queue.json";`
  - `pub const MAX_QUEUE_RECORDS: usize = 20;`
  - `pub enum RoughCutPhase { Queued, WaitingFile, Parsing, Cutting, Completed, Failed }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct RoughCutJobRecord { pub job_id: String, pub label: String, pub map_name: String, pub phase: RoughCutPhase, pub completed_clips: u32, pub total_clips: u32, pub message: String, pub cache_path: String, pub demo_dir: Option<String>, pub rec_start_ms: i64, pub manual_marks_ms: Vec<i64>, pub created_at_ms: i64, pub updated_at_ms: i64 }`
  - `pub struct RoughCutQueueStore` with `load_and_recover(cache_dir: &Path, now_ms: i64) -> Self`, `upsert(&mut self, job: RoughCutJobRecord) -> Result<(), AppError>`, `dismiss(&mut self, job_id: &str) -> Result<bool, AppError>`, `get(&self, job_id: &str) -> Option<&RoughCutJobRecord>`, `list(&self) -> Vec<RoughCutJobRecord>`, `has_active(&self) -> bool`
  - Extended `RecorderEvent`:
    - `PubgStatusChanged(bool)`
    - `RoughCutJobUpdated(RoughCutJobRecord)`
    - `PubgReplayCheckAlert(PubgReplayCheckResult)`
  - Extended `SystemEnv` trait: `probe_media_streams(&self, path: &Path) -> Result<MediaInfo, AppError>`, `sleep_ms(&self, ms: u64)` (instant no-op in mock tests!), `file_size(&self, path: &Path) -> Option<u64>`, `pubg_settings_ini_path(&self) -> Option<PathBuf>`.
  - `RecorderCoordinator::new` accepts `Arc<Mutex<RoughCutQueueStore>>` (shared with `AppState` so `get_bootstrap_state` and `dismiss_rough_cut_job` work even while OBS is disconnected); adds `retry_rough_cut_job(&mut self, job_id: &str) -> Result<(), AppError>`, `has_active_rough_cuts(&self) -> bool`, and `is_pubg_running(&self) -> bool`.

- [ ] **Step 1: Write failing tests for queue crash recovery, `moov` stabilization retry, 15s post-exit tail Demo pairing, `PubgStatusChanged`, and post-exit replay-off diagnostic**

```rust
// crates/pubgautorec-core/src/rough_cut_queue.rs (in #[cfg(test)])
#[test]
fn queue_persists_max_20_and_recovers_interrupted_jobs_as_failed_on_startup() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1000);
    let mut job = sample_job("job-1", RoughCutPhase::Cutting, dir.path().join("raw.mp4"));
    std::fs::write(&job.cache_path, b"mp4bytes").unwrap();
    job.rec_start_ms = 123_456;
    job.manual_marks_ms = vec![130_000];
    store.upsert(job).unwrap();

    let recovered = RoughCutQueueStore::load_and_recover(dir.path(), 2000);
    let rec = recovered.get("job-1").unwrap();
    assert_eq!(rec.phase, RoughCutPhase::Failed);
    assert_eq!(rec.rec_start_ms, 123_456);
    assert_eq!(rec.manual_marks_ms, vec![130_000]);
    assert!(rec.message.contains("中断"));
}

// crates/pubgautorec-core/src/recorder_loop.rs (in #[cfg(test)])
#[tokio::test]
async fn waits_for_moov_finalization_and_pairs_late_demo_within_15s_tail_grace() {
    // 1. Mock env: PUBG runs, starts recording; on tick 2 PUBG exits BEFORE Demo is Ready.
    // 2. StopRecord returns cache.mp4 whose probe_media_streams fails twice (simulating OBS writing moov)
    //    then succeeds on attempt 3 with duration=120.0, audio_stream_count=3.
    // 3. On tick 3 (5s after PUBG exit, within 15s grace), new Demo becomes Ready.
    // Assert:
    // - PubgStatusChanged(true) then PubgStatusChanged(false) emitted.
    // - Coordinator pairs pending_tail_recording with the late Demo (does NOT drop it!).
    // - RoughCutJobUpdated emits WaitingFile -> Parsing -> Cutting (completed_clips 1..N) -> Completed.
    // - Resulting MatchManifest clip records audio_track_count == 3 and labels ["full_mix","desktop_only","mic_only"].
}

#[tokio::test]
async fn post_exit_zero_demo_when_pubg_replay_disabled_records_reason_and_auto_fixes_ini() {
    // Mock env points pubg_settings_ini_path() to temp GameUserSettings.ini with bUseClientReplay=False.
    // PUBG runs -> records -> exits -> 16s passes with 0 new Demos.
    // Assert:
    // - RoughCutJobUpdated(Failed) message mentions PUBG 回放录制已关闭 & 缓存原片保留.
    // - GameUserSettings.ini now contains bUseClientReplay=True.
    // - PubgReplayCheckAlert emitted with status AutoEnabled.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core rough_cut_queue recorder_loop`
Expected: FAIL (module/types/methods missing).

- [ ] **Step 3: Implement `rough_cut_queue.rs` and upgrade `recorder_loop.rs`**

1. In `rough_cut_queue.rs`: atomic write (`_rough_cut_queue.json.tmp` → rename) capping history at `MAX_QUEUE_RECORDS = 20` (prefer retaining active & failed jobs over old completed jobs). On `load_and_recover`, convert any `Queued | WaitingFile | Parsing | Cutting` job into `Failed` with message `"上次粗剪中断，可点击重试"` (or `"缓存原片已不存在，无法重试"` if `cache_path` missing on disk).
2. In `recorder_loop.rs`:
   - Emit `RecorderEvent::PubgStatusChanged(pubg_running)` whenever `pubg_running != self.pubg_running_prev` (and once at initial detection if true).
   - Add `wait_for_media_ready(cache_path)`: poll up to 40 × 250ms (10s max via `env.sleep_ms(250)`) checking `env.file_size` > 0 and unchanged across 2 consecutive checks, then `env.probe_media_streams(cache_path)` returning `duration_sec > 0.0`.
   - Add `pending_tail_recording: Option<PendingTailRecording>` (`cache_path`, `rec_start_ms`, `manual_marks_ms`, `stopped_at_ms`). On `pubg_running: true -> false`, stop OBS and park in `pending_tail_recording` for 15s (`TAIL_DEMO_GRACE_MS = 15_000`) instead of immediately finalizing manual.
   - During `poll_demos`, consume `pending_tail_recording` if active when a Demo becomes `Ready`!
   - When `now_ms - tail.stopped_at_ms >= TAIL_DEMO_GRACE_MS` with no Demo: check `pubg_settings::inspect_pubg_replay_setting`. If `Some(false)` and `manual_marks_ms.is_empty()`: record a clear `Failed` job in `RoughCutQueueStore` (preserving `cache_path`), auto-enable `bUseClientReplay=True` if `config.auto_enable_pubg_replay`, and emit `RecorderEvent::PubgReplayCheckAlert`. Otherwise run `finalize_manual_segment`.
   - Populate `MatchClip.audio_track_count` and `audio_track_labels` (`["full_mix", "desktop_only", "mic_only"]` + optional `"game_only"` when `>= 4`) from `probe_media_streams` during `export_clip_batch`, emitting `RoughCutJobUpdated` on every phase transition and after every cut clip (`completed_clips += 1`).
   - Implement `retry_rough_cut_job(job_id)` re-running BR demo rough-cut (if `demo_dir` present) or manual rough-cut using the persisted `cache_path`, `rec_start_ms`, and `manual_marks_ms`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core rough_cut_queue recorder_loop`
Expected: PASS (all existing + new state-machine tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/rough_cut_queue.rs crates/pubgautorec-core/src/lib.rs crates/pubgautorec-core/src/recorder_loop.rs
git commit -m "feat(recorder): add persisted rough-cut queue, fix moov/exit races, and recheck PUBG replay"
```

---

### Task 6: Approach A Mirror-Aware Self-Updater Core (`updater.rs`)

**Files:**
- Create: `crates/pubgautorec-core/src/updater.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod updater;`)

**Interfaces:**
- Consumes: `APP_SEMVER`, `UpdaterConfig`, `UpdateSource`, `MirrorPreset`, `AppError`.
- Produces:
  - `pub const GITHUB_REPO_SLUG: &str = "Lord2333/PUBGAutoRec";`
  - `pub const LATEST_MANIFEST_URL: &str = "https://github.com/Lord2333/PUBGAutoRec/releases/download/latest-manifest/latest.json";`
  - `pub const CLEANUP_OLD_FLAG: &str = "--cleanup-old";`
  - `pub struct ReleaseAssetInfo { pub name: String, pub url: String, pub sha256: String, pub size_bytes: u64 }`
  - `pub struct ReleaseChannelEntry { pub tag: String, pub version: String, pub prerelease: bool, pub published_at: String, pub notes: String, pub release_url: String, pub exe: ReleaseAssetInfo }`
  - `pub struct LatestManifest { pub schema_version: u32, pub latest: Option<ReleaseChannelEntry>, pub stable: Option<ReleaseChannelEntry> }`
  - `pub struct UpdateCheckResult { pub current_version: String, pub has_update: bool, pub can_auto_apply: bool, pub latest_tag: Option<String>, pub latest_version: Option<String>, pub prerelease: bool, pub published_at: Option<String>, pub notes: String, pub release_url: String, pub download_url: Option<String>, pub sha256: Option<String>, pub size_bytes: Option<u64>, pub source_used: String }`
  - `pub struct UpdateProgress { pub downloaded_bytes: u64, pub total_bytes: u64, pub percent: f32, pub stage: String }`
  - `pub struct UpdateApplyPlan { pub staged_exe_path: PathBuf, pub script_path: PathBuf, pub target_version: String }`
  - `pub fn rewrite_github_url_for_mirror(raw_url: &str, cfg: &UpdaterConfig) -> Result<String, AppError>`
  - `pub fn sanitize_exe_version_tag(tag: &str) -> String`
  - `pub fn select_release_channel<'a>(manifest: &'a LatestManifest, current_semver: &str, include_prerelease: bool) -> Option<&'a ReleaseChannelEntry>`
  - `pub async fn check_for_updates(client: &reqwest::Client, cfg: &UpdaterConfig, current_semver: &str, manifest_base_url: Option<&str>, api_base_url: Option<&str>) -> Result<UpdateCheckResult, AppError>`
  - `pub async fn download_and_verify_update<F>(client: &reqwest::Client, app_root: &Path, update: &UpdateCheckResult, cfg: &UpdaterConfig, cancel: CancellationToken, on_progress: F) -> Result<PathBuf, AppError>`
  - `pub fn write_apply_update_script(app_root: &Path, old_pid: u32, new_exe_path: &Path, old_exe_path: &Path) -> Result<PathBuf, AppError>`
  - `pub fn cleanup_old_executable_on_startup(app_root: &Path, current_exe: &Path, old_exe_arg: &Path) -> Result<bool, AppError>`

- [ ] **Step 1: Write failing unit & local mock HTTP server tests in `updater.rs`**

```rust
#[test]
fn mirror_rewriting_channel_selection_and_safe_cleanup_guards() {
    let mut cfg = UpdaterConfig::default();
    cfg.source = UpdateSource::Mirror;
    cfg.mirror_preset = MirrorPreset::GhProxy;
    assert_eq!(
        rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).unwrap(),
        format!("https://gh-proxy.com/{LATEST_MANIFEST_URL}")
    );
    cfg.mirror_preset = MirrorPreset::Custom;
    cfg.custom_mirror_url = "http://insecure.example/".into();
    assert!(rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).is_err());

    // Review Focus #4: cleanup_old_executable_on_startup rejects traversal, non-.exe, and current_exe
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let cur = root.path().join("PUBGAutoRec_alpha0.4.exe");
    let old = root.path().join("PUBGAutoRec_alpha0.3.exe");
    let cfg_file = root.path().join("config.json");
    let evil = outside.path().join("evil.exe");
    for f in [&cur, &old, &cfg_file, &evil] { std::fs::write(f, b"x").unwrap(); }

    assert!(cleanup_old_executable_on_startup(root.path(), &cur, &evil).is_err());
    assert!(cleanup_old_executable_on_startup(root.path(), &cur, &cfg_file).is_err());
    assert!(cleanup_old_executable_on_startup(root.path(), &cur, &cur).is_err());
    assert!(evil.is_file() && cfg_file.is_file() && cur.is_file());

    assert!(cleanup_old_executable_on_startup(root.path(), &cur, &old).unwrap());
    assert!(!old.exists());
}

#[tokio::test]
async fn mock_http_update_download_verifies_sha256_and_deletes_part_on_mismatch() {
    // Bind local tokio::net::TcpListener serving /latest.json and /PUBGAutoRec-alpha0.4-win-x64.exe
    // Case A: matching SHA-256 -> moves to <app_root>/PUBGAutoRec_alpha0.4.exe
    // Case B: tampered SHA-256 -> returns Err and removes <app_root>/updates/*.part (Review Focus #4)
    // Case C: /latest.json returns 404 -> falls back to direct API /releases?per_page=5 + SHA256SUMS.txt
}

#[test]
fn apply_update_script_uses_utf8_quotes_spaces_and_passes_cleanup_old() {
    let dir = tempfile::tempdir().unwrap();
    let app_root = dir.path().join("网吧 录屏");
    std::fs::create_dir_all(&app_root).unwrap();
    let new_exe = app_root.join("PUBGAutoRec_alpha0.4.exe");
    let old_exe = app_root.join("PUBGAutoRec.exe");
    let script = write_apply_update_script(&app_root, 4242, &new_exe, &old_exe).unwrap();
    let body = std::fs::read_to_string(&script).unwrap();
    assert!(body.contains("chcp 65001"));
    assert!(body.contains("--cleanup-old"));
    assert!(body.contains(&new_exe.to_string_lossy().to_string()));
    assert!(body.contains(&old_exe.to_string_lossy().to_string()));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pubgautorec-core updater`
Expected: FAIL (module not found).

- [ ] **Step 3: Implement `crates/pubgautorec-core/src/updater.rs`**

Implementation notes:
- `rewrite_github_url_for_mirror`: `Github` returns `raw_url`; `Mirror` prefixes `https://gh-proxy.com/`, `https://ghfast.top/`, or validated `https://.../` `custom_mirror_url` (normalize single trailing `/`).
- `select_release_channel`: if `semver::Version::parse(current_semver)` has non-empty `.pre` OR `include_prerelease == true`, choose `manifest.latest.as_ref()`; else choose `manifest.stable.as_ref()`. Compare via `semver::Version`.
- `check_for_updates`: timeout 10s; fetch `latest.json` via mirror-rewritten URL; on HTTP 404/error, fall back directly (no file-mirror prefix) to `https://api.github.com/repos/Lord2333/PUBGAutoRec/releases?per_page=5` (with `User-Agent: PUBGAutoRec/<semver>`), match first eligible release (`include_prerelease || !prerelease`), parse `SHA256SUMS.txt` asset if present to set `can_auto_apply = true`, otherwise `can_auto_apply = false` (browser download fallback).
- `download_and_verify_update`: stream into `<app_root>/updates/PUBGAutoRec_<sanitized>.exe.part` while updating `Sha256` & invoking `on_progress`; check `cancel.is_cancelled()` every chunk; on mismatch or cancel, remove `.part` and return `Err`; on match, atomically move to `<app_root>/PUBGAutoRec_<sanitized>.exe`.
- `cleanup_old_executable_on_startup`: canonicalize `app_root`, `current_exe`, and `old_exe_arg`; require `old.starts_with(&canon_root)`, extension `eq_ignore_ascii_case("exe")`, `old != canon_cur`; retry delete (in Tauri async wrapper up to 10 × 500ms) and remove `<app_root>/updates/` directory.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core updater`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/updater.rs crates/pubgautorec-core/src/lib.rs
git commit -m "feat(updater): add Approach A manifest checker, SHA-256 downloader, and startup cleanup"
```

---

### Task 7: Tauri Backend — System Tray (6-Item Menu), Full-Workload Exit Guard, Managed OBS Restart & New IPC Commands

**Files:**
- Create: `src-tauri/src/tray.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/main.rs`

**Interfaces:**
- Consumes: `pubg_settings`, `obs_controller`, `rough_cut_queue`, `updater`, `ffmpeg`, `recorder_loop` from Tasks 1–6.
- Produces:
  - New Tauri Event constants in `commands.rs`:
    - `EVENT_PUBG_STATUS = "pubg-status"` (`PubgStatusPayload { running: bool }`)
    - `EVENT_ROUGH_CUT_STATUS = "rough-cut-status"` (`RoughCutJobRecord`)
    - `EVENT_UPDATE_AVAILABLE = "update-available"` (`UpdateCheckResult`)
    - `EVENT_UPDATE_PROGRESS = "update-progress"` (`UpdateProgress`)
    - `EVENT_PUBG_REPLAY_ALERT = "pubg-replay-alert"` (`PubgReplayCheckResult`)
  - Extended `CloseConfirmNeededPayload { active_uploads: usize, is_recording: bool, active_rough_cuts: bool, active_export: bool, reason: String }` (keep `active_count: usize` computed total for backward readability)
  - Extended `ExportRequest { label: String, segments: Vec<ExportSegmentInput>, #[serde(default)] audio_mode: Option<ExportAudioMode> }`
  - Extended `BootstrapState`: adds `pubg_running: bool`, `rough_cut_jobs: Vec<RoughCutJobRecord>`, `pubg_replay_check: PubgReplayCheckResult`, `available_update: Option<UpdateCheckResult>`
  - New `#[tauri::command]` endpoints registered in `generate_handler!`:
    - `check_pubg_status`
    - `check_pubg_replay_setting(auto_fix: bool, force_insert: Option<bool>)`
    - `list_obs_audio_devices`
    - `retry_rough_cut(job_id: String)`
    - `dismiss_rough_cut_job(job_id: String)`
    - `check_for_updates`
    - `download_and_apply_update`
    - `cancel_update_download`
    - `confirm_app_exit(reason: Option<String>)` (keep `confirm_exit_cancel_uploads` forwarding to it)

- [ ] **Step 1: Write failing unit tests in `src-tauri/src/commands.rs` & `src-tauri/src/tray.rs`**

```rust
// src-tauri/src/tray.rs (in #[cfg(test)])
#[test]
fn tray_menu_labels_match_six_required_items_and_dynamic_states() {
    let labels = format_tray_menu_labels(true, &ObsConnectionState::Recording { started_at_utc_ms: 1 });
    assert_eq!(labels.open_main, "打开主页面");
    assert_eq!(labels.pubg_status, "PUBG 进程：运行中");
    assert_eq!(labels.record_status, "录制状态：录制中");
    assert_eq!(labels.toggle_record, "停止录制");
    assert_eq!(labels.open_clips, "打开素材文件夹");
    assert_eq!(labels.exit, "退出");

    let idle = format_tray_menu_labels(false, &ObsConnectionState::Idle);
    assert_eq!(idle.pubg_status, "PUBG 进程：未运行");
    assert_eq!(idle.record_status, "录制状态：待命");
    assert_eq!(idle.toggle_record, "开始录制");
}

// src-tauri/src/commands.rs (in #[cfg(test)])
#[test]
fn close_action_decision_respects_tray_mode_force_exit_and_all_four_workloads() {
    assert_eq!(decide_window_close_action(true, false, false), WindowCloseAction::HideToTray);
    assert_eq!(decide_window_close_action(false, false, true), WindowCloseAction::PromptActiveWorkloads);
    assert_eq!(decide_window_close_action(false, false, false), WindowCloseAction::ExitImmediately);
    assert_eq!(decide_window_close_action(true, true, true), WindowCloseAction::AllowClose);

    let snap = ActiveWorkloadsSnapshot {
        active_uploads: 0,
        is_recording: true,
        active_rough_cuts: false,
        active_export: false,
    };
    assert!(snap.any_active());
}

#[test]
fn external_obs_never_restarted_or_terminated_by_managed_lifecycle() {
    // Review Focus #5: when managed_obs_pid is None OR collection != "PUBGAutoRec",
    // should_manage_obs_lifecycle(...) returns false.
    assert!(should_manage_obs_lifecycle(Some(1234), Some(OBS_SCENE_COLLECTION_NAME)));
    assert!(!should_manage_obs_lifecycle(None, Some(OBS_SCENE_COLLECTION_NAME)));
    assert!(!should_manage_obs_lifecycle(Some(1234), Some("MyCustomStreamScene")));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec` (or `cargo test --manifest-path src-tauri/Cargo.toml --lib`)
Expected: FAIL (compile error: `tray` module & new helpers undefined).

- [ ] **Step 3: Implement `tray.rs`, extend `AppState` / `commands.rs`, and wire `lib.rs` lifecycle**

1. **`src-tauri/src/tray.rs`**:
   - Build `TrayIconBuilder` using app default icon (`32x32.png`) and exact 6 `MenuItem`s (`open_main`, disabled `pubg_status`, disabled `record_status`, `toggle_record`, `open_clips`, `exit`); store item handles in `TrayMenuHandles` inside `AppState` so `sync_tray_state(&app)` updates text + tooltip live whenever `pubg_running` or `obs_state` changes.
   - Left double-click (and `open_main`) restores & focuses the `"main"` window (`show`, `unminimize`, `set_focus`).
   - `toggle_record` sends `RecorderCmd::ToggleManualRecording`; `open_clips` reuses `open_folder` logic; `exit` triggers `request_true_exit(&app, "exit")`.
2. **`src-tauri/src/lib.rs` & `commands.rs`**:
   - Parse `std::env::args()` for `--cleanup-old <path>` at startup; after `setup()` finishes initializing window/config, spawn retry cleanup (up to 10 × 500ms) via `updater::cleanup_old_executable_on_startup` and emit a success toast/warning event if cleaned.
   - Run initial PUBG process check + `check_and_fix_pubg_replay_on_startup` during startup and store `pubg_replay_check` in `AppState`; load `RoughCutQueueStore::load_and_recover` into shared state so `get_bootstrap_state` returns recovered jobs immediately.
   - If `config.updater.auto_check_on_startup`, spawn silent background `check_for_updates` (swallow offline errors; on `has_update == true`, save in `AppState.available_update` and emit `EVENT_UPDATE_AVAILABLE`).
   - Extend `RecorderCmd` with `CheckPubgStatus(oneshot::Sender<bool>)`, `ListAudioDevices(oneshot::Sender<Result<ObsAudioDevices, String>>)`, `RetryRoughCut { job_id, reply }`, `DismissRoughCut { job_id, reply }`, `StopRecordingForExit(oneshot::Sender<()>)`.
   - In `run_recorder_background_loop`:
     - Track `managed_obs_pid: Arc<AtomicU32>` (0 = unmanaged/external) and `connected_collection: Option<String>`.
     - On `UpdateConfig`: if `obs_config_requires_restart(&prev, &next)`: ONLY when `should_manage_obs_lifecycle(...)` is true, if idle then `terminate_managed_obs(pid, 5s)` → `sync_obs_portable_config` → relaunch & reconnect; if currently recording, set `pending_obs_restart = true` and emit warning `"新音轨/分辨率设置将在本局录屏结束后自动生效"`. Otherwise (hot settings) apply via WS (`set_record_directory`, `set_mic_muted`, `set_audio_device`, `apply_capture_mode` when collection == `PUBGAutoRec`) WITHOUT writing `basic.ini`/`PUBGAutoRec.json` while OBS is alive!
     - On OBS connect: resolve desktop/mic audio device IDs against `list_audio_devices()`; if saved ID disappeared (netcafe switch), fall back to `"default"` and emit a gentle `EVENT_APP_WARNING`.
   - On `WindowEvent::CloseRequested`: hide to tray if `config.close_to_tray && !force_exiting`; else run `request_true_exit(&app, "exit")`.
   - On `download_and_apply_update`: first streams & SHA-256-verifies `PUBGAutoRec_<ver>.exe` and writes `apply_update.cmd`, storing `pending_update_script = Some(script_path)` in `AppState`; then checks all 4 active workloads (`upload_jobs.active_count()`, `is_recording`, `has_active_rough_cuts`, `export_jobs.active_count()`). If ANY workload is active, restores window and emits `EVENT_CLOSE_CONFIRM_NEEDED` with `reason: "update"` (cancelling the modal keeps the verified `.exe` staged without restarting); if all idle (or once the user invokes `confirm_app_exit(Some("update"))`), proceeds to ordered graceful teardown:
     - Ordered graceful teardown (`confirm_app_exit` / idle exit / update restart): `StopRecordingForExit` (up to 5s) → cancel active export/upload/auth & wipe ephemeral secrets → if `managed_obs_pid != 0`, call `terminate_managed_obs(pid, Duration::from_secs(5))` → if `reason == "update"` and `pending_update_script` is staged, spawn `cmd.exe /C <apply_update.cmd>` detached (`CREATE_NO_WINDOW`) → set `force_exiting = true` and call `app.exit(0)`.
   - In `start_export`: read `request.audio_mode.unwrap_or(config.default_export_audio_mode)`, probe/populate `ExportSegment.audio_stream_count` (from `MatchClip.audio_track_count` or `probe_media_streams`), pass `audio_mode` into `ffmpeg::run_export`, and emit any `fallback_warnings` via `EVENT_APP_WARNING`.

- [ ] **Step 4: Run Rust tests & check Tauri compilation**

Run: `cargo test --workspace --exclude pubgautorec && cargo check --workspace` (and `cargo test --workspace` on Windows)
Expected: PASS / compiles cleanly with zero errors.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/tray.rs src-tauri/src/commands.rs src-tauri/src/lib.rs src-tauri/src/main.rs
git commit -m "feat(tauri): add 6-item system tray, full exit coordinator, managed OBS lifecycle, and alpha0.3 IPC"
```

---

### Task 8: Frontend Types, IPC Layer & Zustand Store Upgrades

**Files:**
- Modify: `src/types/ipc.ts`
- Modify: `src/lib/ipc.ts`
- Modify: `src/store/useAppStore.ts`
- Modify: `src/store/__tests__/useAppStore.test.ts`

**Interfaces:**
- Consumes: Tauri event names and command payloads from Task 7.
- Produces:
  - TS types in `src/types/ipc.ts`: `CaptureMode = 'game' | 'game_fullscreen' | 'display'`, `ExportAudioMode = 'all' | 'exclude_mic' | 'game_only' | 'mute'`, `UpdateSource`, `MirrorPreset`, `UpdaterConfig`, `ObsAudioDevice`, `ObsAudioDevices`, `RoughCutPhase`, `RoughCutJobRecord`, `PubgReplayCheckStatus`, `PubgReplayCheckResult`, `UpdateCheckResult`, `UpdateProgressEvent`, updated `CloseConfirmNeededEvent`, updated `ExportRequest`, updated `AppConfig`, updated `BootstrapState`.
  - `ipc` methods in `src/lib/ipc.ts`: `checkPubgStatus`, `checkPubgReplaySetting`, `listObsAudioDevices`, `retryRoughCut`, `dismissRoughCutJob`, `checkForUpdates`, `downloadAndApplyUpdate`, `cancelUpdateDownload`, `confirmAppExit`, plus `subscribeEvents` callbacks (`onPubgStatus`, `onRoughCutStatus`, `onUpdateAvailable`, `onUpdateProgress`, `onPubgReplayAlert`).
  - `useAppStore` state & actions: `pubgRunning`, `roughCutJobs`, `pubgReplayCheck`, `pubgReplayModalOpen`, `availableUpdate`, `updateProgress`, `updateDownloading`, `obsAudioDevices`, `exportAudioMode`, `closeConfirmPayload`, `refreshPubgStatus`, `checkPubgReplay`, `dismissPubgReplayModal`, `refreshObsAudioDevices`, `handleRoughCutStatus`, `retryRoughCut`, `dismissRoughCutJob`, `checkForUpdates`, `startUpdateDownload`, `cancelUpdateDownload`, `setExportAudioMode`, `confirmAppExit`.

- [ ] **Step 1: Write failing Zustand store tests in `src/store/__tests__/useAppStore.test.ts`**

```ts
it('hydrates alpha0.3 bootstrap fields, opens replay modal on auto_enabled/disabled_while_running, and upserts rough-cut queue jobs', async () => {
  // Mock ipc.getBootstrapState returning pubg_running=true, pubg_replay_check.status='auto_enabled',
  // rough_cut_jobs=[{ job_id: 'j1', phase: 'failed', ... }], available_update={ has_update: true, ... }
  await useAppStore.getState().bootstrap();
  const s = useAppStore.getState();
  expect(s.pubgRunning).toBe(true);
  expect(s.pubgReplayModalOpen).toBe(true);
  expect(s.roughCutJobs).toHaveLength(1);
  expect(s.availableUpdate?.has_update).toBe(true);

  s.handleRoughCutStatus({ ...s.roughCutJobs[0], phase: 'cutting', completed_clips: 2, total_clips: 5 });
  expect(useAppStore.getState().roughCutJobs[0].completed_clips).toBe(2);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts`
Expected: FAIL (missing store fields/actions).

- [ ] **Step 3: Update `src/types/ipc.ts`, `src/lib/ipc.ts`, and `src/store/useAppStore.ts`**

1. Mirror every Task 7 Rust struct/enum cleanly in `src/types/ipc.ts` and update `DEFAULT_APP_CONFIG` in `src/lib/ipc.ts` (including `close_to_tray: true`, `auto_enable_pubg_replay: true`, `desktop_audio_device_id: 'default'`, `mic_audio_device_id: 'default'`, `capture_pubg_audio_track: false`, `default_export_audio_mode: 'all'`, `updater: { ... }`).
2. Add the new `invoke` wrappers and `listen` handlers in `src/lib/ipc.ts` with safe non-Tauri preview fallbacks.
3. Wire all new state slices and actions in `useAppStore.ts`:
   - `bootstrap()` sets `exportAudioMode = state.config.default_export_audio_mode`, opens `pubgReplayModalOpen` automatically when `pubg_replay_check.status` is `'auto_enabled'` or `'disabled_while_running'`.
   - `startExport(label, segments, audioMode?)` passes `audio_mode: audioMode ?? get().exportAudioMode` to `ipc.startExport`.
   - `handleRoughCutStatus(job)` upserts by `job_id` sorted by `updated_at_ms` descending (max 20).

- [ ] **Step 4: Run tests and typecheck to verify they pass**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts && pnpm exec tsc --noEmit`
Expected: PASS (note: fix any broken existing test fixtures that construct `AppConfig`/`BootstrapState`).

- [ ] **Step 5: Commit**

```bash
git add src/types/ipc.ts src/lib/ipc.ts src/store/useAppStore.ts src/store/__tests__/useAppStore.test.ts
git commit -m "feat(ui): extend IPC types and Zustand store for alpha0.3 features"
```

---

### Task 9: Frontend Workbench — TopBar/LeftRail Redesign, Rough-Cut Queue Panel, PUBG Replay Alert Modal & Export Audio Selector

**Files:**
- Create: `src/components/RoughCutQueuePanel.tsx`
- Create: `src/components/PubgReplayAlertModal.tsx`
- Modify: `src/components/TopBar.tsx`
- Modify: `src/components/LeftRail.tsx`
- Modify: `src/components/ClipActionBar.tsx`
- Modify: `src/components/MontageView.tsx`
- Modify: `src/App.tsx`
- Create: `src/components/__tests__/Alpha03Workbench.test.tsx`

**Interfaces:**
- Consumes: `useAppStore` state/actions from Task 8.
- Produces:
  - `TopBar`: left-side clickable `PUBG 运行中` / `PUBG 未运行` status pill (`data-testid="topbar-pubg-status"`) replacing `F8 手动标记`; **preserves** right-side OBS pill (`data-testid="topbar-obs-status"`).
  - `LeftRail`: removes bottom OBS button; shows `#EF4444` red dot (`data-testid="leftrail-update-dot"`) on `设置` button when `availableUpdate?.has_update`.
  - `RoughCutQueuePanel`: compact strip above Library stage showing active/queued/failed/recent rough-cut jobs (`排队中` / `等待原片落盘` / `解析回放` / `正在粗剪 2/5 段` / `粗剪失败`) with `重试粗剪`, `打开缓存目录`, and `清除` actions.
  - `PubgReplayAlertModal`: modal for `auto_enabled` (emerald check) & `disabled_while_running` (amber warning with explicit in-game path `设置 → 游戏玩法 → 功能 → 回放`); plus persistent slim amber warning bar in `App.tsx` while `pubgReplayCheck.status === 'disabled_while_running'`.
  - `ClipActionBar` & `MontageView`: compact `<select aria-label="导出音轨">` (`保留全部声音` / `剔除麦克风` / `纯游戏原声` / `静音`) wired to `exportAudioMode` & `startExport`.
  - `App.tsx`: subscribes to all 5 new backend events and upgrades the close-confirm modal to list all 4 active workload types (`上传` / `录屏` / `粗剪` / `导出`) for both `"exit"` and `"update"` reasons.

- [ ] **Step 1: Write failing component tests in `src/components/__tests__/Alpha03Workbench.test.tsx`**

```tsx
it('shows PUBG status pill in TopBar, keeps TopBar OBS button, removes LeftRail OBS button, and displays update red dot', () => {
  // Set store: pubgRunning=true, obsState={state:'idle'}, availableUpdate={has_update:true, ...}
  // Render TopBar + LeftRail
  expect(screen.getByTestId('topbar-pubg-status')).toHaveTextContent('PUBG 运行中');
  expect(screen.queryByText(/手动标记/)).not.toBeInTheDocument();
  expect(screen.getByTestId('topbar-obs-status')).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: /OBS/i })).toBe(screen.getByTestId('topbar-obs-status')); // only in TopBar, NOT LeftRail
  expect(screen.getByTestId('leftrail-update-dot')).toBeInTheDocument();
});

it('renders RoughCutQueuePanel progress and triggers retry_rough_cut on failed job', async () => {
  // Render RoughCutQueuePanel with one 'cutting' (2/5) and one 'failed' job
  expect(screen.getByText(/正在粗剪 2\/5 段/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole('button', { name: /重试粗剪/ }));
  expect(retryRoughCutSpy).toHaveBeenCalledWith('job-failed');
});

it('passes selected ExportAudioMode from ClipActionBar to startExport and shows PubgReplayAlertModal', async () => {
  // Select 'exclude_mic' in ClipActionBar audio select -> click export -> assert startExport(..., 'exclude_mic')
  // Render PubgReplayAlertModal with status='disabled_while_running' -> assert '设置 → 游戏玩法 → 功能 → 回放' visible
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/components/__tests__/Alpha03Workbench.test.tsx`
Expected: FAIL (missing components / test ids).

- [ ] **Step 3: Implement the workbench components and `App.tsx` wiring**

- Update `TopBar.tsx` (replace `F8 手动标记` button with clickable PUBG status pill calling `refreshPubgStatus()`, tooltip `自动监测 TslGame.exe · 局中按 <hotkey> 可随时手动标记`; add `data-testid="topbar-obs-status"` to the existing right-side OBS button).
- Update `LeftRail.tsx` (remove the OBS `<button>` block completely; render `#EF4444` red dot on `设置` icon when `availableUpdate?.has_update`).
- Create `RoughCutQueuePanel.tsx` and mount it at the top of the Library view in `App.tsx` (renders `null` when queue is empty or all dismissed).
- Create `PubgReplayAlertModal.tsx` and mount it + the slim amber banner for `disabled_while_running` in `App.tsx`.
- Add the export audio mode `<select>` to both `ClipActionBar.tsx` and `MontageView.tsx`.
- Wire `onPubgStatus`, `onRoughCutStatus`, `onUpdateAvailable`, `onUpdateProgress`, `onPubgReplayAlert`, and the upgraded 4-workload `CloseConfirmModal` in `App.tsx`.

- [ ] **Step 4: Run frontend test suite to verify they pass**

Run: `pnpm test && pnpm exec tsc --noEmit`
Expected: PASS (fix any existing `TopBar`/`LeftRail` assertions in older test files if needed).

- [ ] **Step 5: Commit**

```bash
git add src/components/RoughCutQueuePanel.tsx src/components/PubgReplayAlertModal.tsx src/components/TopBar.tsx src/components/LeftRail.tsx src/components/ClipActionBar.tsx src/components/MontageView.tsx src/App.tsx src/components/__tests__/Alpha03Workbench.test.tsx
git commit -m "feat(ui): update TopBar/LeftRail, add rough-cut queue, replay alert modal, and audio track selector"
```

---

### Task 10: Settings Modal — Dual Audio Device Pickers, Tray & Replay Toggles, and 「关于」 Tab with Update Red Dot & Downloader

**Files:**
- Modify: `src/components/SettingsModal.tsx`
- Modify: `src/components/__tests__/SettingsAndMontage.test.tsx`

**Interfaces:**
- Consumes: `useAppStore` (`obsAudioDevices`, `refreshObsAudioDevices`, `pubgReplayCheck`, `checkPubgReplay`, `availableUpdate`, `updateProgress`, `updateDownloading`, `checkForUpdates`, `startUpdateDownload`, `cancelUpdateDownload`).
- Produces:
  - `SettingsTab = 'storage' | 'events' | 'recording' | 'watermark' | 'plugins' | 'about'` (`TABS` gains `{ id: 'about', label: '关于', icon: Info }` with `#EF4444` red dot `data-testid="settings-about-update-dot"` when `availableUpdate?.has_update`).
  - `recording` tab additions:
    - 3-way `CaptureMode` selector (`游戏窗口` / `全屏游戏` / `显示器捕获`)
    - Independent `电脑音频设备` & `麦克风设备` dropdowns populated from `obsAudioDevices` + `刷新设备` button
    - Toggle `录制纯 PUBG 游戏音轨 (Track 4)` with hint `仅建议 Win11 24H2+ 开启，可彻底剔除 KOOK/YY 开黑语音`
    - Select `默认导出音轨模式` (`保留全部声音` / `剔除麦克风` / `纯游戏原声` / `静音`)
    - Toggle `点击关闭按钮最小化到系统托盘` (`close_to_tray`)
    - Toggle `启动时自动检查并开启 PUBG 回放 (Demo) 录制` (`auto_enable_pubg_replay`) + status badge + `立即检查/开启` button
  - `about` tab:
    - Displays app name, `alpha0.3 (0.3.0-alpha.3)`, GitHub link
    - Update source toggle (`GitHub 官方` / `国内加速镜像`), mirror preset select (`gh-proxy.com` / `ghfast.top` / `自定义前缀`) + custom URL input
    - Toggles `启动时静默检查更新` & `接收测试版 (alpha/beta)`
    - `检查更新` button; when `availableUpdate?.has_update`, renders version card with changelog, size, `一键更新并重启` (when `can_auto_apply`), live progress bar + `取消下载`, and fallback `浏览器打开 Release 页`.

- [ ] **Step 1: Write failing tests in `src/components/__tests__/SettingsAndMontage.test.tsx`**

```tsx
it('renders dual audio device pickers, tray/replay toggles, and About tab with update red dot & source switcher', async () => {
  // Populate store with obsAudioDevices (desktop: Default + Voicemeeter, mic: Default + USB Mic),
  // availableUpdate: { has_update: true, can_auto_apply: true, latest_tag: 'alpha0.4', latest_version: '0.4.0-alpha.4', ... }
  // Render SettingsModal isOpen={true}
  await userEvent.click(screen.getByRole('button', { name: /录制与热键/ }));
  expect(screen.getByLabelText(/电脑音频设备/)).toBeInTheDocument();
  expect(screen.getByLabelText(/麦克风设备/)).toBeInTheDocument();
  expect(screen.getByText(/最小化到系统托盘/)).toBeInTheDocument();
  expect(screen.getByText(/自动检查并开启 PUBG 回放/)).toBeInTheDocument();

  expect(screen.getByTestId('settings-about-update-dot')).toBeInTheDocument();
  await userEvent.click(screen.getByRole('button', { name: /关于/ }));
  expect(screen.getByText(/alpha0\.3/)).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /检查更新/ })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /一键更新并重启/ })).toBeInTheDocument();
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/components/__tests__/SettingsAndMontage.test.tsx`
Expected: FAIL (missing controls and `关于` tab).

- [ ] **Step 3: Implement `recording` tab extensions and `about` tab in `src/components/SettingsModal.tsx`**

- Update `cloneConfig` to deep-clone `updater` cleanly so unsaved drafts never mutate store state.
- Auto-call `refreshObsAudioDevices()` when switching to `recording` tab (if OBS is connected).
- Save `updater` source/mirror settings immediately before calling `checkForUpdates()` when the user clicks `检查更新` inside `关于` so the selected source takes effect without needing a separate Save click.

- [ ] **Step 4: Run frontend tests, typecheck, and production build**

Run: `pnpm test && pnpm exec tsc --noEmit && pnpm build`
Expected: PASS (all Vitest suites green, zero TypeScript errors, Vite build succeeds).

- [ ] **Step 5: Commit**

```bash
git add src/components/SettingsModal.tsx src/components/__tests__/SettingsAndMontage.test.tsx
git commit -m "feat(settings): add audio device pickers, tray/replay toggles, and About updater tab"
```

---

### Task 11: Standalone `.exe` Packaging, Floating `latest-manifest` GitHub Actions Pipeline, Docs & Full Verification

**Files:**
- Modify: `scripts/package-portable.ps1`
- Modify: `.github/workflows/build-windows.yml`
- Modify: `CHANGELOG.md`
- Modify: `README.md`

**Interfaces:**
- Consumes: `LatestManifest` JSON schema defined in Task 6 (`schema_version`, `latest`, `stable`, `exe: { name, url, sha256, size_bytes }`).
- Produces:
  - Standalone `PUBGAutoRec-<Version>-win-x64.exe` emitted by `package-portable.ps1` alongside the 4 ZIPs and included in `SHA256SUMS.txt` (5 checksum lines).
  - Floating non-prerelease GitHub Release `latest-manifest` holding `latest.json`, updated automatically by `build-windows.yml` on every tag push (preserving previous `stable` entry when publishing an `alpha`/`beta`/`rc` tag!).

- [ ] **Step 1: Update `scripts/package-portable.ps1` to emit standalone `.exe` and include it in `SHA256SUMS.txt`**

- Copy `$ReleaseExePath` to `Join-Path $OutputDir "PUBGAutoRec-$Version-win-x64.exe"` (verify size ≥ 2 MB) and pass it into `Write-Sha256Sums` alongside the 4 ZIP archives.
- Update default `$Version` fallback in `package-portable.ps1` (if present) to `"alpha0.3"`.

- [ ] **Step 2: Update `.github/workflows/build-windows.yml` for `alpha0.3`, standalone `.exe` upload, and `latest-manifest` `latest.json` publishing**

1. Update default fallback `RELEASE_VERSION` from `'alpha0.2'` to `'alpha0.3'`.
2. Add `PUBGAutoRec-${{ env.RELEASE_VERSION }}-win-x64.exe` to both `actions/upload-artifact@v4` and `softprops/action-gh-release@v2` `files:`.
3. Add a PowerShell step `Generate latest.json and publish floating latest-manifest release` (`if: startsWith(github.ref, 'refs/tags/') && github.ref_name != 'latest-manifest'`, ensuring pushing `latest-manifest` can never re-trigger `build-windows.yml` alongside `on.push.tags` `v*`/`alpha*`):
   - Compute exact `sha256` (lowercase) and `size_bytes` of `PUBGAutoRec-$ver-win-x64.exe`; read `version` from `package.json` (`0.3.0-alpha.3`).
   - Fetch existing `latest.json` from `https://github.com/${{ github.repository }}/releases/download/latest-manifest/latest.json` (ignore 404 on first run) so an `alpha`/`beta`/`rc` release preserves any previous `stable` entry.
   - Write UTF-8 (no BOM) `latest.json` matching `LatestManifest` schema from Task 6, validate with `ConvertFrom-Json`, and publish/overwrite release tag `latest-manifest` (`prerelease: false`) via `gh release create latest-manifest latest.json --title "PUBGAutoRec Update Manifest" --notes "Automated floating update manifest for in-app updater."` (or `gh release upload latest-manifest latest.json --clobber` if tag already exists).
4. Add `PUBGAutoRec-${{ github.ref_name }}-win-x64.exe` row to the Release Notes table.

- [ ] **Step 3: Update `CHANGELOG.md` and `README.md` for `alpha0.3`**

Document all `alpha0.3` fixes & features: PUBG Demo startup auto-check/enable, OBS black-screen fix, dual audio device pickers, multi-track recording & export exclusion, rough-cut race fixes + persisted queue UI, system tray 6-item menu, TopBar/LeftRail cleanup, and Approach A mirror-aware self-updater.

- [ ] **Step 4: Run full cross-stack verification suite**

Run:
```bash
jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null
cargo test --workspace --exclude pubgautorec
cargo check --workspace
pnpm test
pnpm exec tsc --noEmit
pnpm build
```
Expected: ALL commands exit `0` with zero failures or errors.

- [ ] **Step 5: Commit**

```bash
git add scripts/package-portable.ps1 .github/workflows/build-windows.yml CHANGELOG.md README.md
git commit -m "build(release): emit standalone exe, floating latest-manifest updater feed, and alpha0.3 docs"
```
