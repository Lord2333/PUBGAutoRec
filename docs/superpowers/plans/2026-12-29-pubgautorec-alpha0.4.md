# PUBGAutoRec (`alpha0.4`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `PUBGAutoRec alpha0.4` (`0.4.0-alpha.4`) on top of `Lord2333/PUBGAutoRec` `alpha0.3` (`72647e37`), fixing PUBG `2612.x` replay parsing and zero-event cache loss, refactoring OBS `30.2.3` capture modes (adding 4th mode `WindowWgc`, dynamic window/monitor discovery, real DXGI + OBS helper encoder probing, zero-3D-contention presets, and opt-in hybrid-GPU/Optimus optimization), fixing TopBar and SettingsModal layout bugs, and adding fault-tolerant Release logging plus a strictly redacted, timestamped Diagnostic ZIP exporter (`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`) with embedded `agent.md`.

**Architecture:** Platform-independent core logic lives in `crates/pubgautorec-core` across upgraded `pubg_demo.rs`, `obs_controller.rs`, `recorder_loop.rs`, and two new focused modules: `gpu_probe.rs` (DXGI COM FFI behind a mockable trait + OBS `30.2.3` helper parsers + hybrid-laptop Optimus log/registry diagnostics) and `diagnostics.rs` (`SessionJournal` 5 ledgers, `TracingRingBuffer`, 5 MB stop-appending `RollingCrashLogFile`, JSON-leaf-safe redaction engine, `agent.md` renderer, and Deflate ZIP packager) so Ubuntu CI deterministically tests every branch. `src-tauri` wires fault-tolerant tracing ordered before `stdout`, live OBS window/monitor discovery, post-launch Optimus checks, symmetrical managed-OBS restarts, and 4 new IPC commands (`get_gpu_diagnostics`, `set_obs_gpu_preference`, `get_diagnostic_summary`, `export_diagnostic_zip`), while the React + Zustand frontend updates TopBar, fixes SettingsModal Flexbox overflow, adds the 4th `WindowWgc` capture mode, GPU/Optimus status card, and About-tab Diagnostic ZIP export card.

**Tech Stack:** Rust (2021, workspace `0.4.0-alpha.4`, `md-5 0.10`, `regex 1`, `zip 2` `deflate`-only, `windows-sys 0.59`, `tokio-tungstenite`, `sysinfo`, `chrono`, `tracing-subscriber`), Tauri v2 (`tauri-plugin-dialog`, `tauri-plugin-opener`), React 19 + TypeScript + Zustand 5 + Vitest + Testing Library, OBS Studio `30.2.3` (`obs-websocket` v5), PowerShell + GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-29-pubgautorec-alpha0.4-design.md`

---

## Global Constraints

- **Version sync (`alpha0.4` / `0.4.0-alpha.4`):** Update `APP_DISPLAY_VERSION = "alpha0.4"` and `APP_SEMVER = "0.4.0-alpha.4"` across workspace `Cargo.toml`, `crates/pubgautorec-core/src/lib.rs`, `package.json`, `src-tauri/tauri.conf.json` (window title `"PUBGAutoRec alpha0.4"`), `plugins/{webdav,pan115,bilibili,douyin-assist}/plugin.json` (`"version": "0.4.0"`), frontend fallback constants, `scripts/package-portable.ps1`, `.github/workflows/build-windows.yml`, `CHANGELOG.md`, and `README.md`.
- **Backward compatibility (`#[serde(default)]`):** `CaptureMode` adds `WindowWgc` (`"window_wgc"`) while remaining 100% compatible with `"game"`, `"game_fullscreen"`, and `"display"`. Every new field on `AppConfig`, `ParsedDemo`, `BootstrapState`, and diagnostic structs MUST carry `#[serde(default)]` so `alpha0.1`–`alpha0.3` JSON files deserialize cleanly.
- **Dependency restraint & `Cargo.lock` reuse:** Declare `md-5 = "0.10"` (reusing `0.10.6`), `regex = "1"` (reusing `1.13.2`), and `zip = { version = "2", default-features = false, features = ["deflate"] }` (reusing `flate2 1.2.0` + `crc32fast 1.5.6`) in `crates/pubgautorec-core/Cargo.toml`; extend `windows-sys = "0.59"` with `Win32_System_LibraryLoader` and `Win32_System_Registry` only (no heavy `windows` crate).
- **OBS `30.2.3` source alignment:** Encoder IDs MUST be `"jim_nvenc"`, `"h264_texture_amf"`, `"obs_qsv11_v2"`, `"obs_x264"`; `PUBG_OBS_WINDOW` MUST be `"PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe"` (trailing space) with `priority: 0` (`WINDOW_PRIORITY_CLASS`); `window_capture` mouse key MUST be `"cursor"` (not `"capture_cursor"`); `PreviewEnabled=false` MUST appear in both `render_global_ini()` and `obs-templates/global.ini`.
- **Zero-destruction cache & external-OBS boundaries:** Never delete a raw cache MP4 when `parsed.kills > 0 && parsed.events.is_empty()` (`BatchOutcome::PreserveCacheError`). Never mutate, write registry preferences for, or restart external bring-your-own OBS (`managed_obs_pid == 0` or `collection != "PUBGAutoRec"`). Never write `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` silently at startup — only on explicit user action, with one-click removal.
- **Redaction red line:** Every file written into a Diagnostic ZIP (`agent.md`, `summary.json`, `config.sanitized.json`, `rough_cut_queue.json`, `app.log`, `prev.log`, `obs-logs/*.txt`) MUST pass through `diagnostics::sanitize_diagnostic_text` / recursive `serde_json::Value` string-leaf redaction. Never read `<plugins_dir>/*/data/secrets/`, `%TEMP%/pubgautorec-secrets-*`, `.mp4`, or `.demo` files.
- **Non-blocking main loop:** Hardware probes, OBS property queries, `GetStats`, and ZIP packaging MUST have bounded timeouts and execute off the UI/recording hot path.

## Review Focus

1. **PUBG `2612.x` replay with empty `RecordUserNickName`, clan-tagged event names, missing `ReplaySummary`, or `kills > 0 && events.is_empty()`:** Pass 2 MUST still match via Tier 1 (`NetId`) or Tier 2 (`MD5(NetId)`) when `RecordUserNickName` is empty, MUST keep `player_nickname_override` strictly as a Tier-3 empty-nickname fallback (never overriding populated `RecordUserNickName`), and `recorder_loop` MUST preserve the raw cache MP4 (`PreserveCacheError`) instead of deleting it when `kills > 0 && events.is_empty()` (pinned in Task 2 & Task 6).
2. **Ryzen 780M/890M APU (2–4 GB UMA) + RTX 4070 Laptop hybrid GPU where portable OBS runs on iGPU and logs `NV_ENC_ERR_UNSUPPORTED_DEVICE` alongside stale pre-launch OBS logs:** `gpu_probe` MUST classify the APU as `is_discrete = false` (`is_hybrid_laptop = true`), ignore logs older than the current managed OBS launch, flag `obs_running_on_igpu` + `nvenc_cuda_fallback` by comparing the D3D11 adapter to the selected encoder's target dGPU, and strip `\\?\` verbatim prefixes before touching `UserGpuPreferences` (pinned in Task 3).
3. **External BYO OBS (`managed_obs_pid == 0`) lacking `PUBG Window Capture` + OBS mid-session restart resetting cumulative `GetStats` frame counters:** Switching to `WindowWgc` on non-managed OBS MUST never kill/restart external OBS and must return an actionable warning; non-`WindowWgc` modes must silently skip missing `PUBG Window Capture`; and `compute_segment_lag_delta` MUST handle `end < start` without u64 underflow or NaN (pinned in Task 4 & Task 7).
4. **Windows Release GUI (`windows_subsystem = "windows"`) with failing `stdout`, 5 MB `latest.log` cap preserving `prev.log`, and redaction of CJK/space `Users` paths, `custom_mirror_url` creds, and `luid_hex`/`uuid`:** `FaultTolerantLogWriter` MUST capture logs into `TracingRingBuffer` + `latest.log` before `stdout` without short-circuiting, stop appending at 5 MB without clobbering `prev.log`, and recursive JSON-leaf + text redaction MUST scrub every secret/username across `agent.md` and all JSON/log files while keeping every JSON file valid and leaving `luid_hex`/`uuid` intact (pinned in Task 5).
5. **Symmetrical `"remove"` GPU-preference restart + stale iGPU badge refresh + revealing Diagnostic ZIP saved outside `app_root` (e.g. Desktop):** `set_obs_gpu_preference("remove")` MUST symmetrically trigger `RecorderCmd::RestartManagedObs` and clear `restart_pending` once the new OBS connects (`EVENT_GPU_DIAGNOSTICS_UPDATED` + `obs-status -> idle` refetch), and `export_diagnostic_zip(..., reveal_after_export: true)` MUST invoke `reveal_item_in_dir` directly so paths outside `app_root` are revealed without hitting `open_folder`'s allowlist (pinned in Task 7 & Task 8).

---

## File Map

| Area | Create | Modify |
| :--- | :--- | :--- |
| Version, Deps & Config Schema | — | `Cargo.toml`, `crates/pubgautorec-core/Cargo.toml`, `package.json`, `src-tauri/tauri.conf.json`, `plugins/*/plugin.json`, `crates/pubgautorec-core/src/{lib.rs,config.rs}`, `src-tauri/src/{tray.rs,commands.rs}` |
| PUBG `2612.x` Replay Parser | — | `crates/pubgautorec-core/src/pubg_demo.rs` |
| GPU & Encoder Prober + Optimus | `crates/pubgautorec-core/src/gpu_probe.rs` | `crates/pubgautorec-core/src/lib.rs` |
| OBS Capture, Presets & Stats | — | `crates/pubgautorec-core/src/obs_controller.rs`, `obs-templates/{scene-template.json,global.ini}` |
| Logging, Redaction & Diag ZIP | `crates/pubgautorec-core/src/diagnostics.rs` | `crates/pubgautorec-core/src/lib.rs` |
| Recorder Guard & Stats Deltas | — | `crates/pubgautorec-core/src/recorder_loop.rs` |
| Tauri Runtime, Discovery & IPC | — | `src-tauri/src/{lib.rs,commands.rs}` |
| Frontend IPC, Types & Store | — | `src/types/ipc.ts`, `src/lib/ipc.ts`, `src/store/useAppStore.ts`, `src/App.tsx`, `src/store/__tests__/useAppStore.test.ts` |
| Frontend TopBar & SettingsModal | `src/components/__tests__/Alpha04SettingsAndTopBar.test.tsx` | `src/components/{TopBar.tsx,SettingsModal.tsx}`, `src/components/__tests__/{Alpha03Workbench.test.tsx,SettingsAndMontage.test.tsx}` |
| Packaging, CI & Release Docs | — | `scripts/package-portable.ps1`, `.github/workflows/build-windows.yml`, `CHANGELOG.md`, `README.md` |

---

### Task 1: Version Sync (`alpha0.4` / `0.4.0-alpha.4`), Cargo Dependencies & Backward-Compatible Config Schema

**Files:**
- Modify: `Cargo.toml:13-15`
- Modify: `crates/pubgautorec-core/Cargo.toml:6-27`
- Modify: `package.json:1-6`
- Modify: `src-tauri/tauri.conf.json:1-18`
- Modify: `plugins/webdav/plugin.json:1-7`, `plugins/pan115/plugin.json:1-7`, `plugins/bilibili/plugin.json:1-7`, `plugins/douyin-assist/plugin.json:1-7`
- Modify: `crates/pubgautorec-core/src/lib.rs:1-3`
- Modify: `crates/pubgautorec-core/src/config.rs:117-125`, `config.rs:635-845`
- Modify: `crates/pubgautorec-core/src/obs_controller.rs:307-316,1411-1444` (compile-only placeholder arm for `CaptureMode::WindowWgc`; full WGC behavior in Task 4)
- Modify: `src-tauri/src/tray.rs:61-62`
- Modify: `src-tauri/src/commands.rs:2820-2830`

**Interfaces:**
- Consumes: Existing `AppConfig`, `CaptureMode`, `APP_DISPLAY_VERSION`, `APP_SEMVER` in `pubgautorec-core`.
- Produces:
  - `pub const APP_DISPLAY_VERSION: &str = "alpha0.4";`
  - `pub const APP_SEMVER: &str = "0.4.0-alpha.4";`
  - `CaptureMode::{Game, GameFullscreen, WindowWgc, Display}` (`#[serde(rename_all = "snake_case")]`, serializing `WindowWgc` as `"window_wgc"`).
  - Crates available to `pubgautorec-core`: `md-5 = "0.10"`, `regex = "1"`, `zip = { version = "2", default-features = false, features = ["deflate"] }`, and Windows `windows-sys` features `Win32_System_LibraryLoader` + `Win32_System_Registry`.

- [ ] **Step 1: Write failing version & `CaptureMode::WindowWgc` schema test in `crates/pubgautorec-core/src/config.rs`**

```rust
// crates/pubgautorec-core/src/config.rs (in #[cfg(test)])
#[test]
fn version_constants_match_alpha04_and_capture_mode_window_wgc_round_trips() {
    assert_eq!(APP_DISPLAY_VERSION, "alpha0.4");
    assert_eq!(APP_SEMVER, "0.4.0-alpha.4");

    // Legacy alpha0.3 config JSON without any alpha0.4 fields deserializes cleanly
    let legacy_json = r#"{
        "schema_version": 1,
        "capture_mode": "game_fullscreen",
        "obs_ws_port": 44551,
        "record_mic": true,
        "close_to_tray": true
    }"#;
    let cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(cfg.capture_mode, CaptureMode::GameFullscreen);

    // New 4th mode WindowWgc round-trips as "window_wgc"
    let mode: CaptureMode = serde_json::from_str("\"window_wgc\"").unwrap();
    assert_eq!(mode, CaptureMode::WindowWgc);
    assert_eq!(serde_json::to_string(&CaptureMode::WindowWgc).unwrap(), "\"window_wgc\"");
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pubgautorec-core version_constants_match_alpha04`
Expected: FAIL (compile error: `CaptureMode::WindowWgc` not found; version mismatch).

- [ ] **Step 3: Bump versions, declare Cargo dependencies, and add `CaptureMode::WindowWgc`**

1. Set workspace version `"0.4.0-alpha.4"` in `Cargo.toml:14`, `"version": "0.4.0-alpha.4"` in `package.json:4`, `"version": "0.4.0-alpha.4"` and `"title": "PUBGAutoRec alpha0.4"` in `src-tauri/tauri.conf.json:4,15`, and `"version": "0.4.0"` in all four `plugins/*/plugin.json`.
2. In `crates/pubgautorec-core/Cargo.toml`:
   - Add under `[dependencies]`:
     - `md-5 = "0.10"`
     - `regex = "1"`
     - `zip = { version = "2", default-features = false, features = ["deflate"] }`
   - Extend `[target.'cfg(windows)'.dependencies]` `windows-sys` features with `"Win32_System_LibraryLoader"` and `"Win32_System_Registry"`.
3. Update `APP_DISPLAY_VERSION = "alpha0.4"` and `APP_SEMVER = "0.4.0-alpha.4"` in `crates/pubgautorec-core/src/lib.rs:1-2`.
4. Add `WindowWgc` variant to `CaptureMode` in `crates/pubgautorec-core/src/config.rs:119-124`. Update the existing `match config.capture_mode` arms in `crates/pubgautorec-core/src/obs_controller.rs:307-315,1411-1443` temporarily so workspace compiles cleanly (Task 4 completes full `WindowWgc` behavior).
5. Update existing version assertions in `config.rs:639-640,834-835`, `src-tauri/src/commands.rs:2825-2826`, and doc comment in `src-tauri/src/tray.rs:61`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core config::tests && cargo check --workspace`
Expected: PASS (all config tests pass and entire workspace compiles cleanly).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/pubgautorec-core/ package.json src-tauri/tauri.conf.json src-tauri/src/tray.rs src-tauri/src/commands.rs plugins/*/plugin.json
git commit -m "feat(core): bump version to alpha0.4, add zip/md5/regex deps, and add CaptureMode::WindowWgc"
```

---

### Task 2: PUBG `2612.x` Two-Pass Replay Parser, 3-Tier `PlayerIdentity`, `bAllDeadOrWin` Fix & Regression Fixture

**Files:**
- Modify: `crates/pubgautorec-core/src/pubg_demo.rs:41-295`, `pubg_demo.rs:488-799`, `pubg_demo.rs:882-894`, `pubg_demo.rs:924-1326`

**Interfaces:**
- Consumes: `md5::{Digest, Md5}` (`md-5` crate from Task 1), `AppError`, `crate::planner::build_rough_cut_plan` (in tests).
- Produces:
  - Extended `ParsedDemo`: adds `#[serde(default)] pub summary_kills: Option<u32>` and `#[serde(default)] pub identity_tier: Option<String>` (`"net_id" | "md5_net_id" | "nickname"`).
  - `pub fn strip_clan_tag(name: &str) -> &str` (strips leading `^\[[^\]]+\]\s+`, e.g. `"[NEXT] 91_MrDeng"` → `"91_MrDeng"`).
  - Two-pass `pub fn parse_demo_dir(demo_dir: &Path, nickname_override: Option<&str>) -> Result<ParsedDemo, AppError>` supporting:
    - Base64 plain JSON → `+1` byte-shifted JSON fallback (`decode_json_map_plain_or_shifted`);
    - Natural numeric file sorting (`list_files_natural_sorted`);
    - Pass 1 best non-stub `ReplaySummary*` selection by `(is_populated, time1_ms, numeric_suffix)`;
    - Pass 2 `!identity.is_empty()` guard, `DBNO*`/`groggy*`/`"bDBNO": true` classification, 3-tier `PlayerIdentity` (`NetId` > `MD5(NetId)` > clan-tag-stripped nickname with `player_nickname_override` strictly as Tier-3 empty-nick fallback), and solo-only `bAllDeadOrWin` rank-1 inference.

- [ ] **Step 1: Write failing tests in `crates/pubgautorec-core/src/pubg_demo.rs` (real-format `2612.x` fixture + Review Focus #1)**

```rust
// crates/pubgautorec-core/src/pubg_demo.rs (in #[cfg(test)])
// Add helper `write_shifted_b64_event(path, id, group, time1_ms, payload_json)` that UE4-wraps
// Base64(le_len + bytes.wrapping_sub(1) + NUL) to mirror 2612.x shifted ReplaySummary*.
#[test]
fn parses_pubg_2612_fixture_with_clan_tags_dbno_shifted_summaries_and_plans_clips() {
    let tmp = tempfile::tempdir().unwrap();
    let net_id = "76561199043431921";
    let md5_hex = format!("{:x}", md5::Md5::digest(net_id.as_bytes()));
    assert_eq!(md5_hex, "59946ce74e5ec06ced3fa5a6636dae46");
    // Write PUBG.replayinfo (Baltic_Main, squad, LengthInMS=971257, bAllDeadOrWin=true,
    // RecordUserNickName="TestPlayer", RecordUserId=md5_hex), shifted ReplaySummary0 (zero stub) +
    // ReplaySummary1/2 (numPlayers=100, ranking=12, numKills=8, recordUserId=net_id), and 16 events
    // across 6 clusters (>70s apart under default pre=30s/post=10s/merge_gap=25s -> 65s merge span):
    // - C1: DBNO0=120s, kill0=125s, DBNO1=130s, kill1=135s
    // - C2: DBNO2=300s, kill2=305s, DBNO3=310s, kill3=315s
    // - C3: DBNO4=500s, kill4=505s
    // - C4: DBNO5=680s, kill5=685s
    // - C5: DBNO6=850s, kill6=855s, kill7=860s
    // - C6: kill8=965s (bluezone self-death for net_id)
    // plus 1 unrelated kill9 at 400s with killerNetId="other1", killerName="[OTHER] TestPlayer".
    let parsed = parse_demo_dir(tmp.path(), None).unwrap();
    assert_eq!((parsed.kills, parsed.summary_kills, parsed.rank), (8, Some(8), Some(12)));
    assert_eq!(parsed.identity_tier.as_deref(), Some("net_id"));
    assert_eq!(parsed.events.len(), 16); // 7 Knockout + 8 Kill + 1 Death
    assert_eq!(parsed.events.iter().filter(|e| e.event_type == EventType::Knockout).count(), 7);
    assert_eq!(parsed.events.iter().filter(|e| e.event_type == EventType::Kill).count(), 8);
    assert_eq!(parsed.events.iter().filter(|e| e.event_type == EventType::Death).count(), 1);
    let plan = crate::planner::build_rough_cut_plan(crate::planner::PlanInput {
        match_started_at_ms: parsed.started_at_ms, match_duration_sec: parsed.match_duration_sec,
        recording_start_utc_ms: parsed.started_at_ms - 5_000, video_duration_sec: Some(980.0),
        demo_events: &parsed.events, manual_marks_ms: &[], config: &crate::config::AppConfig::default(),
    });
    assert_eq!(plan.clips.len(), 6);
}

#[test]
fn matches_md5_tier2_with_empty_nickname_and_blocks_squad_all_dead_or_win_false_rank_one() {
    // Empty RecordUserNickName, RecordUserId=md5(net_id), no ReplaySummary, squad-fpp + bAllDeadOrWin=true,
    // plus 1 UUID-named event with unknown group and inner `"bDBNO": true` for net_id.
    let parsed = parse_demo_dir(tmp.path(), None).unwrap();
    assert_eq!(parsed.events.len(), 1);
    assert_eq!(parsed.events[0].event_type, EventType::Knockout);
    assert_eq!(parsed.identity_tier.as_deref(), Some("md5_net_id"));
    assert_eq!(parsed.rank, None);
}

#[test]
fn natural_sort_orders_summary10_after_summary2_and_strips_clan_tag_on_tier3() {
    assert_eq!(strip_clan_tag("[NEXT] 91_MrDeng"), "91_MrDeng");
    assert_eq!(strip_clan_tag("[AB-1] Player"), "Player");
    assert_eq!(strip_clan_tag("[NoSpace]Nick"), "[NoSpace]Nick");
    // ReplaySummary2 (time1=500s, kills=2, rank=5) vs ReplaySummary10 (time1=500s, kills=6, rank=3)
    // + DBNO0 with empty net_id & instigatorName="[PRO] Hero" against RecordUserNickName="Hero":
    let parsed = parse_demo_dir(tmp.path(), None).unwrap();
    assert_eq!((parsed.kills, parsed.rank, parsed.events.len()), (6, Some(3), 1));
    assert_eq!(parsed.identity_tier.as_deref(), Some("nickname"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core pubg_demo::tests`
Expected: FAIL (compile error: `summary_kills`, `identity_tier`, `strip_clan_tag` missing).

- [ ] **Step 3: Implement two-pass `parse_demo_dir`, 3-tier `PlayerIdentity`, and `+1` Base64 fallback in `crates/pubgautorec-core/src/pubg_demo.rs`**

1. Extend `ParsedDemo` with `#[serde(default)] pub summary_kills: Option<u32>` and `#[serde(default)] pub identity_tier: Option<String>`. Add `#[serde(rename = "RecordUserId", default)] record_user_id: String` to `ReplayInfo`.
2. Implement `decode_json_map_plain_or_shifted(bytes: &[u8]) -> Option<Map<String, Value>>`: try `extract_json_slice(bytes)` → `serde_json::from_str`; on failure fallback to `deobfuscate_legacy_data(bytes)` → `serde_json::from_str`. Call it inside `decode_outer_data_to_map` right after `decode_base64_str`.
3. Implement `list_files_natural_sorted(dir: &Path) -> Vec<PathBuf>` splitting each filename into `(lowercase_alpha_prefix, trailing_u64_option, raw_name)` so `ReplaySummary0 < ReplaySummary1 < ReplaySummary2 < ReplaySummary10`.
4. Implement `pub fn strip_clan_tag(name: &str) -> &str` stripping a leading `[...] ` (brackets followed by ≥1 whitespace) without using regex (fast zero-alloc byte scan) and `struct PlayerIdentity { net_id: Option<String>, record_user_id_md5: Option<String>, nicknames: Vec<String> }`:
   - `record_user_id_md5`: lowercased `replay_info.record_user_id.trim()`, accepted only when length == 32 and all ASCII hex digits.
   - `nicknames`: **strictly preserve `alpha0.3` Option (a)** — use `RecordUserNickName` when non-empty; ONLY use `nickname_override` when `RecordUserNickName` is empty; store both trimmed original and `strip_clan_tag` stripped forms (deduplicated).
   - `is_empty(&self) -> bool`: true iff `net_id.is_none() && record_user_id_md5.is_none() && nicknames.is_empty()`.
   - `matches(&self, event_net_id: &str, event_name: &str) -> (bool, Option<IdentityTier>)`:
     - Tier 1 (`NetId`): if `self.net_id` is `Some(ref my_id)` and `!event_net_id.trim().is_empty()`, return `(event_net_id.trim() == my_id, Some(IdentityTier::NetId))` (definitive — never fall through to nickname on NetId mismatch!).
     - Tier 2 (`Md5NetId`): else if `self.net_id.is_none()`, `self.record_user_id_md5` is `Some(ref my_md5)`, and `!event_net_id.trim().is_empty()`, compute lowercase MD5 hex of `event_net_id.trim()` via `md5::Md5` and return `(computed == *my_md5, Some(IdentityTier::Md5NetId))`.
     - Tier 3 (`Nickname`): compare `strip_clan_tag(event_name.trim())` (and raw trimmed `event_name`) case-insensitively against non-empty `self.nicknames`.
5. Refactor `parse_demo_dir` into Two Passes:
   - **Pass 1 (ReplaySummary aggregation):** Scan `events/` via `list_files_natural_sorted` (fallback `data/ReplaySummary*` if no `events/ReplaySummary*` yielded a candidate). For each summary, decode payload and extract `(is_populated, time1_ms, numeric_suffix, kills, rank, record_user_net_id)` where `is_populated = num_players > 0 || num_teams > 0 || rank.unwrap_or(0) > 0 || kills.unwrap_or(0) > 0`. Select maximum candidate by `(is_populated, time1_ms, numeric_suffix)`. Extract `record_user_net_id` checking top-level `recordUserId`/`RecordUserId`, then matched `playerStateSummaries` entry `uniqueId`/`accountId`, then `entries[0]` when `entries.len() == 1`.
   - **Pass 2 (Combat events):** Guard with `if identity.is_empty() { continue; }`. In `classify_event_file`, map `lower_name.starts_with("dbno")` and `group == "dbno"` to `EventFileKind::Groggy`; if `classify_event_file` returns `None`, peek inner payload and if key `bDBNO` (case-insensitive) is `Value::Bool(true)`, classify as `EventFileKind::Groggy`. Extend `parse_event_payload` to return `EventParticipants { actor_net_id, actor_name, target_net_id, target_name }` with keys (`instigatorNetId`/`killerNetId`/`attackerNetId`, `instigatorName`/`killerName`/`attackerName`, `victimNetId`, `victimName`) and positional fallbacks `[0]`, `[1]`, `[2]`, `[3]`. Track highest/first matched `IdentityTier` for `parsed.identity_tier`.
6. Fix `bAllDeadOrWin` rank-1 fallback: infer `Some(1)` ONLY when `summary_rank.is_none() && replay_info.all_dead_or_win && is_solo_mode(&mode) && !events.is_empty() && !has_self_death` (where `is_solo_mode` matches `mode.to_ascii_lowercase().starts_with("solo")`).
7. Verify existing `alpha0.3` test `nickname_override_applies_only_when_replayinfo_nickname_is_missing` still passes unchanged!

- [ ] **Step 4: Run all `pubg_demo` tests to verify they pass**

Run: `cargo test -p pubgautorec-core pubg_demo::tests`
Expected: PASS (all legacy + all new `2612.x` tests pass, including `nickname_override_applies_only_when_replayinfo_nickname_is_missing`).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/pubg_demo.rs
git commit -m "fix(demo): implement two-pass PUBG 2612.x parser with DBNO, 3-tier NetId/MD5 identity, and ReplaySummary selection"
```

---

### Task 3: Windows DXGI GPU Prober, OBS `30.2.3` Native Encoder Probing & Hybrid-Laptop / Optimus Diagnostics (`gpu_probe.rs`)

**Files:**
- Create: `crates/pubgautorec-core/src/gpu_probe.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod gpu_probe;`)

**Interfaces:**
- Consumes: `crate::obs_controller::ObsEncoder`, `crate::AppError`, `windows-sys` (`Win32_System_LibraryLoader`, `Win32_System_Registry`, `Win32_Foundation`) on Windows.
- Produces:
  - `pub struct GpuAdapterInfo { pub index: u32, pub name: String, pub vendor_id: u32, pub device_id: u32, pub dedicated_vram_mb: u64, pub luid_hex: String, pub is_discrete: bool }`
  - `pub struct EncoderProbeDetail { pub encoder: ObsEncoder, pub available: bool, pub method: String, pub detail: String }`
  - `pub enum ObsGpuPreference { NotSet, PowerSaving, HighPerformance, Unknown }` (`#[serde(rename_all = "snake_case")]`)
  - `pub struct ObsLogGpuInfo { pub d3d11_adapter: Option<String>, pub nvenc_cuda_fallback: bool, pub log_file: Option<String> }`
  - `pub struct GpuDiagnostics { pub adapters: Vec<GpuAdapterInfo>, pub is_hybrid_laptop: bool, pub selected_encoder: ObsEncoder, pub selected_encoder_id: String, pub encoder_probes: Vec<EncoderProbeDetail>, pub obs_gpu_preference: ObsGpuPreference, pub obs_actual_d3d11_adapter: Option<String>, pub nvenc_cuda_fallback: bool, pub obs_running_on_igpu: bool, pub is_managed_portable_obs: bool, pub restart_pending: bool, pub warning_message: Option<String> }` (`#[serde(default)]` with manual `impl Default` setting `selected_encoder: ObsEncoder::ObsX264`, `selected_encoder_id: "obs_x264".into()`, `obs_gpu_preference: ObsGpuPreference::NotSet`)
  - `pub trait GpuProbeEnv: Send + Sync` (methods: `enumerate_dxgi_adapters(&self) -> Vec<GpuAdapterInfo>`, `run_obs_helper(&self, exe: &Path, timeout: Duration) -> Option<String>`, `can_load_dll(&self, dll_name: &str) -> bool`, `read_gpu_preference(&self, obs_exe: &Path) -> ObsGpuPreference`)
  - `pub fn is_nvenc_blacklisted(device_id: u32) -> bool`
  - `pub fn classify_adapters_and_hybrid(raw: &mut [GpuAdapterInfo]) -> bool`
  - `pub fn parse_nvenc_test_output(stdout: &str) -> bool`
  - `pub fn parse_amf_test_output(stdout: &str) -> bool`
  - `pub fn parse_qsv_test_output(stdout: &str) -> bool`
  - `pub fn probe_hardware_with_env(obs_root: Option<&Path>, env: &dyn GpuProbeEnv) -> GpuDiagnostics`
  - `pub fn probe_system_gpu_and_encoders(obs_root: Option<&Path>) -> GpuDiagnostics`
  - `pub fn parse_latest_obs_log_gpu_info(obs_root: &Path, launched_after_ms: Option<i64>) -> ObsLogGpuInfo`
  - `pub fn evaluate_obs_gpu_mismatch(diag: &mut GpuDiagnostics)`
  - `pub fn normalize_win32_registry_path(path: &Path) -> String`
  - `pub fn read_obs_gpu_preference(obs_exe_path: &Path) -> ObsGpuPreference`
  - `pub fn write_obs_gpu_preference(obs_exe_path: &Path, mode: &str) -> Result<ObsGpuPreference, AppError>`

- [ ] **Step 1: Write failing unit tests in `crates/pubgautorec-core/src/gpu_probe.rs` (including Review Focus #2: Ryzen 780M 4 GB UMA + RTX 4070 Laptop, stale logs, `NV_ENC_ERR_UNSUPPORTED_DEVICE`, `\\?\` stripping)**

```rust
// crates/pubgautorec-core/src/gpu_probe.rs (in #[cfg(test)])
#[test]
fn classifies_ryzen_780m_4gb_uma_plus_rtx_4070_laptop_as_hybrid_and_detects_igpu_mismatch() {
    let mut adapters = vec![
        adapter(0, "AMD Radeon(TM) 780M Graphics", 0x1002, 0x15BF, 4096),
        adapter(1, "NVIDIA GeForce RTX 4070 Laptop GPU", 0x10DE, 0x2860, 8192),
    ];
    assert!(classify_adapters_and_hybrid(&mut adapters));
    assert!((adapters[0].is_discrete, adapters[1].is_discrete) == (false, true));

    let mut diag = GpuDiagnostics {
        adapters, is_hybrid_laptop: true, selected_encoder: ObsEncoder::JimNvenc,
        selected_encoder_id: "jim_nvenc".into(),
        obs_actual_d3d11_adapter: Some("AMD Radeon(TM) 780M Graphics".into()),
        nvenc_cuda_fallback: true, ..Default::default()
    };
    evaluate_obs_gpu_mismatch(&mut diag);
    assert!(diag.obs_running_on_igpu);
    assert!(diag.warning_message.as_deref().unwrap_or("").contains("核显"));

    diag.obs_actual_d3d11_adapter = Some("NVIDIA GeForce RTX 4070 Laptop GPU".into());
    diag.nvenc_cuda_fallback = false;
    evaluate_obs_gpu_mismatch(&mut diag);
    assert!(!diag.obs_running_on_igpu && diag.warning_message.is_none());
}

#[test]
fn filters_blacklisted_mx150_parses_obs_helper_ini_and_falls_back_in_priority_order() {
    assert!(is_nvenc_blacklisted(0x1D10) && is_nvenc_blacklisted(0x1D01) && !is_nvenc_blacklisted(0x2860));
    assert!(parse_nvenc_test_output("[0]\nis_nvidia=true\n") && !parse_nvenc_test_output(""));
    assert!(parse_amf_test_output("[0]\nis_amd=true\nsupports_avc=true\n") && !parse_amf_test_output("[error]\nstring=err\n"));
    assert!(parse_qsv_test_output("[0]\nis_intel=true\n") && !parse_qsv_test_output("[error]\nstring=No Intel\n"));

    // MockGpuProbeEnv with blacklisted MX150 (0x1D10) + Intel UHD (0x8086, QSV ok) -> skips NVENC, picks ObsQsv11
    let diag = probe_hardware_with_env(None, &mock_mx150_plus_intel_qsv_env());
    assert_eq!(diag.selected_encoder, ObsEncoder::ObsQsv11);
    assert_eq!(diag.selected_encoder_id, diag.selected_encoder.as_obs_id());
}

#[test]
fn parses_post_launch_obs_log_for_d3d11_and_nv_enc_err_unsupported_device_ignoring_stale_logs() {
    // Write stale log + fresh log under <tmp>/config/obs-studio/logs/ containing
    // `Loading up D3D11 on adapter AMD Radeon(TM) 780M Graphics (0)` and `NV_ENC_ERR_UNSUPPORTED_DEVICE`.
    let future_ms = chrono::Utc::now().timestamp_millis() + 60_000;
    let skipped = parse_latest_obs_log_gpu_info(tmp.path(), Some(future_ms));
    assert!(skipped.d3d11_adapter.is_none() && !skipped.nvenc_cuda_fallback);

    let parsed = parse_latest_obs_log_gpu_info(tmp.path(), Some(0));
    assert_eq!(parsed.d3d11_adapter.as_deref(), Some("AMD Radeon(TM) 780M Graphics"));
    assert!(parsed.nvenc_cuda_fallback);
}

#[test]
fn strips_windows_verbatim_prefix_for_directx_registry_key() {
    assert_eq!(normalize_win32_registry_path(Path::new(r"\\?\D:\PUBGAutoRec\obs-portable\bin\64bit\obs64.exe")), r"D:\PUBGAutoRec\obs-portable\bin\64bit\obs64.exe");
    assert_eq!(normalize_win32_registry_path(Path::new(r"C:\Games\obs64.exe")), r"C:\Games\obs64.exe");
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core gpu_probe`
Expected: FAIL (module `gpu_probe` does not exist).

- [ ] **Step 3: Implement `crates/pubgautorec-core/src/gpu_probe.rs` and export in `lib.rs`**

1. Export `pub mod gpu_probe;` in `crates/pubgautorec-core/src/lib.rs`.
2. Implement deterministic `classify_adapters_and_hybrid`:
   - Vendor `0x10DE` (NVIDIA) → `is_discrete = true`.
   - Vendor `0x8086` (Intel) → `is_discrete = false` unless name contains `"arc"` (CI) && NOT (`"uhd"` / `"iris"` / `"hd graphics"`) && (`dedicated_vram_mb >= 2048` || discrete Arc model token `"a3"`/`"a5"`/`"a7"`/`"b5"`/`"pro"`).
   - Vendor `0x1002` (AMD) → `is_discrete = false` if name matches APU/iGPU (`"radeon(tm) graphics"`, `"radeon graphics"`, `"780m"`, `"890m"`, `"760m"`, `"680m"`, `"660m"`, `"vega"` without `"rx "`/`"radeon pro"`/`"firepro"`), OR another vendor adapter has strictly higher `dedicated_vram_mb` and is discrete; otherwise `is_discrete = true`.
   - `is_hybrid_laptop = adapters.len() >= 2 && adapters.iter().any(|a| a.is_discrete) && adapters.iter().any(|a| !a.is_discrete)`.
3. Implement `is_nvenc_blacklisted(device_id)` matching OBS `30.2.3` `obs-ffmpeg.c:85-129` (non-NVENC GeForce GT/MX Pascal/Turing/Ampere device IDs: `0x1D01`, `0x1D02`, `0x1D10`, `0x1D11`, `0x1D12`, `0x1D13`, `0x1D16`, `0x1D52`, `0x1C94`, `0x1C96`, `0x1F97`, `0x1F98`, `0x1F9C`, `0x1F9F`, `0x25A6`, `0x25A7`).
4. Implement helper INI parsers (`parse_nvenc_test_output`, `parse_amf_test_output`, `parse_qsv_test_output`) and `probe_hardware_with_env` following Spec §5.2C.2:
   - NVENC: DXGI has `0x10DE && !is_nvenc_blacklisted(device_id)` AND (`obs-nvenc-test.exe` returns `is_nvidia=true` within 4s, OR in `lite` without exe, `can_load_dll("nvEncodeAPI64.dll")`).
   - AMF: DXGI has `0x1002` AND (`obs-amf-test.exe` has no `[error]` and `supports_avc=true` within 4s, OR `lite` `can_load_dll("amfrt64.dll")`).
   - QSV: DXGI has `0x8086` AND (`obs-qsv-test.exe` has no `[error]` and `is_intel=true` within 6s, OR `lite` fallback when NVENC & AMF unavailable).
   - Priority: `JimNvenc` > `AmdAmfH264` > `ObsQsv11` > `ObsX264`; set `selected_encoder_id = selected_encoder.as_obs_id().to_string()`.
5. Implement `parse_latest_obs_log_gpu_info(obs_root, launched_after_ms)`: scan `<obs_root>/config/obs-studio/logs/*.txt`, filter strictly to files whose modified/created timestamp (ms) is `>= launched_after_ms` (callers capture `launched_after_ms` immediately before `ensure_obs_running` so pre-launch stale logs are never misread), pick newest by mtime, extract adapter name after `"Loading up D3D11 on adapter "` stripping trailing `" (<idx>)"`, and set `nvenc_cuda_fallback = true` if log contains `"NV_ENC_ERR_UNSUPPORTED_DEVICE"`, `"falling back to non-texture encoder"`, or `"obs_nvenc_h264_cuda"`.
6. Implement `evaluate_obs_gpu_mismatch`: when `is_hybrid_laptop`, determine target discrete GPU(s) for `selected_encoder` (`JimNvenc` → non-blacklisted NVIDIA dGPU; `AmdAmfH264` → AMD dGPU; `ObsQsv11` → Intel dGPU if present). Mark `obs_running_on_igpu = true` when `obs_actual_d3d11_adapter` is `Some(actual)` and does not match the target dGPU (or matches a non-discrete adapter). Populate concise Chinese `warning_message` whenever `obs_running_on_igpu`, `nvenc_cuda_fallback`, `obs_gpu_preference == PowerSaving`, or `selected_encoder == ObsX264`.
7. Implement `normalize_win32_registry_path` (strip leading `\\?\` except `\\?\UNC\`) and `#[cfg(windows)]` DXGI COM vtable enumeration (`LoadLibraryW("dxgi.dll")` + `CreateDXGIFactory1` skipping `DXGI_ADAPTER_FLAG_SOFTWARE` and `VendorId == 0x1414`) + Win32 Registry `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` read (`read_obs_gpu_preference`) and explicit write/delete (`write_obs_gpu_preference`: `"high_performance"` → `"GpuPreference=2;"`, `"remove"` → `RegDeleteValueW`, ignoring `ERROR_FILE_NOT_FOUND`). On non-Windows, return `NotSet` / `Err` cleanly.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core gpu_probe::tests`
Expected: PASS (all unit tests pass on Linux & Windows).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/gpu_probe.rs crates/pubgautorec-core/src/lib.rs
git commit -m "feat(core): add Windows DXGI/OBS native hardware encoder probe and hybrid-GPU Optimus diagnostics"
```

---

### Task 4: OBS Approach A Capture Modes (`WindowWgc`, `priority: 0`, `limit_framerate: true`, `PreviewEnabled=false`), Dynamic Window/Monitor Discovery, Zero-3D-Contention Presets & 7-Field `GetStats`

**Files:**
- Modify: `crates/pubgautorec-core/src/obs_controller.rs:23-855`, `obs_controller.rs:1223-1447`, `obs_controller.rs:1530-2720`
- Modify: `crates/pubgautorec-core/src/recorder_loop.rs:1474-1522` (update `MockObsClient` for extended `ObsClient` trait)
- Modify: `src-tauri/src/lib.rs:213-335,534-560,649-654,770-776,892-898,1194-1201` (update `DisconnectedObsClient` and `sync_portable_obs_if_present`/`apply_capture_mode` call signatures)
- Modify: `obs-templates/scene-template.json`
- Modify: `obs-templates/global.ini`

**Interfaces:**
- Consumes: `CaptureMode::{Game, GameFullscreen, WindowWgc, Display}` from Task 1.
- Produces:
  - `pub const PUBG_OBS_WINDOW: &str = "PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe";`
  - `pub const OBS_WINDOW_CAPTURE_NAME: &str = "PUBG Window Capture";`
  - `pub const OBS_FALLBACK_MONITOR_ID: &str = r"\\.\DISPLAY1";`
  - `pub const MISSING_WINDOW_CAPTURE_ERR_PREFIX: &str = "MISSING_WINDOW_CAPTURE_SOURCE:";`
  - Fixed `ObsEncoder::as_obs_id()`: `"jim_nvenc"`, `"h264_texture_amf"`, `"obs_qsv11_v2"`, `"obs_x264"`.
  - `pub struct ObsStats { pub active_fps: f64, pub avg_frame_render_ms: f64, pub render_skipped_frames: u64, pub render_total_frames: u64, pub output_skipped_frames: u64, pub output_total_frames: u64, pub cpu_usage: f64 }`
  - `pub struct SegmentLagDelta { pub render_skipped_delta: u64, pub render_total_delta: u64, pub render_lag_pct: f64, pub output_skipped_delta: u64, pub output_total_delta: u64, pub encode_lag_pct: f64 }`
  - `pub fn compute_segment_lag_delta(start: &ObsStats, end: &ObsStats) -> SegmentLagDelta`
  - `pub fn pick_pubg_obs_window(payload: &Value) -> Option<String>`
  - `pub fn pick_primary_monitor_id(payload: &Value) -> Option<String>`
  - `pub fn render_scene_json(display: DisplaySize, config: &AppConfig, is_hybrid_laptop: bool) -> String`
  - `pub fn sync_obs_portable_config(obs_root: &Path, display: DisplaySize, config: &AppConfig, encoder: ObsEncoder, cache_dir: &Path, is_hybrid_laptop: bool) -> Result<(), AppError>`
  - Extended `ObsClient` trait methods:
    - `apply_capture_mode(&self, mode: CaptureMode, is_hybrid_laptop: bool) -> Result<(), AppError>`
    - `discover_pubg_window(&self, input_name: &str) -> Result<Option<String>, AppError>`
    - `sync_pubg_window_target(&self, window_id: &str, has_pubg_audio_track: bool) -> Result<(), AppError>`
    - `discover_primary_monitor_id(&self) -> Result<Option<String>, AppError>`
    - `sync_display_capture_monitor(&self, monitor_id: &str, is_hybrid_laptop: bool) -> Result<(), AppError>`
    - `get_stats(&self) -> Result<ObsStats, AppError>`

- [ ] **Step 1: Write failing tests in `crates/pubgautorec-core/src/obs_controller.rs` (covering OBS `30.2.3` IDs, all 4 zero-3D-contention JSON presets, 3-source scene + `global.ini` `PreviewEnabled=false`, dynamic window/monitor pickers, 7-field `GetStats` + reset-safe lag delta, and Review Focus #3 missing `PUBG Window Capture` handling)**

```rust
// crates/pubgautorec-core/src/obs_controller.rs (in #[cfg(test)])
#[test]
fn alpha04_obs3023_encoder_ids_zero_3d_presets_and_preview_disabled_ini() {
    assert_eq!(ObsEncoder::JimNvenc.as_obs_id(), "jim_nvenc");
    assert_eq!(ObsEncoder::AmdAmfH264.as_obs_id(), "h264_texture_amf");
    assert_eq!(ObsEncoder::ObsQsv11.as_obs_id(), "obs_qsv11_v2");
    assert_eq!(ObsEncoder::ObsX264.as_obs_id(), "obs_x264");

    let nvenc: Value = serde_json::from_str(&render_record_encoder_json(ObsEncoder::JimNvenc)).unwrap();
    assert_eq!((&nvenc["rate_control"], &nvenc["cqp"], &nvenc["keyint_sec"], &nvenc["preset2"], &nvenc["tune"]), (&json!("CQP"), &json!(22), &json!(2), &json!("p3"), &json!("hq")));
    assert_eq!((&nvenc["multipass"], &nvenc["psycho_aq"], &nvenc["lookahead"], &nvenc["bf"], &nvenc["profile"]), (&json!("disabled"), &json!(false), &json!(false), &json!(0), &json!("high")));

    let amf: Value = serde_json::from_str(&render_record_encoder_json(ObsEncoder::AmdAmfH264)).unwrap();
    assert_eq!((&amf["cqp"], &amf["preset"], &amf["bf"], &amf["keyint_sec"]), (&json!(22), &json!("speed"), &json!(0), &json!(2)));

    let qsv: Value = serde_json::from_str(&render_record_encoder_json(ObsEncoder::ObsQsv11)).unwrap();
    assert_eq!((&qsv["rate_control"], &qsv["icq_quality"], &qsv["keyint_sec"], &qsv["target_usage"], &qsv["latency"], &qsv["bframes"]), (&json!("ICQ"), &json!(22), &json!(2), &json!("TU6"), &json!("normal"), &json!(0)));

    let x264: Value = serde_json::from_str(&render_record_encoder_json(ObsEncoder::ObsX264)).unwrap();
    assert_eq!((&x264["rate_control"], &x264["crf"], &x264["keyint_sec"], &x264["preset"], &x264["profile"]), (&json!("CRF"), &json!(23), &json!(2), &json!("superfast"), &json!("high")));

    assert!(render_global_ini().contains("PreviewEnabled=false"));
    assert!(fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../obs-templates/global.ini")).unwrap().contains("PreviewEnabled=false"));
}

#[test]
fn scene_json_and_template_contain_all_three_video_sources_priority_zero_and_wgc_cursor_key() {
    let mut cfg = AppConfig::default();
    cfg.capture_mode = CaptureMode::WindowWgc;
    cfg.capture_pubg_audio_track = true;
    let doc: Value = serde_json::from_str(&render_scene_json(DisplaySize { width: 2560, height: 1440 }, &cfg, true)).unwrap();
    let sources = doc["sources"].as_array().unwrap();
    let find = |n: &str| sources.iter().find(|s| s["name"] == n).unwrap();
    assert_eq!((&find(OBS_GAME_CAPTURE_NAME)["settings"]["window"], &find(OBS_GAME_CAPTURE_NAME)["settings"]["priority"], &find(OBS_GAME_CAPTURE_NAME)["settings"]["limit_framerate"]), (&json!("PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe"), &json!(0), &json!(true)));
    let wc = find(OBS_WINDOW_CAPTURE_NAME);
    assert_eq!((&wc["id"], &wc["settings"]["method"], &wc["settings"]["priority"], &wc["settings"]["cursor"], &wc["settings"]["client_area"]), (&json!("window_capture"), &json!(2), &json!(0), &json!(true), &json!(true)));
    assert!(wc["settings"].get("capture_cursor").is_none());
    assert_eq!((&find(OBS_DISPLAY_CAPTURE_NAME)["settings"]["method"], &find(OBS_DISPLAY_CAPTURE_NAME)["settings"]["monitor_id"]), (&json!(2), &json!(r"\\.\DISPLAY1")));
    assert_eq!(find(OBS_PUBG_AUDIO_NAME)["settings"]["priority"], 0);
}

#[test]
fn picks_pubg_unreal_window_primary_monitor_and_computes_reset_safe_lag_delta() {
    let win_payload = json!({ "propertyItems": [
        { "itemName": "[TslGame.exe]: ", "itemValue": ":AuxiliaryWnd:TslGame.exe", "itemEnabled": true },
        { "itemName": "[TslGame.exe]: PUBG：绝地求生 ", "itemValue": "PUBG：绝地求生 :UnrealWindow:TslGame.exe", "itemEnabled": true }
    ]});
    assert_eq!(pick_pubg_obs_window(&win_payload).as_deref(), Some("PUBG：绝地求生 :UnrealWindow:TslGame.exe"));

    let mon_payload = json!({ "propertyItems": [
        { "itemName": "DELL U2720Q: 2560x1440 @ 2560,0", "itemValue": r"\\?\DISPLAY#DEL#2", "itemEnabled": true },
        { "itemName": "BOE0A1F: 2560x1440 @ 0,0 (主显示器)", "itemValue": r"\\?\DISPLAY#BOE#1", "itemEnabled": true }
    ]});
    assert_eq!(pick_primary_monitor_id(&mon_payload).as_deref(), Some(r"\\?\DISPLAY#BOE#1"));

    let s = ObsStats { active_fps: 60.0, avg_frame_render_ms: 1.2, render_skipped_frames: 10, render_total_frames: 1000, output_skipped_frames: 5, output_total_frames: 1000, cpu_usage: 2.0 };
    let e = ObsStats { active_fps: 60.0, avg_frame_render_ms: 1.5, render_skipped_frames: 15, render_total_frames: 1500, output_skipped_frames: 7, output_total_frames: 1500, cpu_usage: 2.5 };
    let delta = compute_segment_lag_delta(&s, &e);
    assert_eq!((delta.render_skipped_delta, delta.render_total_delta), (5, 500));
    assert!((delta.render_lag_pct - 1.0).abs() < 1e-6);

    // OBS counter reset (end < start) falls back to 0-baseline without underflow
    let reset = ObsStats { active_fps: 60.0, avg_frame_render_ms: 1.0, render_skipped_frames: 2, render_total_frames: 200, output_skipped_frames: 1, output_total_frames: 200, cpu_usage: 1.5 };
    let rdelta = compute_segment_lag_delta(&e, &reset);
    assert_eq!((rdelta.render_skipped_delta, rdelta.render_total_delta), (2, 200));
    assert!((rdelta.render_lag_pct - 1.0).abs() < 1e-6);
}

#[tokio::test]
async fn obs_ws_client_reads_7_field_get_stats_and_handles_missing_window_capture_source() {
    // Mock WS server returns 7-field GetStats, sceneItemId 11 (Game) / 22 (Display), and code 600 error for OBS_WINDOW_CAPTURE_NAME.
    let stats = client.get_stats().await.unwrap();
    assert_eq!((stats.render_total_frames, stats.output_total_frames), (3600, 3600));
    client.apply_capture_mode(CaptureMode::Display, true).await.unwrap(); // tolerates missing Window Capture
    let err = client.apply_capture_mode(CaptureMode::WindowWgc, true).await.unwrap_err().to_string();
    assert!(err.contains(MISSING_WINDOW_CAPTURE_ERR_PREFIX), "got: {err}");
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core obs_controller::tests`
Expected: FAIL (compile errors and old assertions).

- [ ] **Step 3: Implement OBS `30.2.3` fixes in `obs_controller.rs`, `obs-templates/scene-template.json`, and `obs-templates/global.ini`**

1. Update constants (`PUBG_OBS_WINDOW` with trailing space, `OBS_WINDOW_CAPTURE_NAME`, `OBS_FALLBACK_MONITOR_ID`, `MISSING_WINDOW_CAPTURE_ERR_PREFIX`) and `ObsEncoder::as_obs_id()` (`h264_texture_amf`, `obs_qsv11_v2`).
2. Update `render_basic_ini` (`keyint_sec=2`), `render_record_encoder_json` (all 4 presets matching Spec §5.2D.1), and `render_global_ini` + `obs-templates/global.ini` (add `PreviewEnabled=false` under `[BasicWindow]`).
3. Update `render_scene_json(display, config, is_hybrid_laptop)` and `obs-templates/scene-template.json`:
   - Pre-populate all 3 video sources (`PUBG Game Capture` `...0001`, `PUBG Window Capture` `...0006`, `PUBG Display Capture` `...0004`) with full `bounds_type: 2`, `align: 5`, `bounds_align: 0`, `bounds: { x, y }`, setting `visible: true` ONLY on the active mode's item;
   - `PUBG Game Capture`: `priority: 0`, `limit_framerate: true`;
   - `PUBG Window Capture`: `window: PUBG_OBS_WINDOW`, `method: 2`, `priority: 0`, `cursor: true`, `client_area: true`, `force_sdr: false`;
   - `PUBG Display Capture`: `method: if is_hybrid_laptop { 2 } else { 0 }`, `monitor_id: OBS_FALLBACK_MONITOR_ID`, `capture_cursor: true`;
   - Track 4 `PUBG Game Audio`: `window: PUBG_OBS_WINDOW`, `priority: 0`;
   - In static `obs-templates/scene-template.json`: add `PUBG Window Capture` (`uuid: "7b2e1b30-4f10-4c9a-9a11-000000000006"`, scene item `id: 5`, `visible: false`, `bounds: { x: 1920.0, y: 1080.0 }`, `id_counter: 5`), update `PUBG Game Capture` (`window` trailing space, `priority: 0`, `limit_framerate: true`), and update `PUBG Display Capture` (`method: 0`, `monitor_id: "\\\\.\\DISPLAY1"`, `capture_cursor: true`).
4. Implement `pick_pubg_obs_window`, `pick_primary_monitor_id`, `ObsStats`, `SegmentLagDelta`, and `compute_segment_lag_delta` (when `end < start`, treat baseline as 0; denominator `delta_total.max(1)`).
5. Extend `ObsClient` trait & `ObsWsClient`:
   - `discover_pubg_window` (`GetInputPropertiesListPropertyItems(input_name, "window")` → `pick_pubg_obs_window`);
   - `sync_pubg_window_target` (`SetInputSettings` with `overlay: true` on `PUBG Game Capture` (`window`, `priority: 0`, `limit_framerate: true`), `PUBG Window Capture` (`window`, `priority: 0`, `method: 2`, `cursor: true`, `client_area: true`), and if `has_pubg_audio_track` on `PUBG Game Audio` (`window`, `priority: 0`); ignore missing optional sources gracefully);
   - `discover_primary_monitor_id` (`GetInputPropertiesListPropertyItems(OBS_DISPLAY_CAPTURE_NAME, "monitor_id")` → `pick_primary_monitor_id`);
   - `sync_display_capture_monitor(monitor_id, is_hybrid_laptop)` (`SetInputSettings` with `overlay: true` on `PUBG Display Capture` setting `monitor_id`, `method: if is_hybrid_laptop { 2 } else { 0 }`, `capture_cursor: true`);
   - `get_stats` (`GetStats` parsing all 7 fields);
   - `apply_capture_mode(mode, is_hybrid_laptop)`: query `GetSceneItemId` for Game, Display, and Window (`ok()` for Window so missing Window item only errors with `MISSING_WINDOW_CAPTURE_ERR_PREFIX` when `mode == CaptureMode::WindowWgc`, and is silently skipped for `Game`/`GameFullscreen`/`Display`); discover live PUBG window for `Game`/`WindowWgc` (falling back to `PUBG_OBS_WINDOW`) and primary `monitor_id` for `Display` (calling `sync_display_capture_monitor` with discovered ID or `OBS_FALLBACK_MONITOR_ID`).
6. Update existing `obs_controller.rs` unit tests (`selects_encoder_in_priority_order`, `renders_basic_ini...`, `render_basic_ini_sets_rec_tracks...`, `scene_template_json_matches...`, `obs_ws_client_queries...`) and update `MockObsClient` in `recorder_loop.rs` & `DisconnectedObsClient` + `sync_portable_obs_if_present`/`apply_capture_mode` call sites in `src-tauri/src/lib.rs` to match the new signatures so workspace compiles cleanly.

- [ ] **Step 4: Run tests & validate template JSON**

Run: `jq . obs-templates/scene-template.json > /dev/null && cargo test -p pubgautorec-core obs_controller::tests && cargo check --workspace`
Expected: PASS (all OBS unit & mock WS tests pass, workspace compiles).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/obs_controller.rs crates/pubgautorec-core/src/recorder_loop.rs obs-templates/scene-template.json obs-templates/global.ini src-tauri/src/lib.rs
git commit -m "feat(obs): fix game/display black screens, add WGC 4th mode, dynamic discovery, low-overhead presets, and 7-field GetStats"
```

---

### Task 5: Structured `SessionJournal`, Fault-Tolerant `TracingRingBuffer` + 5 MB Rolling Crash Log, JSON-Safe Redaction Engine & Diagnostic ZIP Exporter (`diagnostics.rs`)

**Files:**
- Create: `crates/pubgautorec-core/src/diagnostics.rs`
- Modify: `crates/pubgautorec-core/src/lib.rs` (export `pub mod diagnostics;`)

**Interfaces:**
- Consumes: `AppConfig`, `ResolvedPaths`, `CaptureMode`, `ObsEncoder`, `ObsStats`, `GpuDiagnostics`, `PubgReplayCheckResult`, `APP_DISPLAY_VERSION`, `APP_SEMVER`, `regex`, `zip`, `chrono`, `sysinfo`.
- Produces:
  - Constants: `DIAG_RING_MAX_LINES = 3000`, `DIAG_RING_MAX_BYTES = 512 * 1024`, `LATEST_LOG_MAX_BYTES = 5 * 1024 * 1024`, `OBS_LOG_MAX_BYTES = 200 * 1024`, `OBS_LOG_HEAD_BYTES = 60 * 1024`, `OBS_LOG_TAIL_BYTES = 140 * 1024`, `JOURNAL_LEDGER_CAP = 500`.
  - Exact public journal & diagnostic types (`Serialize`, `Deserialize`, `Default`):
    - `EnvironmentSnapshot { pub session_started_at: String, pub display_version: String, pub semver: String, pub os_name: String, pub cpu_brand: String, pub total_memory_mb: u64, pub display_width: u32, pub display_height: u32, pub resolved_cache_dir: String, pub resolved_clips_dir: String, pub resolved_export_dir: String, pub resolved_demos_dir: Option<String>, pub ffmpeg_bin: String, pub gpu_diagnostics: Option<GpuDiagnostics>, pub pubg_replay_check: Option<PubgReplayCheckResult> }` (`pub fn populate_host_environment(&mut self)`)
    - `ObsLifecycleEvent { pub timestamp_ms: i64, pub kind: String, pub detail: String }`
    - `ObsStatsSample { pub timestamp_ms: i64, pub phase: String, pub stats: ObsStats }` (`phase`: `"start" | "periodic" | "stop"`)
    - `RecordingSegmentRecord { pub segment_id: String, pub trigger_source: String, pub started_at_ms: i64, pub stopped_at_ms: i64, pub wall_duration_sec: f64, pub stop_reason: String, pub file_name: String, pub file_size_bytes: u64, pub probed_duration_sec: Option<f64>, pub audio_track_count: Option<u8>, pub manual_marks_count: usize, pub capture_mode: CaptureMode, pub encoder: ObsEncoder, pub render_skipped_delta: u64, pub render_total_delta: u64, pub render_lag_pct: f64, pub output_skipped_delta: u64, pub output_total_delta: u64, pub encode_lag_pct: f64, pub disposition: String }`
    - `DemoRoughCutRecord { pub timestamp_ms: i64, pub demo_dir_name: String, pub match_id: String, pub map_raw: String, pub map_name: String, pub mode: String, pub player_name: String, pub identity_tier: Option<String>, pub summary_kills: Option<u32>, pub knockout_count: usize, pub kill_count: usize, pub knocked_count: usize, pub death_count: usize, pub rank: Option<u32>, pub match_duration_sec: f64, pub parse_error: Option<String>, pub planned_clips: usize, pub out_of_range_events: usize, pub orphan_marks: usize, pub generated_clips: usize, pub output_dir: Option<String>, pub cache_action: String }`
    - `EditExportUploadRecord { pub timestamp_ms: i64, pub category: String, pub action: String, pub target: String, pub details: String, pub success: bool, pub note: Option<String> }`
    - `SessionJournal { pub environment: EnvironmentSnapshot, pub obs_events: VecDeque<ObsLifecycleEvent>, pub obs_stats_samples: VecDeque<ObsStatsSample>, pub recording_segments: VecDeque<RecordingSegmentRecord>, pub demo_rough_cuts: VecDeque<DemoRoughCutRecord>, pub edit_export_upload: VecDeque<EditExportUploadRecord> }` (methods: `record_obs_event`, `record_obs_stats`, `record_segment`, `update_segment_by_id`, `record_demo_rough_cut`, `record_edit_export_upload`, `preview(&self, obs_logs_available: bool) -> DiagnosticSummaryPreview`)
    - `DiagnosticAnomaly { pub code: String, pub severity: String, pub message: String }`
    - `DiagnosticSummaryPreview { pub segment_count: usize, pub total_recorded_sec: f64, pub rough_cut_matches: usize, pub rough_cut_clips: usize, pub export_count: usize, pub anomaly_count: usize, pub anomalies: Vec<DiagnosticAnomaly>, pub obs_logs_available: bool }`
    - `DiagnosticExportResult { pub zip_path: String, pub size_bytes: u64, pub included_files: Vec<String>, pub anomaly_count: usize }`
    - `DiagnosticExportParams<'a> { pub app_root: &'a Path, pub cache_dir: &'a Path, pub logs_dir: &'a Path, pub target_path: Option<&'a Path>, pub include_obs_logs: bool, pub config: &'a AppConfig, pub journal: &'a SessionJournal, pub ring_buffer: &'a TracingRingBuffer }`
  - Logging sinks & constructors:
    - `TracingRingBuffer::new() -> Self` (`push_line(&self, line: &str)`, `snapshot_text(&self) -> String`, `len(&self) -> usize`)
    - `RollingCrashLogFile::init_at(logs_dir: &Path) -> Self` (`write_bytes(&self, bytes: &[u8])`, `is_capped(&self) -> bool`)
    - `FaultTolerantLogWriter::new(ring: Arc<TracingRingBuffer>, crash_file: Arc<RollingCrashLogFile>, stdout_sink: Option<Box<dyn std::io::Write + Send>>) -> Self` (implements `std::io::Write` in strict order `ring -> crash_file -> stdout_sink`, swallowing disk/stdout I/O errors)
  - Functions: `detect_diagnostic_anomalies`, `sanitize_diagnostic_text`, `sanitize_json_value`, `sanitize_app_config`, `render_agent_md`, `default_diagnostic_zip_name`, `export_diagnostic_zip_archive`.

- [ ] **Step 1: Write failing unit tests in `crates/pubgautorec-core/src/diagnostics.rs` (including Review Focus #4: failing stdout, 5 MB cap preserving `prev.log`, CJK/space `Users` paths, `custom_mirror_url`, `luid_hex`/`uuid` preservation, JSON validity, and ZIP entry verification)**

```rust
// crates/pubgautorec-core/src/diagnostics.rs (in #[cfg(test)])
#[test]
fn redacts_all_secret_classes_cjk_space_users_and_preserves_luid_hex_uuid_and_valid_json() {
    let raw = concat!(
        "ws_pass=MySuperSecret99! Authorization: Bearer tok_abc123 ",
        "Cookie: SESSDATA=sess_val; bili_jct=csrf1; DedeUserID=9988; UID=u1; CID=c1; SEID=s1; KID=k1 ",
        "rtmps://live.example.com/app/stream_secret_123 https://open.feishu.cn/open-apis/bot/v2/hook/1111-2222-3333 ",
        "https://user:pass123@mirror.example.com/proxy/ eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.sig_abc123 ",
        r#"p1=C:\Users\张三\AppData p2=C:\Users\John Doe\Desktop luid_hex=00000000:00010a2b uuid=7b2e1b30-4f10-4c9a-9a11-000000000001"#
    );
    let cleaned = sanitize_diagnostic_text(raw, "MySuperSecret99!");
    for secret in ["MySuperSecret99!", "tok_abc123", "sess_val", "csrf1", "9988", "UID=u1", "CID=c1", "SEID=s1", "KID=k1", "stream_secret_123", "1111-2222-3333", "user:pass123@", "eyJhbGciOiJIUzI1NiJ9", "张三", "John Doe"] {
        assert!(!cleaned.contains(secret), "leaked '{secret}'");
    }
    assert!(cleaned.contains(r"C:\Users\<USER>\AppData") && cleaned.contains(r"C:\Users\<USER>\Desktop"));
    assert!(cleaned.contains("luid_hex=00000000:00010a2b") && cleaned.contains("uuid=7b2e1b30-4f10-4c9a-9a11-000000000001"));

    // Recursive JSON leaf redaction preserves valid JSON + scrubs quotes, custom_mirror_url & escaped \\Users\\
    let mut cfg = AppConfig::default();
    cfg.obs_ws_password = "pw\"quoted\\x".into();
    cfg.pubg_demos_dir = Some(r"C:\Users\张三\AppData\Local\TslGame\Saved\Demos".into());
    cfg.updater.custom_mirror_url = "https://alice:s3cret@mirror.cn/".into();
    let serialized = serde_json::to_string_pretty(&sanitize_app_config(&cfg)).unwrap();
    let reparsed: serde_json::Value = serde_json::from_str(&serialized).expect("valid JSON");
    assert_eq!(reparsed["obs_ws_password"], "[REDACTED]");
    assert!(!serialized.contains("张三") && !serialized.contains("alice:s3cret") && reparsed["pubg_demos_dir"].as_str().unwrap().contains("<USER>"));
}

#[test]
fn fault_tolerant_logger_survives_broken_stdout_and_5mb_cap_preserves_prev_log() {
    // Pre-seed logs/latest.log with "PREVIOUS_CRASH_LINE\n", init RollingCrashLogFile -> rotates to prev.log.
    assert_eq!(std::fs::read_to_string(logs.join("prev.log")).unwrap(), "PREVIOUS_CRASH_LINE\n");
    let mut writer = FaultTolerantLogWriter::new(Arc::clone(&ring), Arc::clone(&file), Some(Box::new(FailingStdoutSink)));
    std::io::Write::write_all(&mut writer, b"2026-12-29 INFO startup ok\n").unwrap();
    assert!(ring.snapshot_text().contains("startup ok") && std::fs::read_to_string(logs.join("latest.log")).unwrap().contains("startup ok"));

    // Writing > 5 MB sets file.is_capped(), stops disk growth, and NEVER overwrites prev.log
    let chunk = format!("{}\n", "A".repeat(4095));
    for _ in 0..1400 { file.write_bytes(chunk.as_bytes()); }
    assert!(file.is_capped() && std::fs::metadata(logs.join("latest.log")).unwrap().len() <= (LATEST_LOG_MAX_BYTES as u64) + 512);
    assert_eq!(std::fs::read_to_string(logs.join("prev.log")).unwrap(), "PREVIOUS_CRASH_LINE\n");
}

#[test]
fn exports_redacted_diagnostic_zip_with_agent_md_anomalies_and_200kb_capped_obs_logs() {
    // Stage prev.log (C:\Users\张三), _rough_cut_queue.json (C:\Users\John Doe), 260 KB obs log with HEAD_MARKER + TAIL_MARKER,
    // SessionJournal with OBS_RUNNING_ON_IGPU + NVENC_CUDA_FALLBACK + SOFTWARE_X264_FALLBACK + preserved_kills_zero_events,
    // and ring_buffer line containing obs_ws_password="secret_pw_42".
    let res = export_diagnostic_zip_archive(params).unwrap();
    assert!(Path::new(&res.zip_path).is_file() && res.anomaly_count >= 4);
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&res.zip_path).unwrap()).unwrap();
    for name in ["agent.md", "summary.json", "config.sanitized.json", "app.log", "prev.log", "rough_cut_queue.json", "obs-logs/2026-12-29 12-00-00.txt"] {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut archive.by_name(name).unwrap(), &mut s).unwrap();
        assert!(!s.contains("张三") && !s.contains("John Doe") && !s.contains("secret_pw_42"), "leak in {name}");
        if name.ends_with(".json") { serde_json::from_str::<serde_json::Value>(&s).expect("valid json"); }
        if name == "agent.md" { assert!(s.contains("OBS_RUNNING_ON_IGPU") && s.contains("NVENC_CUDA_FALLBACK") && s.contains("DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED")); }
        if name.starts_with("obs-logs/") { assert!(s.len() <= OBS_LOG_MAX_BYTES + 1024 && s.contains("HEAD_MARKER") && s.contains("TAIL_MARKER")); }
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core diagnostics`
Expected: FAIL (module `diagnostics` does not exist).

- [ ] **Step 3: Implement `crates/pubgautorec-core/src/diagnostics.rs` and export in `lib.rs`**

1. Export `pub mod diagnostics;` in `crates/pubgautorec-core/src/lib.rs`.
2. Implement `SessionJournal` with all 5 ledgers (`environment`, `obs_events`, `obs_stats_samples`, `recording_segments`, `demo_rough_cuts`, `edit_export_upload`), each bounded at 500 items, plus `populate_host_environment()` using `sysinfo::System` for OS/CPU/RAM.
3. Implement `TracingRingBuffer` (3,000 lines / 512 KB), `RollingCrashLogFile` (startup rotate non-empty `latest.log` → `prev.log`, 5 MB hard cap stops appending without touching `prev.log`, silent read-only degradation), and `FaultTolerantLogWriter` writing in strict order `(ring_buffer -> crash_file -> stdout)` while swallowing I/O errors from individual sinks.
4. Implement `detect_diagnostic_anomalies` producing exact codes: `OBS_RUNNING_ON_IGPU`, `NVENC_CUDA_FALLBACK`, `SOFTWARE_X264_FALLBACK`, `HIGH_RENDER_OR_ENCODE_LAG` (any segment with `render_lag_pct >= 1.0 || encode_lag_pct >= 1.0`), `DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED`, `PUBG_REPLAY_DISABLED`, `OBS_DISCONNECTED_DURING_SESSION`.
5. Implement `sanitize_diagnostic_text` using `std::sync::OnceLock<Regex>` for all Spec §5.4D patterns (literal `obs_ws_password`, HTTP auth/cookie/Bilibili/WebDAV/generic secret keys, word-boundary `(?i)\b(?:UID|CID|SEID|KID)\s*[:=]\s*[^\s;,&"']+`, `rtmps?://\S+`, URL creds `https?://[^/\s:@]+:[^/\s@]+@`, Feishu/Discord/DingTalk/WeCom webhook URLs, JWTs, and CJK/space/JSON-`\\`-safe `(?i)([A-Za-z]:[/\\]{1,2}Users[/\\]{1,2})[^/\\"\r\n]+` → `${1}<USER>`). Implement recursive `sanitize_json_value` modifying ONLY `Value::String` leaves, and `sanitize_app_config` redacting non-empty `obs_ws_password` first then sanitizing the JSON tree.
6. Implement `render_agent_md` covering all 6 Spec §5.4C sections (~60–110 lines, referencing `Loading up D3D11 on adapter` and `NV_ENC_ERR_UNSUPPORTED_DEVICE`), finishing with `sanitize_diagnostic_text(&md, obs_ws_password)`.
7. Implement `export_diagnostic_zip_archive` using `zip::ZipWriter` + `zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)`, writing atomically to `<target>.tmp` → `fs::rename`, capping each OBS log (latest 1–2 files under `<app_root>/obs-portable/config/obs-studio/logs/*.txt`) to first 60 KB + truncation marker + last 140 KB (UTF-8 char-boundary safe), and NEVER reading secrets directories or media/demo files.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pubgautorec-core diagnostics::tests`
Expected: PASS (all redaction, rolling logger, anomaly, and ZIP archive tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/diagnostics.rs crates/pubgautorec-core/src/lib.rs
git commit -m "feat(core): add SessionJournal, fault-tolerant ring/rolling logger, JSON-safe redaction, and Diagnostic ZIP exporter"
```

---

### Task 6: Recorder Loop Anti-Data-Loss Guard, 4ms Replay-Flush Protection, Per-Segment `GetStats` Deltas & `SessionJournal` Instrumentation

**Files:**
- Modify: `crates/pubgautorec-core/src/recorder_loop.rs:13-65`, `recorder_loop.rs:184-260`, `recorder_loop.rs:406-600`, `recorder_loop.rs:716-1088`, `recorder_loop.rs:1474-1560`

**Interfaces:**
- Consumes: `ObsClient::get_stats`, `ObsStats`, `compute_segment_lag_delta` (Task 4), `ParsedDemo::{summary_kills, identity_tier}` (Task 2), `SessionJournal`, `ObsStatsSample`, `RecordingSegmentRecord`, `DemoRoughCutRecord` (Task 5).
- Produces:
  - `pub fn RecorderCoordinator::with_journal(obs, env, config, paths, queue, journal, tx) -> Self` (keeping `RecorderCoordinator::new(...)` forwarding with a fresh `Arc<StdMutex<SessionJournal>>` so existing tests keep working).
  - `pub fn RecorderCoordinator::set_active_encoder(&mut self, encoder: ObsEncoder)`
  - `pub const STATS_SAMPLE_INTERVAL_MS: i64 = 30_000;`
  - Anti-data-loss guard: `parsed.kills > 0 && parsed.events.is_empty()` → `BatchOutcome::PreserveCacheError(...)`, queue `Failed`, raw cache preserved, `SessionJournal` updated (`preserved_kills_zero_events` / `preserved_error`).
  - 4ms flush race guard in `poll_demos`: while `pubg_running == true`, transient `PUBG.replayinfo` missing / read / unwrap / JSON parse errors do not increment `demo_retries` or blacklist into `seen_demos`.
  - Per-segment `GetStats` baseline at `start_recording()`, 30s periodic sampling in `tick()`, and stop-moment delta written into `SessionJournal.recording_segments`.

- [ ] **Step 1: Write failing tests in `crates/pubgautorec-core/src/recorder_loop.rs` (including Review Focus #1 cache preservation, 4ms flush race, and `GetStats` baseline/30s/stop delta)**

```rust
// crates/pubgautorec-core/src/recorder_loop.rs (in #[cfg(test)])
#[tokio::test]
async fn preserves_cache_and_marks_failed_when_summary_has_kills_but_zero_matched_events() {
    // Coordinator with delete_zero_event_cache=true, delete_cache_after_rough_cut=true, queued cache_mp4 on disk,
    // and Ready demo whose ReplaySummary has numKills=8, ranking=12, with 0 matching combat events:
    coord.tick().await.unwrap(); // starts recording
    write_ready_demo_with_summary_kills_only(&demo, 8, 12);
    coord.tick().await.unwrap();

    assert!(cache_mp4.is_file(), "raw cache MP4 MUST NOT be deleted when kills > 0 && events.is_empty()");
    let jobs = queue.lock().unwrap().list();
    assert_eq!(jobs[0].phase, RoughCutPhase::Failed);
    assert!(jobs[0].message.contains("检测到本局摘要有 8 个击杀，但未匹配到战斗事件，已保留缓存原片防止误删"));
    assert!(crate::diagnostics::detect_diagnostic_anomalies(&journal.lock().unwrap())
        .iter().any(|a| a.code == "DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED"));
}

#[tokio::test]
async fn does_not_blacklist_demo_during_4ms_replayinfo_flush_race_while_pubg_running() {
    coord.tick().await.unwrap(); // starts recording while pubg_running == true
    std::fs::create_dir_all(&demo).unwrap();
    for _ in 0..8 { coord.tick().await.unwrap(); } // PUBG.replayinfo missing
    std::fs::write(demo.join("PUBG.replayinfo"), b"{").unwrap();
    for _ in 0..7 { coord.tick().await.unwrap(); } // truncated JSON (> MAX_DEMO_READINESS_RETRIES=10 total)
    assert!(!coord.seen_demos.contains(&demo));

    write_ready_demo_with_one_kill(&demo);
    coord.tick().await.unwrap();
    assert!(coord.seen_demos.contains(&demo));
    assert_eq!(queue.lock().unwrap().list()[0].phase, RoughCutPhase::Completed);
}

#[tokio::test]
async fn records_start_30s_periodic_and_stop_obs_stats_deltas_into_session_journal() {
    // MockObsClient returns ObsStats sequence: start (10/1000), +30s (12/1800), stop (25/2000).
    coord.tick().await.unwrap();
    env.advance_ms(30_000);
    coord.tick().await.unwrap();
    coord.toggle_manual_recording().await.unwrap();

    let guard = journal.lock().unwrap();
    assert_eq!(guard.obs_stats_samples.len(), 3);
    assert_eq!((guard.recording_segments[0].render_skipped_delta, guard.recording_segments[0].render_total_delta), (15, 1000));
    assert!((guard.recording_segments[0].render_lag_pct - 1.5).abs() < 1e-6);
    assert!(crate::diagnostics::detect_diagnostic_anomalies(&guard)
        .iter().any(|a| a.code == "HIGH_RENDER_OR_ENCODE_LAG"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec-core preserves_cache_and_marks_failed does_not_blacklist_demo_during_4ms records_start_30s_periodic`
Expected: FAIL (missing `with_journal` / guard / stats sampling).

- [ ] **Step 3: Implement guards, `GetStats` sampling, and `SessionJournal` recording in `crates/pubgautorec-core/src/recorder_loop.rs`**

1. Add `journal: Arc<StdMutex<SessionJournal>>`, `active_encoder: ObsEncoder`, `active_segment: Option<ActiveSegmentState>` (holding `segment_id`, `trigger_source`, `started_at_ms`, `start_stats: Option<ObsStats>`, `last_stats_sample_ms: i64`) to `RecorderCoordinator`; expose `with_journal(...)` and `set_active_encoder(...)`.
2. In `start_recording(trigger_source: &str)`: after `self.obs.start_record().await?`, capture `start_stats = self.obs.get_stats().await.ok()`, record `ObsStatsSample { phase: "start", ... }` in `journal`, and store `ActiveSegmentState`. Log via `tracing::info!`.
3. In `tick()`: while `active_segment.is_some()` and `now_ms - seg.last_stats_sample_ms >= STATS_SAMPLE_INTERVAL_MS`, query `self.obs.get_stats().await.ok()`, update `last_stats_sample_ms = now_ms`, and append `ObsStatsSample { phase: "periodic", ... }` to `journal`.
4. In `stop_recording(stop_reason: &str)`: capture `end_stats = self.obs.get_stats().await.ok()` right before `self.obs.stop_record().await?`, compute `compute_segment_lag_delta` (when both start & end stats exist), record `ObsStatsSample { phase: "stop", ... }` and a `RecordingSegmentRecord` into `journal.recording_segments`, returning `(cache_path, rec_start_ms, marks, segment_id)`. Update that segment's `file_size_bytes`, `probed_duration_sec`, `audio_track_count`, and `disposition` during `run_demo_rough_cut_job` / `finalize_manual_segment` / `try_delete_cache`.
5. In `poll_demos`: when `pubg_running == true` and `DemoReadiness::NotReady(reason)` matches `bIsLive=true` OR transient `PUBG.replayinfo` flush states (`does not exist`, `failed to read PUBG.replayinfo`, `failed to unwrap PUBG.replayinfo`, `failed to parse PUBG.replayinfo`), clear/skip incrementing `demo_retries` so the demo is never blacklisted during the 4ms write window.
6. In `run_demo_rough_cut_job`: right after `parse_demo_dir` succeeds, check `if parsed.kills > 0 && parsed.events.is_empty()` — record `DemoRoughCutRecord` with `cache_action = "preserved_kills_zero_events"` in `journal`, update segment disposition to `"preserved_error"`, emit `RecorderEvent::Error` and fail the queue job with exact message:
   `format!("检测到本局摘要有 {} 个击杀，但未匹配到战斗事件，已保留缓存原片防止误删，请在设置→关于导出诊断包排查", parsed.kills)` — returning `Err` without ever touching `try_delete_cache`.
7. Record `DemoRoughCutRecord` for normal demo rough cuts (including `identity_tier`, `summary_kills`, event counts, planned clips, generated clips, and cache action) and log key lifecycle transitions via `tracing::info!` / `tracing::warn!`.

- [ ] **Step 4: Run all `recorder_loop` tests**

Run: `cargo test -p pubgautorec-core recorder_loop::tests`
Expected: PASS (all existing + 3 new tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/pubgautorec-core/src/recorder_loop.rs
git commit -m "fix(recorder): add kills-with-zero-events cache preservation guard, 4ms flush tolerance, and GetStats journaling"
```

---

### Task 7: Tauri Runtime Integration — Fault-Tolerant Tracing, Real GPU Probing, Dynamic Window/Monitor Discovery, Managed vs External OBS WGC Handling, Symmetrical GPU Preference Restart & Diagnostic IPC Commands

**Files:**
- Modify: `src-tauri/src/lib.rs:1-90`, `lib.rs:135-345`, `lib.rs:485-1265`, `lib.rs:1355-1652`
- Modify: `src-tauri/src/commands.rs:1-90`, `commands.rs:272-292`, `commands.rs:491-620`, `commands.rs:1170-1600`, `commands.rs:1912-2060`, `commands.rs:2430-2900`

**Interfaces:**
- Consumes: `gpu_probe::*` (Task 3), `obs_controller::*` (Task 4), `diagnostics::*` (Task 5), `RecorderCoordinator::with_journal` (Task 6).
- Produces:
  - Event constant: `pub const EVENT_GPU_DIAGNOSTICS_UPDATED: &str = "gpu-diagnostics-updated";`
  - `RecorderCmd::RestartManagedObs`
  - `pub enum MissingWgcAction { RestartManagedObs, WarnExternalObs }` + `pub fn decide_missing_wgc_source_action(managed_obs_pid: Option<u32>, connected_collection: Option<&str>) -> MissingWgcAction`
  - `pub fn validate_gpu_preference_request(mode: &str, is_managed_portable_obs: bool) -> Result<(), String>`
  - Extended `BootstrapState`: adds `#[serde(default)] pub gpu_diagnostics: Option<GpuDiagnostics>` and `#[serde(default)] pub diagnostic_summary: Option<DiagnosticSummaryPreview>`.
  - New Tauri IPC commands registered in `tauri::generate_handler![]`:
    - `get_gpu_diagnostics() -> Result<GpuDiagnostics, String>`
    - `set_obs_gpu_preference(mode: String) -> Result<GpuDiagnostics, String>`
    - `get_diagnostic_summary() -> Result<DiagnosticSummaryPreview, String>`
    - `export_diagnostic_zip(target_path: Option<String>, include_obs_logs: bool, reveal_after_export: bool) -> Result<DiagnosticExportResult, String>`

- [ ] **Step 1: Write failing unit tests in `src-tauri/src/commands.rs` (covering Review Focus #3 & #5: external OBS WGC warning vs managed restart, symmetrical `set_obs_gpu_preference` `"high_performance"` & `"remove"`, arbitrary export path outside `app_root`, and `BootstrapState` new fields)**

```rust
// src-tauri/src/commands.rs (in #[cfg(test)])
// Extend existing `payload_structs_serialize_with_exact_ipc_schema` (`commands.rs:2784`) or add a sibling test
// constructing `BootstrapState` inline (no external helper exists in alpha0.3):
#[test]
fn bootstrap_state_serializes_alpha04_gpu_and_diagnostic_fields() {
    let root = std::env::temp_dir().join("pubgautorec-alpha04-test");
    let mut gpu = pubgautorec_core::gpu_probe::GpuDiagnostics::default();
    gpu.is_hybrid_laptop = true;
    gpu.selected_encoder = pubgautorec_core::obs_controller::ObsEncoder::JimNvenc;
    gpu.selected_encoder_id = "jim_nvenc".to_string();
    let diag_preview = pubgautorec_core::diagnostics::DiagnosticSummaryPreview {
        segment_count: 2, total_recorded_sec: 125.0, rough_cut_matches: 1,
        rough_cut_clips: 6, export_count: 1, anomaly_count: 0,
        anomalies: vec![], obs_logs_available: true,
    };
    let bootstrap = BootstrapState {
        app_display_version: APP_DISPLAY_VERSION.to_string(),
        app_semver: APP_SEMVER.to_string(),
        config: AppConfig::default(),
        paths: ResolvedPaths {
            app_root: root.clone(), cache_dir: root.join("cache"), clips_dir: root.join("clips"),
            export_dir: root.join("exports"), plugins_dir: root.join("plugins"), demos_dir: None, watermark_image: None,
        },
        warnings: vec![], matches: vec![], montage_draft: MontageDraft::default(),
        storage_stats: StorageStats { cache_bytes: 0, clips_bytes: 0, exports_bytes: 0 },
        obs_state: ObsConnectionState::Idle, pubg_running: false, rough_cut_jobs: vec![],
        pubg_replay_check: PubgReplayCheckResult { status: PubgReplayCheckStatus::Enabled, ini_path: String::new(), was_readonly_restored: false, message: String::new() },
        available_update: None,
        gpu_diagnostics: Some(gpu),
        diagnostic_summary: Some(diag_preview),
    };
    let bs_val = serde_json::to_value(&bootstrap).unwrap();
    assert_eq!((&bs_val["app_display_version"], &bs_val["app_semver"]), (&serde_json::json!("alpha0.4"), &serde_json::json!("0.4.0-alpha.4")));
    assert_eq!((&bs_val["gpu_diagnostics"]["is_hybrid_laptop"], &bs_val["gpu_diagnostics"]["selected_encoder_id"], &bs_val["diagnostic_summary"]["segment_count"]), (&serde_json::json!(true), &serde_json::json!("jim_nvenc"), &serde_json::json!(2)));
}

#[test]
fn set_obs_gpu_preference_helper_rejects_external_obs_and_accepts_high_performance_or_remove() {
    assert!(validate_gpu_preference_request("high_performance", false).is_err());
    assert!(validate_gpu_preference_request("remove", false).is_err());
    assert!(validate_gpu_preference_request("invalid", true).is_err());
    assert!(validate_gpu_preference_request("high_performance", true).is_ok());
    assert!(validate_gpu_preference_request("remove", true).is_ok());
}

#[test]
fn missing_wgc_source_decision_restarts_only_managed_obs_and_warns_external_obs() {
    assert_eq!(decide_missing_wgc_source_action(Some(1234), Some("PUBGAutoRec")), MissingWgcAction::RestartManagedObs);
    assert_eq!(decide_missing_wgc_source_action(None, Some("PUBGAutoRec")), MissingWgcAction::WarnExternalObs);
    assert_eq!(decide_missing_wgc_source_action(Some(0), Some("PUBGAutoRec")), MissingWgcAction::WarnExternalObs);
}

#[test]
fn export_diagnostic_zip_allows_user_selected_path_outside_app_root() {
    let app_dir = tempfile::tempdir().unwrap();
    let desktop_dir = tempfile::tempdir().unwrap();
    let custom_zip = desktop_dir.path().join("PUBGAutoRec-diag-20261229-120000.zip");
    let res = pubgautorec_core::diagnostics::export_diagnostic_zip_archive(
        pubgautorec_core::diagnostics::DiagnosticExportParams {
            app_root: app_dir.path(), cache_dir: &app_dir.path().join("cache"), logs_dir: &app_dir.path().join("logs"),
            target_path: Some(&custom_zip), include_obs_logs: false, config: &AppConfig::default(),
            journal: &pubgautorec_core::diagnostics::SessionJournal::default(),
            ring_buffer: &pubgautorec_core::diagnostics::TracingRingBuffer::new(),
        },
    ).unwrap();
    assert_eq!(PathBuf::from(&res.zip_path), custom_zip);
    assert!(custom_zip.is_file());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p pubgautorec validate_gpu_preference_request missing_wgc_source_decision` (or `cargo check -p pubgautorec`)
Expected: FAIL (helpers/types not defined yet).

- [ ] **Step 3: Wire tracing, GPU probing, dynamic OBS discovery, symmetrical restarts, and 4 new IPC commands in `src-tauri/src/lib.rs` and `src-tauri/src/commands.rs`**

1. **Fault-tolerant tracing & `AppState` / `SessionJournal` startup wiring (`lib.rs`, `commands.rs`)**:
   - Resolve `app_root` BEFORE `init_tracing(&app_root)` in `run()` (`lib.rs:1357-1360`). Replace `init_tracing()` with `init_tracing(app_root: &Path) -> (Arc<TracingRingBuffer>, PathBuf)`: construct `TracingRingBuffer`, `RollingCrashLogFile::init_at(&app_root.join("logs"))`, and a `MakeWriter` factory yielding `FaultTolerantLogWriter` (ordered: ring buffer → `latest.log` → `stdout`). Configure `tracing_subscriber::fmt().with_ansi(false).with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,pubgautorec_core=debug,pubgautorec_lib=debug"))).with_writer(make_writer).try_init()`.
   - Create `session_journal = Arc::new(Mutex::new(SessionJournal::default()))` at startup (`lib.rs:1361-1390`), call `environment.populate_host_environment()`, and fill `display_version`, `semver`, `resolved_*_dir`, `ffmpeg_bin`, and `pubg_replay_check = Some(initial_replay_check.clone())`; once `display_size` is read in `setup()` (`lib.rs:1492`), write `display_width`/`display_height` into `session_journal.environment`.
   - Store `tracing_ring: Arc<TracingRingBuffer>`, `logs_dir: PathBuf`, `session_journal: Arc<Mutex<SessionJournal>>`, `gpu_diagnostics: Arc<Mutex<GpuDiagnostics>>`, and `managed_obs_launched_at_ms: Arc<AtomicI64>` on `AppState`, updating `AppState::new` (`commands.rs:516`, `lib.rs:1383`), `get_bootstrap_state` (`commands.rs:1170-1203`) to return `gpu_diagnostics: Some(...)` and `diagnostic_summary: Some(...)`, and the existing `BootstrapState { ... }` literal in `payload_structs_serialize_with_exact_ipc_schema` (`commands.rs:2786`).
   - Update `session_journal.environment.pubg_replay_check` in BOTH `forward_recorder_event` on `RecorderEvent::PubgReplayCheckAlert` (`lib.rs:191-198`) and `check_pubg_replay_setting` (`commands.rs:2502`) so `PUBG_REPLAY_DISABLED` fires per Spec §5.4A.1/§5.4B.
2. **Replace `detect_available_ffmpeg_encoders` & wire `SessionJournal` into `RecorderCoordinator` (`lib.rs`)**:
   - Delete `detect_available_ffmpeg_encoders`. Run `gpu_probe::probe_system_gpu_and_encoders(obs_root.exists().then_some(obs_root.as_path()))` on `spawn_blocking`, store in `AppState.gpu_diagnostics` and `session_journal.environment.gpu_diagnostics`, use `diag.selected_encoder` and `diag.is_hybrid_laptop` for `sync_portable_obs_if_present`, and emit `EVENT_APP_WARNING` `"未检测到可用硬件编码器，当前使用 CPU 软编，高分辨率下可能影响帧率"` if `selected_encoder == ObsEncoder::ObsX264`.
   - Switch BOTH `run_recorder_background_loop` (`lib.rs:910`) AND `run_offline_rough_cut_retry` (`lib.rs:446`) from `RecorderCoordinator::new(...)` to `RecorderCoordinator::with_journal(..., Arc::clone(&session_journal), ...)` and call `coordinator.set_active_encoder(obs_encoder)` so every recording segment, `GetStats` sample, and rough-cut record lands in `AppState.session_journal`.
3. **OBS connect / hot-switch / dynamic discovery & post-launch Optimus inspection (`lib.rs`)**:
   - Track `managed_obs_launched_at_ms: Arc<AtomicI64>` set immediately before `obs_controller::ensure_obs_running(&obs_root)`.
   - On OBS WS connect:
     - Query `current_scene_collection()`; record in `session_journal.obs_events`.
     - If `is_managed_collection`:
       1. **Connect-time primary `monitor_id` discovery (Spec §5.2B.2)**: unconditionally call `ws_client.discover_primary_monitor_id().await`; if `Ok(Some(mon_id))`, call `ws_client.sync_display_capture_monitor(&mon_id, is_hybrid_laptop).await` (even when `current_config.capture_mode == CaptureMode::Game`) and record the discovered `monitor_id` in `session_journal.obs_events`.
       2. Apply `current_config.capture_mode` with `is_hybrid_laptop`. If `apply_capture_mode` returns an error containing `MISSING_WINDOW_CAPTURE_ERR_PREFIX`: call `decide_missing_wgc_source_action` — if `RestartManagedObs`, schedule idle restart (`pending_obs_restart = true` or immediate when idle); if `WarnExternalObs`, emit exact warning `"当前连接的外部 OBS 场景缺少「PUBG Window Capture (WGC)」源，请重启 OBS 或重新导入 PUBGAutoRec 场景后再切换至 WGC 模式"` without touching external OBS.
       3. If `pubg_running == true`: call `ws_client.discover_pubg_window(OBS_GAME_CAPTURE_NAME).await`; if found, call `ws_client.sync_pubg_window_target(&win, current_config.capture_pubg_audio_track).await` and record the discovered window in `session_journal.obs_events`.
     - **Dynamic PUBG window retry hook (`false -> true`)**: track `prev_pubg_running` in the connected loop (checking `coordinator.is_pubg_running()` after each `coordinator.tick()`) plus a per-connection `window_discovery_cancel: Option<CancellationToken>`. On `false -> true` (while `is_managed_collection`), cancel any prior token, create a fresh `CancellationToken`, and spawn a debounced task sleeping `3s`, `8s`, `15s` (stopping immediately once `discover_pubg_window` finds PUBG's `UnrealWindow`, syncing via `sync_pubg_window_target`, and logging to `session_journal.obs_events`). Cancel `window_discovery_cancel` on `true -> false` (PUBG exit) AND right before `drop(ws_client)` on disconnect/shutdown.
     - If `managed_obs_pid != 0`: inspect latest portable OBS log (`launched_after_ms = Some(managed_obs_launched_at_ms)`) via `gpu_probe::parse_latest_obs_log_gpu_info`, recompute `GpuDiagnostics` (`is_managed_portable_obs = true`, `restart_pending = false`, `evaluate_obs_gpu_mismatch`), save to `AppState.gpu_diagnostics` + `session_journal.environment.gpu_diagnostics`, emit `EVENT_GPU_DIAGNOSTICS_UPDATED`, and emit one gentle `EVENT_APP_WARNING` per session if `obs_running_on_igpu || nvenc_cuda_fallback`.
   - In `apply_hot_obs_ws_settings`: when `next_config.capture_mode != prev_config.capture_mode` and `is_managed_collection`:
     - Call `ws_client.apply_capture_mode(next_config.capture_mode, is_hybrid_laptop)` (which discovers live PUBG window for `Game`/`WindowWgc` and primary `monitor_id` + hybrid WGC `method: 2` for `Display`);
     - If `next_config.capture_mode` is `Game` or `WindowWgc`, also sync discovered window to Track 4 `PUBG Game Audio` via `sync_pubg_window_target` when `next_config.capture_pubg_audio_track` is true;
     - If `apply_capture_mode` returns `MISSING_WINDOW_CAPTURE_ERR_PREFIX`, apply the same `decide_missing_wgc_source_action` flow (schedule idle restart for managed OBS; emit exact external-OBS warning without restart for non-managed OBS).
   - On unexpected disconnect after connect: record `OBS_DISCONNECTED_DURING_SESSION` event in `session_journal.obs_events`.
   - Handle `RecorderCmd::RestartManagedObs` in both connected loop and reconnect wait: if idle and `should_manage_obs_lifecycle(...)`, trigger immediate graceful restart (`terminate_managed_obs` → `sync_portable_obs_if_present` → relaunch); if recording/rough-cutting, set `pending_obs_restart = true` and emit `"显卡偏好已更新，将在本局录屏结束后自动重启便携 OBS 生效"`.
4. **Add 4 IPC commands & `SessionJournal` instrumentation (`commands.rs`, `lib.rs`)**:
   - `get_gpu_diagnostics`: returns fresh snapshot (refreshing `obs_gpu_preference` read-only if portable `obs64.exe` exists).
   - `set_obs_gpu_preference(app, state, mode)`: validates `"high_performance" | "remove"` + managed portable OBS via `validate_gpu_preference_request`, runs `gpu_probe::write_obs_gpu_preference(&obs_exe, &mode)`, updates `AppState.gpu_diagnostics` with `restart_pending = true`, sends `RecorderCmd::RestartManagedObs` symmetrically for **both** `"high_performance"` and `"remove"`, emits `EVENT_GPU_DIAGNOSTICS_UPDATED`, and returns updated `GpuDiagnostics`.
   - `get_diagnostic_summary`: reads `SessionJournal` + checks portable OBS logs existence, returns `DiagnosticSummaryPreview`.
   - `export_diagnostic_zip(app, state, target_path, include_obs_logs, reveal_after_export)`: runs `diagnostics::export_diagnostic_zip_archive` on `spawn_blocking`; when `reveal_after_export == true`, calls `app.opener().reveal_item_in_dir(Path::new(&res.zip_path))` directly (NOT `open_folder("reveal_file")`, logging a warning on failure without failing export) so user-selected paths outside `app_root` reveal cleanly.
   - Instrument `update_clip`, `apply_retain_window`, `delete_clip`, `delete_match`, `save_montage_draft`, `start_export` (start/finish/cancel/error/fallback warnings), and `start_upload` (start/finish/cancel/error, plugin_id + file_name + result code ONLY — zero credentials!) into `AppState.session_journal` + `tracing::info!`.
   - Register all 4 new commands in `tauri::generate_handler![]` in `src-tauri/src/lib.rs:1508-1544`.

- [ ] **Step 4: Run workspace checks & tests**

Run: `cargo test --workspace --exclude pubgautorec && cargo check --workspace` (and `cargo test --workspace` on Windows)
Expected: PASS (all core tests pass and `pubgautorec` compiles cleanly with zero errors).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/lib.rs src-tauri/src/commands.rs
git commit -m "feat(tauri): wire fault-tolerant tracing, real GPU probe, dynamic OBS discovery, Optimus restarts, and diagnostic ZIP IPC"
```

---

### Task 8: Frontend Types, IPC Wrappers & Zustand Store (`alpha0.4`, GPU Diagnostics & Diagnostic Export)

**Files:**
- Modify: `src/types/ipc.ts:44-50`, `src/types/ipc.ts:260-285`
- Modify: `src/lib/ipc.ts:1-60`, `src/lib/ipc.ts:304-330`, `src/lib/ipc.ts:515-615`, `src/lib/ipc.ts:750-786`
- Modify: `src/store/useAppStore.ts:1-50`, `src/store/useAppStore.ts:290-600`
- Modify: `src/App.tsx:130-190`
- Modify: `src/store/__tests__/useAppStore.test.ts`

**Interfaces:**
- Consumes: Tauri IPC commands (`get_gpu_diagnostics`, `set_obs_gpu_preference`, `get_diagnostic_summary`, `export_diagnostic_zip`) and event `gpu-diagnostics-updated` from Task 7.
- Produces:
  - TS types in `src/types/ipc.ts`: `CaptureMode = 'game' | 'game_fullscreen' | 'window_wgc' | 'display'`, `ObsEncoder = 'jim_nvenc' | 'amd_amf_h264' | 'obs_qsv11' | 'obs_x264'`, `ObsGpuPreference = 'not_set' | 'power_saving' | 'high_performance' | 'unknown'`, `GpuAdapterInfo`, `EncoderProbeDetail`, `GpuDiagnostics` (including both `selected_encoder: ObsEncoder` and `selected_encoder_id: string`), `DiagnosticAnomaly`, `DiagnosticSummaryPreview`, `DiagnosticExportResult`, updated `BootstrapState`.
  - `ipc` methods in `src/lib/ipc.ts`: `getGpuDiagnostics`, `setObsGpuPreference`, `getDiagnosticSummary`, `exportDiagnosticZip`, `pickSaveZipPath`, plus `SubscribeEventHandlers.onGpuDiagnosticsUpdated`.
  - `useAppStore` state & actions: `gpuDiagnostics`, `diagnosticSummary`, `exportingDiagnostic`, `updatingGpuPreference`, `refreshGpuDiagnostics`, `handleGpuDiagnosticsUpdated`, `setObsGpuPreference`, `refreshDiagnosticSummary`, `exportDiagnosticZip`.

- [ ] **Step 1: Write failing Zustand store tests in `src/store/__tests__/useAppStore.test.ts` (including Review Focus #5: stale `restart_pending` cleared on `obs-status -> idle` refetch + `gpu-diagnostics-updated` + `exportDiagnosticZip`)**

```ts
it('hydrates alpha0.4 gpuDiagnostics/diagnosticSummary, refetches GPU diagnostics when OBS returns to idle after restart_pending, and exports diagnostic ZIP', async () => {
  const initialGpu: GpuDiagnostics = {
    adapters: [
      { index: 0, name: 'AMD Radeon(TM) 780M Graphics', vendor_id: 0x1002, device_id: 0x15bf, dedicated_vram_mb: 4096, luid_hex: '0:1', is_discrete: false },
      { index: 1, name: 'NVIDIA GeForce RTX 4070 Laptop GPU', vendor_id: 0x10de, device_id: 0x2860, dedicated_vram_mb: 8192, luid_hex: '0:2', is_discrete: true },
    ],
    is_hybrid_laptop: true, selected_encoder: 'jim_nvenc', selected_encoder_id: 'jim_nvenc',
    encoder_probes: [], obs_gpu_preference: 'high_performance',
    obs_actual_d3d11_adapter: 'AMD Radeon(TM) 780M Graphics',
    nvenc_cuda_fallback: true, obs_running_on_igpu: true,
    is_managed_portable_obs: true, restart_pending: false, warning_message: 'OBS 当前运行在核显上',
  };
  ipcMock.getBootstrapState.mockResolvedValueOnce(makeBootstrapState({
    app_display_version: 'alpha0.4', app_semver: '0.4.0-alpha.4',
    gpu_diagnostics: initialGpu,
    diagnostic_summary: { segment_count: 2, total_recorded_sec: 125, rough_cut_matches: 1, rough_cut_clips: 6, export_count: 1, anomaly_count: 1, anomalies: [{ code: 'OBS_RUNNING_ON_IGPU', severity: 'warning', message: '核显告警' }], obs_logs_available: true },
  }));

  await useAppStore.getState().bootstrap();
  expect(useAppStore.getState().appDisplayVersion).toBe('alpha0.4');
  expect(useAppStore.getState().gpuDiagnostics?.obs_running_on_igpu).toBe(true);
  expect(useAppStore.getState().diagnosticSummary?.segment_count).toBe(2);

  // Calling setObsGpuPreference('remove') sets restart_pending=true; subsequent obs-status -> idle triggers refreshGpuDiagnostics()
  ipcMock.setObsGpuPreference.mockResolvedValueOnce({ ...initialGpu, restart_pending: true, obs_gpu_preference: 'not_set' });
  ipcMock.getGpuDiagnostics.mockResolvedValueOnce({ ...initialGpu, restart_pending: false, obs_running_on_igpu: false, warning_message: null });
  await useAppStore.getState().setObsGpuPreference('remove');
  expect(useAppStore.getState().gpuDiagnostics?.restart_pending).toBe(true);

  useAppStore.getState().handleObsStateChanged({ state: 'idle' });
  await vi.waitFor(() => expect(ipcMock.getGpuDiagnostics).toHaveBeenCalledTimes(1));
  expect(useAppStore.getState().gpuDiagnostics?.restart_pending).toBe(false);

  // exportDiagnosticZip forwards targetPath, includeObsLogs, revealAfterExport and pushes success toast
  ipcMock.exportDiagnosticZip.mockResolvedValueOnce({
    zip_path: 'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
    size_bytes: 42_000,
    included_files: ['agent.md', 'summary.json'],
    anomaly_count: 1,
  });
  const res = await useAppStore.getState().exportDiagnosticZip('C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip', true, true);
  expect(ipcMock.exportDiagnosticZip).toHaveBeenCalledWith('C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip', true, true);
  expect(res?.size_bytes).toBe(42_000);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts`
Expected: FAIL (missing types, IPC methods, and store actions).

- [ ] **Step 3: Implement TS types, IPC methods, Zustand store slices, and `App.tsx` event listener**

1. Add all new types to `src/types/ipc.ts` and widen `CaptureMode` with `'window_wgc'`.
2. In `src/lib/ipc.ts`:
   - Import `save as saveDialog` from `@tauri-apps/plugin-dialog`.
   - Update browser fallback versions (`'alpha0.4'` / `'0.4.0-alpha.4'`).
   - Add `getGpuDiagnostics`, `setObsGpuPreference(mode)` (`invoke('set_obs_gpu_preference', { mode })`), `getDiagnosticSummary`, `exportDiagnosticZip(targetPath, includeObsLogs, revealAfterExport)` (`invoke('export_diagnostic_zip', { targetPath, includeObsLogs, revealAfterExport })`), `pickSaveZipPath(defaultFileName)` (calls `saveDialog({ defaultPath: defaultFileName, filters: [{ name: 'ZIP 诊断包', extensions: ['zip'] }] })`), and `onGpuDiagnosticsUpdated` subscribing to `'gpu-diagnostics-updated'`.
3. In `src/store/useAppStore.ts`:
   - Update default version fallbacks (`'alpha0.4'` / `'0.4.0-alpha.4'`).
   - Hydrate `gpuDiagnostics` and `diagnosticSummary` in `bootstrap()`.
   - Implement `refreshGpuDiagnostics`, `handleGpuDiagnosticsUpdated`, `setObsGpuPreference`, `refreshDiagnosticSummary`, `exportDiagnosticZip` (pushing success/error toasts).
   - In `handleObsStateChanged(obsState)`: when transitioning to `obsState.state === 'idle'` (either from `disconnected`/`connecting` or while `gpuDiagnostics?.restart_pending`), invoke `void get().refreshGpuDiagnostics()` so post-restart adapter status updates immediately.
4. In `src/App.tsx`: wire `onGpuDiagnosticsUpdated: (diag) => useAppStore.getState().handleGpuDiagnosticsUpdated(diag)` inside `ipc.subscribeEvents`.
5. Update existing `alpha0.3` version expectations in `src/store/__tests__/useAppStore.test.ts` and add the new test mocks.

- [ ] **Step 4: Run store tests and TypeScript typecheck**

Run: `pnpm test src/store/__tests__/useAppStore.test.ts && pnpm exec tsc --noEmit`
Expected: PASS (all store tests pass, zero TypeScript errors).

- [ ] **Step 5: Commit**

```bash
git add src/types/ipc.ts src/lib/ipc.ts src/store/useAppStore.ts src/App.tsx src/store/__tests__/useAppStore.test.ts
git commit -m "feat(ui): extend IPC types and Zustand store for WGC, GPU diagnostics, and Diagnostic ZIP export"
```

---

### Task 9: Frontend UI Fixes & Panels — TopBar PUBG Pill Relocation, SettingsModal TabBar Scrollbar Fix, 4th `WindowWgc` Mode, GPU/Optimus Card & `关于` Diagnostic ZIP Card

**Files:**
- Modify: `src/components/TopBar.tsx:192-320`
- Modify: `src/components/SettingsModal.tsx:1-60`, `SettingsModal.tsx:1105-1210`, `SettingsModal.tsx:1530-1655`, `SettingsModal.tsx:2700-3068`
- Modify: `src/components/__tests__/Alpha03Workbench.test.tsx`
- Modify: `src/components/__tests__/SettingsAndMontage.test.tsx`
- Create: `src/components/__tests__/Alpha04SettingsAndTopBar.test.tsx`

**Interfaces:**
- Consumes: `useAppStore` (`gpuDiagnostics`, `diagnosticSummary`, `exportingDiagnostic`, `updatingGpuPreference`, `refreshGpuDiagnostics`, `setObsGpuPreference`, `refreshDiagnosticSummary`, `exportDiagnosticZip`) and `ipc.pickSaveZipPath` from Task 8.
- Produces:
  - `TopBar`: left brand area holds ONLY `[Logo + PUBGAutoRec]` and `[version badge]`; right status bar holds `[upload pill?] -> [data-testid="topbar-storage-stats"] -> [data-testid="topbar-pubg-status"] -> [data-testid="topbar-obs-status"]` with unified `text-[12px]` & `whitespace-nowrap`.
  - `SettingsModal`:
    - Flexbox anti-scrollbar fix: Header `shrink-0`, TabBar (`role="tablist"`) `shrink-0 overflow-x-auto overflow-y-hidden`, each Tab button `shrink-0 whitespace-nowrap`, TabBody (`role="tabpanel"`) `flex-1 min-h-0 overflow-y-auto`, Footer `shrink-0`.
    - `recording` tab: 2×2 symmetric 4-mode `CaptureMode` selector (`游戏窗口`, `全屏游戏`, `窗口捕获 (WGC 无注入)`, `显示器捕获`) +「显卡与编码器状态」card (`data-testid="settings-gpu-card"`) with opt-in `锁定便携 OBS 使用高性能独显` & `移除显卡偏好` buttons for hybrid managed portable OBS.
    - `about` tab:「运行日志与诊断包」card (`data-testid="settings-diagnostic-card"`) with 1-line session summary, anomaly badge, `附带便携 OBS 日志（自动脱敏，推荐开启）` checkbox (default `true`), `导出诊断包 (.zip)` (save dialog, `revealAfterExport = true`), and `快速导出到 logs 并打开` (`targetPath = null, revealAfterExport = true`).

- [ ] **Step 1: Write failing component tests in `src/components/__tests__/Alpha04SettingsAndTopBar.test.tsx`**

```tsx
it('places TopBar PUBG status pill on the right between storage telemetry and OBS pill at unified 12px size', () => {
  render(<TopBar />);
  const storage = screen.getByTestId('topbar-storage-stats');
  const pubg = screen.getByTestId('topbar-pubg-status');
  const obs = screen.getByTestId('topbar-obs-status');
  expect(storage.compareDocumentPosition(pubg) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(pubg.compareDocumentPosition(obs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(pubg.className).toContain('text-[12px]');
  expect(pubg.className).toContain('whitespace-nowrap');
  expect(obs.className).toContain('whitespace-nowrap');
});

it('fixes SettingsModal Flexbox chain so TabBar never shrinks or scrolls vertically', () => {
  render(<SettingsModal isOpen={true} onClose={vi.fn()} />);
  const tablist = screen.getByRole('tablist', { name: '设置分类' });
  const tabpanel = screen.getByRole('tabpanel');
  expect(tablist.className).toContain('shrink-0');
  expect(tablist.className).toContain('overflow-y-hidden');
  expect(tabpanel.className).toContain('min-h-0');
  for (const tab of screen.getAllByRole('tab')) {
    expect(tab.className).toContain('shrink-0');
  }
});

it('renders 4th WindowWgc capture mode, hybrid GPU card with opt-in Optimus buttons, and About diagnostic ZIP card', async () => {
  const user = userEvent.setup();
  const setObsGpuPrefSpy = vi.fn().mockResolvedValue(null);
  const exportDiagSpy = vi.fn().mockResolvedValue({ zip_path: 'D:\\PUBGAutoRec\\logs\\diag.zip', size_bytes: 20480, included_files: ['agent.md'], anomaly_count: 1 });
  mockIpc.pickSaveZipPath.mockResolvedValueOnce('C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip');
  useAppStore.setState({
    gpuDiagnostics: {
      adapters: [{ index: 0, name: 'AMD Radeon(TM) 780M Graphics', vendor_id: 0x1002, device_id: 0x15bf, dedicated_vram_mb: 4096, luid_hex: '0:1', is_discrete: false }, { index: 1, name: 'NVIDIA GeForce RTX 4070 Laptop GPU', vendor_id: 0x10de, device_id: 0x2860, dedicated_vram_mb: 8192, luid_hex: '0:2', is_discrete: true }],
      is_hybrid_laptop: true, selected_encoder: 'jim_nvenc', selected_encoder_id: 'jim_nvenc',
      encoder_probes: [], obs_gpu_preference: 'not_set', obs_actual_d3d11_adapter: 'AMD Radeon(TM) 780M Graphics',
      nvenc_cuda_fallback: true, obs_running_on_igpu: true, is_managed_portable_obs: true, restart_pending: false,
      warning_message: '检测到双显卡笔记本上 OBS 运行在核显上',
    },
    diagnosticSummary: {
      segment_count: 2, total_recorded_sec: 125, rough_cut_matches: 1, rough_cut_clips: 6,
      export_count: 1, anomaly_count: 1, anomalies: [{ code: 'OBS_RUNNING_ON_IGPU', severity: 'warning', message: '核显' }], obs_logs_available: true,
    },
    setObsGpuPreference: setObsGpuPrefSpy,
    exportDiagnosticZip: exportDiagSpy,
  });

  render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

  await user.click(screen.getByRole('tab', { name: /录制与热键/ }));
  const wgcBtn = screen.getByRole('button', { name: /窗口捕获 \(WGC 无注入\)/ });
  await user.click(wgcBtn);
  expect(wgcBtn).toHaveAttribute('aria-pressed', 'true');
  expect(screen.getByTestId('settings-gpu-card')).toHaveTextContent('jim_nvenc');
  await user.click(screen.getByRole('button', { name: /锁定便携 OBS 使用高性能独显/ }));
  expect(setObsGpuPrefSpy).toHaveBeenCalledWith('high_performance');
  await user.click(screen.getByRole('button', { name: /移除显卡偏好/ }));
  expect(setObsGpuPrefSpy).toHaveBeenCalledWith('remove');

  await user.click(screen.getByRole('tab', { name: /关于/ }));
  const diagCard = screen.getByTestId('settings-diagnostic-card');
  expect(diagCard).toHaveTextContent('本次会话：已录制 2 段（02:05）· 粗剪 1 局 / 6 片段 · 导出 1 次');
  expect(screen.getByRole('checkbox', { name: /附带便携 OBS 日志/ })).toBeChecked();
  await user.click(screen.getByRole('button', { name: /导出诊断包 \(\.zip\)/ }));
  expect(mockIpc.pickSaveZipPath).toHaveBeenCalledWith(expect.stringMatching(/^PUBGAutoRec-diag-\d{8}-\d{6}\.zip$/));
  expect(exportDiagSpy).toHaveBeenCalledWith('C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip', true, true);
  await user.click(screen.getByRole('button', { name: /快速导出到 logs 并打开/ }));
  expect(exportDiagSpy).toHaveBeenCalledWith(null, true, true);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/components/__tests__/Alpha04SettingsAndTopBar.test.tsx`
Expected: FAIL (missing test ids, old TopBar placement, missing `shrink-0`/`overflow-y-hidden`/`min-h-0`, missing 4th mode & cards).

- [ ] **Step 3: Implement TopBar relocation, SettingsModal Flexbox fix, 4th capture mode, GPU card, and Diagnostic ZIP card**

1. **`src/components/TopBar.tsx`**:
   - Remove `<button data-testid="topbar-pubg-status">` from the left container (`L222-248`) and insert it in the right container (`L252-317`) between the storage div (add `data-testid="topbar-storage-stats"` and `whitespace-nowrap`) and `<button data-testid="topbar-obs-status">` (add `whitespace-nowrap`).
   - Update PUBG pill classes from `text-[11px]` to `text-[12px] whitespace-nowrap` and upload pill with `whitespace-nowrap`.
2. **`src/components/SettingsModal.tsx`**:
   - Update fallback versions (`L1110-1111`) to `'alpha0.4'` / `'0.4.0-alpha.4'`.
   - Fix Flexbox chain: Header (`L1139`) + `shrink-0`; TabBar (`L1166`) + `shrink-0 overflow-y-hidden`; Tab `<button>` (`L1178`) + `shrink-0`; TabBody (`L1203`) + `min-h-0`; Footer (`L3029`) + `shrink-0`.
   - In `recording` tab (`L1545-1597`): change grid to `grid-cols-1 sm:grid-cols-2`, add 4th option `window_wgc` (`窗口捕获 (WGC 无注入)`, description explicitly noting `"推荐无边框窗口/窗口化玩家使用；独占全屏请优先使用「游戏窗口」或「全屏游戏」"`).
   - Add「显卡与编码器状态」card (`data-testid="settings-gpu-card"`) below OBS capture settings in `recording` tab:
     - Shows detected DXGI GPUs, active OBS `30.2.3` encoder ID (`gpuDiagnostics.selected_encoder_id`: `jim_nvenc` / `h264_texture_amf` / `obs_qsv11_v2` / `obs_x264`), and OBS actual D3D11 adapter;
     - Renders amber diagnostic warning bar when `gpuDiagnostics.warning_message` is present, and inline info indicator when `gpuDiagnostics.restart_pending` is true;
     - When `gpuDiagnostics.is_hybrid_laptop && gpuDiagnostics.is_managed_portable_obs`: renders **「锁定便携 OBS 使用高性能独显」** and **「移除显卡偏好」** buttons calling `setObsGpuPreference('high_performance' | 'remove')`, with exact portability disclaimer from Spec §5.2E.3.
     - Auto-call `refreshGpuDiagnostics()` when switching to `recording` tab (while modal is open).
   - Add「运行日志与诊断包」card (`data-testid="settings-diagnostic-card"`) inside `about` tab alongside「在线更新与加速镜像」:
     - Auto-call `refreshDiagnosticSummary()` when switching to `about` tab (while modal is open).
     - Format `total_recorded_sec` as `MM:SS` in `本次会话：已录制 N 段（MM:SS）· 粗剪 N 局 / N 片段 · 导出 N 次` + amber anomaly badge when `anomaly_count > 0`.
     - Controlled checkbox `附带便携 OBS 日志（自动脱敏，推荐开启）` defaulting to `true`.
     - Primary button `导出诊断包 (.zip)`: generates local timestamp filename `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`, calls `ipc.pickSaveZipPath(defaultName)`, and if non-null invokes `exportDiagnosticZip(chosenPath, includeObsLogs, true)` immediately (independent of bottom Save).
     - Secondary button `快速导出到 logs 并打开`: calls `exportDiagnosticZip(null, includeObsLogs, true)`.
     - Bottom privacy note matching Spec §5.4E verbatim.
3. Update `alpha0.3` version expectations and new mock IPC entries in `src/components/__tests__/Alpha03Workbench.test.tsx` and `src/components/__tests__/SettingsAndMontage.test.tsx`.

- [ ] **Step 4: Run full frontend test suite, typecheck, and Vite build**

Run: `pnpm test && pnpm exec tsc --noEmit && pnpm build`
Expected: PASS (all Vitest suites green, zero TypeScript errors, production build succeeds).

- [ ] **Step 5: Commit**

```bash
git add src/components/TopBar.tsx src/components/SettingsModal.tsx src/components/__tests__/Alpha03Workbench.test.tsx src/components/__tests__/SettingsAndMontage.test.tsx src/components/__tests__/Alpha04SettingsAndTopBar.test.tsx
git commit -m "feat(ui): relocate TopBar PUBG pill, fix SettingsModal TabBar scrollbar, add WGC mode, GPU card, and Diagnostic ZIP export"
```

---

### Task 10: Packaging Hook/Helper Integrity Guards, CI Release Notes, Docs (`CHANGELOG.md` / `README.md`) & Full Verification

**Files:**
- Modify: `scripts/package-portable.ps1:20-35`, `package-portable.ps1:370-385`, `package-portable.ps1:685-696`
- Modify: `.github/workflows/build-windows.yml:50-77`, `build-windows.yml:148-168`
- Modify: `CHANGELOG.md`
- Modify: `README.md`

**Interfaces:**
- Consumes: Finalized `alpha0.4` / `0.4.0-alpha.4` version constants, `obs-templates/{scene-template.json,global.ini}`, and OBS `30.2.3` helper/hook layout.
- Produces:
  - Packaging integrity guards verifying all WGC, GPU-probe helper, and game-capture hook binaries remain intact in both `$requiredObsFiles` and `$obsRequiredEntries`.
  - Release workflow defaulting to `alpha0.4` with updated `CHANGELOG.md` section `## [alpha0.4] (0.4.0-alpha.4) - 2026-12-29` (parsed by `build-windows.yml:206` for `latest.json` release notes).

- [ ] **Step 1: Update `scripts/package-portable.ps1`**

1. Update default `[string]$Version = "alpha0.4"` and `.EXAMPLE` comments to `alpha0.4`.
2. Add the 7 required OBS `30.2.3` WGC / hardware-probe / hook files to `$requiredObsFiles` (`L370-378`):
   - `bin\64bit\libobs-winrt.dll`
   - `bin\64bit\obs-nvenc-test.exe`
   - `bin\64bit\obs-amf-test.exe`
   - `bin\64bit\obs-qsv-test.exe`
   - `data\obs-plugins\win-capture\graphics-hook64.dll`
   - `data\obs-plugins\win-capture\inject-helper64.exe`
   - `data\obs-plugins\win-capture\get-graphics-offsets64.exe`
3. Mirror all 7 entries under `obs-portable/...` in `$obsRequiredEntries` (`L685-694`).

- [ ] **Step 2: Update `.github/workflows/build-windows.yml`**

1. Update `RELEASE_VERSION` fallback (`L75`) from `'alpha0.3'` to `'alpha0.4'`.
2. In the Ubuntu `Validate official plugin manifests and OBS scene template` step (`L50-54`), add a check asserting `obs-templates/global.ini` contains `PreviewEnabled=false` and `obs-templates/scene-template.json` contains `"PUBG Window Capture"`.
3. Update the Release Notes body (`L148-168`) to mention `alpha0.4` highlights (4 capture modes incl. WGC, real GPU/encoder probing & hybrid laptop Optimus support, PUBG `2612.x` replay compatibility, and 1-click redacted Diagnostic ZIP export with `agent.md`).

- [ ] **Step 3: Update `CHANGELOG.md` and `README.md` for `alpha0.4`**

1. Prepend `## [alpha0.4] (0.4.0-alpha.4) - 2026-12-29` in `CHANGELOG.md` (matching exact `## [$tag]` prefix expected by `build-windows.yml:206`) and update the version mapping line to list `alpha0.4` = `0.4.0-alpha.4`.
2. Update `README.md` version badges, artifact table, packaging examples, capture-mode documentation (4 modes including `WindowWgc`), hybrid-GPU/Optimus opt-in guide, and Diagnostic ZIP (`agent.md`) troubleshooting guide.

- [ ] **Step 4: Run full cross-stack verification suite**

Run:
```bash
jq . plugins/*/plugin.json obs-templates/scene-template.json > /dev/null
grep -q "PreviewEnabled=false" obs-templates/global.ini
grep -q "PUBG Window Capture" obs-templates/scene-template.json
cargo test --workspace --exclude pubgautorec
cargo clippy --workspace --exclude pubgautorec --all-targets -- -D warnings
cargo check --workspace
pnpm test
pnpm exec tsc --noEmit
pnpm build
```
Expected: ALL commands exit `0` with zero test failures, zero clippy warnings, and zero TypeScript/Vite build errors.

- [ ] **Step 5: Commit**

```bash
git add scripts/package-portable.ps1 .github/workflows/build-windows.yml CHANGELOG.md README.md
git commit -m "build(release): add OBS hook/helper packaging guards, update CI/docs for alpha0.4"
```
