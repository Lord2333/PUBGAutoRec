use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use pubgautorec_core::config::{
    self, AppConfig, LoadedConfig, ResolvedPaths,
};
use pubgautorec_core::ffmpeg::{self, ExportProgress, ExportSegment};
use pubgautorec_core::library::{
    self, ExportedVideoInfo, MatchManifest, MontageDraft, StorageStats,
};
use pubgautorec_core::obs_controller::ObsConnectionState;
use pubgautorec_core::{AppError, APP_DISPLAY_VERSION, APP_SEMVER};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcut, GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use uuid::Uuid;

pub const EVENT_OBS_STATUS: &str = "obs-status";
pub const EVENT_MATCH_PROCESSED: &str = "match-processed";
pub const EVENT_MANUAL_MARK: &str = "manual-mark";
pub const EVENT_EXPORT_PROGRESS: &str = "export-progress";
pub const EVENT_EXPORT_FINISHED: &str = "export-finished";
pub const EVENT_APP_WARNING: &str = "app-warning";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BootstrapState {
    pub app_display_version: String,
    pub app_semver: String,
    pub config: AppConfig,
    pub paths: ResolvedPaths,
    pub warnings: Vec<String>,
    pub matches: Vec<MatchManifest>,
    pub montage_draft: MontageDraft,
    pub storage_stats: StorageStats,
    pub obs_state: ObsConnectionState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportSegmentInput {
    pub match_folder: String,
    pub clip_id: String,
    pub trim_start_sec: f64,
    pub trim_end_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportRequest {
    pub label: String,
    pub segments: Vec<ExportSegmentInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportStarted {
    pub job_id: String,
    pub output_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportProgressPayload {
    pub job_id: String,
    pub percent: f32,
    pub out_time_sec: f64,
    pub total_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFinishedPayload {
    pub job_id: String,
    pub output_path: Option<String>,
    pub success: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualMarkPayload {
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone)]
pub enum RecorderCmd {
    UpdateConfig {
        config: Box<AppConfig>,
        paths: Box<ResolvedPaths>,
    },
    ToggleManualRecording,
    TriggerManualMark,
}

#[derive(Debug, Default)]
pub struct ExportJobRegistry {
    tokens: Mutex<HashMap<String, CancellationToken>>,
}

impl ExportJobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, job_id: String) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut guard) = self.tokens.lock() {
            guard.insert(job_id, token.clone());
        }
        token
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        if let Ok(guard) = self.tokens.lock() {
            if let Some(token) = guard.get(job_id) {
                token.cancel();
                return true;
            }
        }
        false
    }

    pub fn remove(&self, job_id: &str) -> Option<CancellationToken> {
        self.tokens
            .lock()
            .ok()
            .and_then(|mut guard| guard.remove(job_id))
    }

    pub fn contains(&self, job_id: &str) -> bool {
        self.tokens
            .lock()
            .ok()
            .is_some_and(|guard| guard.contains_key(job_id))
    }
}

pub struct AppState {
    pub app_root: PathBuf,
    pub loaded: Mutex<LoadedConfig>,
    pub obs_state: Mutex<ObsConnectionState>,
    pub recorder_tx: mpsc::Sender<RecorderCmd>,
    pub export_jobs: Arc<ExportJobRegistry>,
    pub registered_hotkey: Mutex<Option<String>>,
}

impl AppState {
    pub fn new(
        app_root: PathBuf,
        loaded: LoadedConfig,
        recorder_tx: mpsc::Sender<RecorderCmd>,
    ) -> Self {
        Self {
            app_root,
            loaded: Mutex::new(loaded),
            obs_state: Mutex::new(ObsConnectionState::Disconnected),
            recorder_tx,
            export_jobs: Arc::new(ExportJobRegistry::new()),
            registered_hotkey: Mutex::new(None),
        }
    }

    pub fn snapshot_loaded(&self) -> Result<LoadedConfig, String> {
        self.loaded
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| "Application config state lock poisoned".to_string())
    }

    pub fn snapshot_obs_state(&self) -> ObsConnectionState {
        self.obs_state
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or(ObsConnectionState::Disconnected)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    OpenDir(PathBuf),
    RevealFile(PathBuf),
}

/// Resolves the portable application root directory (directory containing the current executable,
/// falling back to the current working directory).
pub fn resolve_app_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .filter(|dir| !dir.as_os_str().is_empty())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Dynamically allows the active `clips_dir`, `export_dir`, and optional watermark image
/// in Tauri v2's `asset://` protocol scope so media and images on any drive load safely.
pub fn sync_asset_scope(app: &AppHandle, paths: &ResolvedPaths) {
    let scope = app.asset_protocol_scope();

    if let Err(err) = scope.allow_directory(&paths.clips_dir, true) {
        warn!(
            "Failed to allow clips_dir '{}' in asset protocol scope: {err}",
            paths.clips_dir.display()
        );
    }

    if let Err(err) = scope.allow_directory(&paths.export_dir, true) {
        warn!(
            "Failed to allow export_dir '{}' in asset protocol scope: {err}",
            paths.export_dir.display()
        );
    }

    if let Some(img) = &paths.watermark_image {
        if let Err(err) = scope.allow_file(img) {
            warn!(
                "Failed to allow watermark image '{}' in asset protocol scope: {err}",
                img.display()
            );
        }
    }

    let assets_dir = paths.app_root.join("assets");
    if assets_dir.is_dir() {
        if let Err(err) = scope.allow_directory(&assets_dir, true) {
            warn!(
                "Failed to allow portable assets dir '{}' in asset protocol scope: {err}",
                assets_dir.display()
            );
        }
    }
}

/// Parses a user-configured global shortcut string (e.g. `"F8"`, `"Ctrl+F8"`).
pub fn parse_shortcut_str(raw: &str) -> Result<Shortcut, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Hotkey string is empty".to_string());
    }

    Shortcut::from_str(trimmed)
        .or_else(|_| Shortcut::from_str(&trimmed.to_ascii_uppercase()))
        .map_err(|err| format!("Invalid hotkey '{trimmed}': {err}"))
}

/// Determines whether `save_app_config` should invoke `register_manual_hotkey`.
/// Retries registration when the configured hotkey changed OR when the shortcut plugin is active
/// and the currently registered shortcut does not match the desired config hotkey (e.g. after a
/// prior OS hotkey conflict or startup registration failure).
pub fn should_reregister_hotkey(
    previous_config_hotkey: &str,
    next_config_hotkey: &str,
    currently_registered: Option<&str>,
    plugin_active: bool,
) -> bool {
    let prev_trimmed = previous_config_hotkey.trim();
    let next_trimmed = next_config_hotkey.trim();
    if !next_trimmed.eq_ignore_ascii_case(prev_trimmed) {
        return true;
    }
    if !plugin_active {
        return false;
    }
    match currently_registered.map(str::trim) {
        None => !next_trimmed.is_empty(),
        Some(reg) => {
            if next_trimmed.is_empty() {
                !reg.is_empty()
            } else {
                match (parse_shortcut_str(reg), parse_shortcut_str(next_trimmed)) {
                    (Ok(a), Ok(b)) => a != b,
                    _ => !reg.eq_ignore_ascii_case(next_trimmed),
                }
            }
        }
    }
}

fn bind_manual_mark_shortcut(
    app: &AppHandle,
    shortcut: Shortcut,
    hotkey_label: String,
) -> Result<(), String> {
    let label_for_err = hotkey_label.clone();
    app.global_shortcut()
        .on_shortcut(shortcut, move |app_handle, _shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            if let Some(app_state) = app_handle.try_state::<AppState>() {
                if let Err(err) = app_state
                    .recorder_tx
                    .try_send(RecorderCmd::TriggerManualMark)
                {
                    warn!("Failed to dispatch manual mark from hotkey '{hotkey_label}': {err}");
                }
            }
        })
        .map_err(|err| format!("注册全局热键 '{label_for_err}' 失败: {err}"))
}

/// Registers (or re-registers) the global manual-mark shortcut cleanly without panicking
/// on headless or Wayland environments where global hotkeys may be unavailable.
/// If registering the new shortcut fails, clears stale state and attempts to restore the
/// previously active shortcut so the user does not lose their working binding.
pub fn register_manual_hotkey(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    if app.try_state::<GlobalShortcut<tauri::Wry>>().is_none() {
        warn!("Global shortcut plugin is not active on this environment; skipping hotkey '{hotkey}'");
        return Err("全局热键服务在当前桌面环境下不可用".to_string());
    }

    let state = app.state::<AppState>();
    let previous = state
        .registered_hotkey
        .lock()
        .ok()
        .and_then(|guard| guard.clone());

    let trimmed = hotkey.trim();
    if trimmed.is_empty() {
        if let Some(prev) = previous {
            if let Ok(prev_shortcut) = parse_shortcut_str(&prev) {
                let _ = app.global_shortcut().unregister(prev_shortcut);
            }
        }
        if let Ok(mut guard) = state.registered_hotkey.lock() {
            *guard = None;
        }
        return Ok(());
    }

    let parsed = parse_shortcut_str(trimmed)?;

    // Short-circuit if the exact same shortcut is already registered.
    if let Some(prev) = &previous {
        if let Ok(prev_shortcut) = parse_shortcut_str(prev) {
            if prev_shortcut == parsed {
                return Ok(());
            }
        }
    }

    // Unregister previous shortcut and immediately clear registered_hotkey so state
    // never becomes stale if the subsequent registration fails.
    let prev_parsed = previous
        .as_deref()
        .and_then(|prev| parse_shortcut_str(prev).ok());
    if let Some(prev_shortcut) = prev_parsed {
        if let Err(err) = app.global_shortcut().unregister(prev_shortcut) {
            debug!("Ignoring error unregistering previous hotkey: {err}");
        }
        if let Ok(mut guard) = state.registered_hotkey.lock() {
            *guard = None;
        }
    }

    match bind_manual_mark_shortcut(app, parsed, trimmed.to_string()) {
        Ok(()) => {
            if let Ok(mut guard) = state.registered_hotkey.lock() {
                *guard = Some(trimmed.to_string());
            }
            info!("Registered global manual-mark hotkey '{trimmed}'");
            Ok(())
        }
        Err(err) => {
            if let (Some(prev_label), Some(prev_shortcut)) = (previous, prev_parsed) {
                match bind_manual_mark_shortcut(app, prev_shortcut, prev_label.clone()) {
                    Ok(()) => {
                        if let Ok(mut guard) = state.registered_hotkey.lock() {
                            *guard = Some(prev_label.clone());
                        }
                        warn!(
                            "Failed to register hotkey '{trimmed}'; restored previous hotkey '{prev_label}'"
                        );
                    }
                    Err(restore_err) => {
                        if let Ok(mut guard) = state.registered_hotkey.lock() {
                            *guard = None;
                        }
                        warn!(
                            "Failed to register hotkey '{trimmed}' and failed to restore '{prev_label}': {restore_err}"
                        );
                    }
                }
            }
            Err(err)
        }
    }
}

/// Validates and resolves an `open_folder` request into either an allowed managed directory
/// or a canonicalized file path strictly contained inside one of the app's managed directories.
pub fn resolve_open_target(
    kind: &str,
    path: Option<&str>,
    paths: &ResolvedPaths,
) -> Result<OpenTarget, String> {
    match kind {
        "clips" => Ok(OpenTarget::OpenDir(paths.clips_dir.clone())),
        "exports" => Ok(OpenTarget::OpenDir(paths.export_dir.clone())),
        "cache" => Ok(OpenTarget::OpenDir(paths.cache_dir.clone())),
        "reveal_file" => {
            let raw = path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "reveal_file requires a non-empty file path".to_string())?;

            if raw.contains('\0') {
                return Err("File path contains invalid NUL character".to_string());
            }

            let raw_path = Path::new(raw);
            if raw_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                return Err("Path traversal ('..') is not allowed in reveal_file".to_string());
            }

            let candidate = if raw_path.is_relative() {
                paths.app_root.join(raw_path)
            } else {
                raw_path.to_path_buf()
            };

            let canonical = fs::canonicalize(&candidate)
                .map_err(|err| format!("Target file does not exist or cannot be accessed: {err}"))?;

            if !canonical.is_file() {
                return Err("reveal_file target must be an existing file".to_string());
            }

            let allowed_roots: Vec<PathBuf> = [
                &paths.clips_dir,
                &paths.export_dir,
                &paths.cache_dir,
                &paths.app_root,
            ]
            .into_iter()
            .filter_map(|root| fs::canonicalize(root).ok())
            .collect();

            if !allowed_roots.iter().any(|root| canonical.starts_with(root)) {
                return Err(
                    "Requested file path is outside PUBGAutoRec managed directories".to_string(),
                );
            }

            Ok(OpenTarget::RevealFile(canonical))
        }
        other => Err(format!("Unsupported open_folder kind: '{other}'")),
    }
}

fn resolve_portable_relative(app_root: &Path, rel: &str) -> PathBuf {
    let normalized = rel.replace('\\', "/");
    let mut out = app_root.to_path_buf();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => out.push(seg),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    out
}

fn current_utc_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[tauri::command]
pub fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    let loaded = state.snapshot_loaded()?;
    let obs_state = state.snapshot_obs_state();

    let matches = library::list_matches(&loaded.paths.clips_dir).map_err(|e| e.to_string())?;
    let montage_draft =
        library::load_montage_draft(&loaded.paths.clips_dir).map_err(|e| e.to_string())?;
    let storage_stats = library::compute_storage_stats(
        &loaded.paths.cache_dir,
        &loaded.paths.clips_dir,
        &loaded.paths.export_dir,
    );

    Ok(BootstrapState {
        app_display_version: APP_DISPLAY_VERSION.to_string(),
        app_semver: APP_SEMVER.to_string(),
        config: loaded.config,
        paths: loaded.paths,
        warnings: loaded.warnings,
        matches,
        montage_draft,
        storage_stats,
        obs_state,
    })
}

#[tauri::command]
pub async fn save_app_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: AppConfig,
) -> Result<LoadedConfig, String> {
    let previous_hotkey = state
        .snapshot_loaded()?
        .config
        .manual_hotkey
        .trim()
        .to_string();
    let registered_hotkey = state
        .registered_hotkey
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    let shortcut_plugin_active = app.try_state::<GlobalShortcut<tauri::Wry>>().is_some();

    let (paths, mut warnings) =
        config::resolve_paths(&state.app_root, &mut config).map_err(|e| e.to_string())?;
    config::save_config(&state.app_root, &config).map_err(|e| e.to_string())?;

    sync_asset_scope(&app, &paths);

    let next_hotkey = config.manual_hotkey.trim().to_string();
    if should_reregister_hotkey(
        &previous_hotkey,
        &next_hotkey,
        registered_hotkey.as_deref(),
        shortcut_plugin_active,
    ) {
        if let Err(err) = register_manual_hotkey(&app, &next_hotkey) {
            warn!("Failed to re-register manual hotkey '{next_hotkey}': {err}");
            warnings.push(err);
        }
    }

    let updated = LoadedConfig {
        config: config.clone(),
        paths: paths.clone(),
        warnings: warnings.clone(),
    };

    {
        let mut guard = state
            .loaded
            .lock()
            .map_err(|_| "Application config state lock poisoned".to_string())?;
        *guard = updated.clone();
    }

    if let Err(err) = state
        .recorder_tx
        .send(RecorderCmd::UpdateConfig {
            config: Box::new(config),
            paths: Box::new(paths),
        })
        .await
    {
        warn!("Failed to forward updated config to recorder task: {err}");
    }

    Ok(updated)
}

#[tauri::command]
pub fn copy_watermark_to_portable(
    app: AppHandle,
    state: State<'_, AppState>,
    source_path: String,
) -> Result<String, String> {
    let rel_path = config::copy_watermark_image(&state.app_root, Path::new(&source_path))
        .map_err(|e| e.to_string())?;

    let dest_path = resolve_portable_relative(&state.app_root, &rel_path);
    let scope = app.asset_protocol_scope();
    if let Err(err) = scope.allow_file(&dest_path) {
        warn!(
            "Failed to allow copied watermark '{}' in asset protocol scope: {err}",
            dest_path.display()
        );
    }
    if let Some(parent) = dest_path.parent() {
        let _ = scope.allow_directory(parent, true);
    }

    if let Ok(loaded) = state.snapshot_loaded() {
        sync_asset_scope(&app, &loaded.paths);
    }

    Ok(rel_path)
}

#[tauri::command]
pub fn list_matches(state: State<'_, AppState>) -> Result<Vec<MatchManifest>, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::list_matches(&clips_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_clip(
    state: State<'_, AppState>,
    match_folder: String,
    clip_id: String,
    trim_start_sec: Option<f64>,
    trim_end_sec: Option<f64>,
    selected: Option<bool>,
    favorite: Option<bool>,
) -> Result<MatchManifest, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::update_clip_state(
        &clips_dir,
        &match_folder,
        &clip_id,
        trim_start_sec,
        trim_end_sec,
        selected,
        favorite,
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn apply_retain_window(
    state: State<'_, AppState>,
    match_folder: String,
    pre_sec: f64,
    post_sec: f64,
) -> Result<MatchManifest, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::apply_match_retain_window(&clips_dir, &match_folder, pre_sec, post_sec)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_clip(
    state: State<'_, AppState>,
    match_folder: String,
    clip_id: String,
) -> Result<Option<MatchManifest>, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::delete_clip(&clips_dir, &match_folder, &clip_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_match(state: State<'_, AppState>, match_folder: String) -> Result<(), String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::delete_match(&clips_dir, &match_folder).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_montage_draft(state: State<'_, AppState>) -> Result<MontageDraft, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::load_montage_draft(&clips_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_montage_draft(state: State<'_, AppState>, draft: MontageDraft) -> Result<(), String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::save_montage_draft(&clips_dir, &draft).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn start_export(
    app: AppHandle,
    state: State<'_, AppState>,
    req: ExportRequest,
) -> Result<ExportStarted, String> {
    if req.segments.is_empty() {
        return Err("请至少选择 1 个片段再开始导出".to_string());
    }

    let loaded = state.snapshot_loaded()?;
    let items: Vec<(String, String, f64, f64)> = req
        .segments
        .iter()
        .map(|seg| {
            (
                seg.match_folder.clone(),
                seg.clip_id.clone(),
                seg.trim_start_sec,
                seg.trim_end_sec,
            )
        })
        .collect();

    let resolved_clips =
        library::resolve_clip_paths(&loaded.paths.clips_dir, &items).map_err(|e| e.to_string())?;

    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&state.app_root);
    let probe_bin = ffmpeg_bin.clone();
    let segments = tokio::task::spawn_blocking(move || -> Result<Vec<ExportSegment>, String> {
        let mut out = Vec::with_capacity(resolved_clips.len());
        for (clip_path, trim_start_sec, trim_end_sec) in resolved_clips {
            let has_audio = match ffmpeg::probe_media_info(&probe_bin, &clip_path) {
                Ok((_, has_audio)) => has_audio,
                Err(err) => {
                    warn!(
                        "Failed to probe media info for '{}', treating segment as video-only: {err}",
                        clip_path.display()
                    );
                    false
                }
            };
            out.push(ExportSegment {
                clip_path,
                trim_start_sec,
                trim_end_sec,
                has_audio,
            });
        }
        Ok(out)
    })
    .await
    .map_err(|err| format!("Export probe task failed: {err}"))??;

    fs::create_dir_all(&loaded.paths.export_dir)
        .map_err(|err| format!("Failed to prepare export directory: {err}"))?;

    let output_path =
        library::next_unique_export_path(&loaded.paths.export_dir, &req.label, current_utc_ms());
    let output_path_str = output_path.to_string_lossy().into_owned();
    let job_id = Uuid::new_v4().to_string();

    let cancel_token = state.export_jobs.register(job_id.clone());
    let export_jobs = Arc::clone(&state.export_jobs);
    let app_for_task = app.clone();
    let job_id_for_task = job_id.clone();
    let output_path_for_task = output_path.clone();
    let output_str_for_task = output_path_str.clone();
    let watermark = loaded.config.watermark.clone();
    let resolved_watermark_image = loaded.paths.watermark_image.clone();

    tauri::async_runtime::spawn(async move {
        let app_progress = app_for_task.clone();
        let job_id_progress = job_id_for_task.clone();

        let result = ffmpeg::run_export(
            &ffmpeg_bin,
            &segments,
            &watermark,
            resolved_watermark_image.as_deref(),
            &output_path_for_task,
            cancel_token.clone(),
            move |progress: ExportProgress| {
                let payload = ExportProgressPayload {
                    job_id: job_id_progress.clone(),
                    percent: progress.percent,
                    out_time_sec: progress.out_time_sec,
                    total_sec: progress.total_sec,
                };
                let _ = app_progress.emit(EVENT_EXPORT_PROGRESS, &payload);
            },
        )
        .await;

        export_jobs.remove(&job_id_for_task);

        let finished = match result {
            Ok(()) => ExportFinishedPayload {
                job_id: job_id_for_task,
                output_path: Some(output_str_for_task),
                success: true,
                cancelled: false,
                error: None,
            },
            Err(AppError::Cancelled) => ExportFinishedPayload {
                job_id: job_id_for_task,
                output_path: None,
                success: false,
                cancelled: true,
                error: None,
            },
            Err(err) => {
                let cancelled = cancel_token.is_cancelled();
                ExportFinishedPayload {
                    job_id: job_id_for_task,
                    output_path: None,
                    success: false,
                    cancelled,
                    error: if cancelled {
                        None
                    } else {
                        Some(err.to_string())
                    },
                }
            }
        };

        let _ = app_for_task.emit(EVENT_EXPORT_FINISHED, &finished);
    });

    Ok(ExportStarted {
        job_id,
        output_path: output_path_str,
    })
}

#[tauri::command]
pub fn cancel_export(state: State<'_, AppState>, job_id: String) -> Result<(), String> {
    if job_id.trim().is_empty() {
        return Err("Invalid export job_id".to_string());
    }
    if !state.export_jobs.cancel(&job_id) {
        debug!("cancel_export called for inactive or completed job '{job_id}'");
    }
    Ok(())
}

#[tauri::command]
pub fn list_exported_videos(
    state: State<'_, AppState>,
) -> Result<Vec<ExportedVideoInfo>, String> {
    let export_dir = state.snapshot_loaded()?.paths.export_dir;
    library::list_exported_videos(&export_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_storage_stats(state: State<'_, AppState>) -> Result<StorageStats, String> {
    let paths = state.snapshot_loaded()?.paths;
    Ok(library::compute_storage_stats(
        &paths.cache_dir,
        &paths.clips_dir,
        &paths.export_dir,
    ))
}

#[tauri::command]
pub fn open_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    path: Option<String>,
) -> Result<(), String> {
    let paths = state.snapshot_loaded()?.paths;
    let target = resolve_open_target(&kind, path.as_deref(), &paths)?;

    match target {
        OpenTarget::OpenDir(dir) => {
            fs::create_dir_all(&dir)
                .map_err(|err| format!("Failed to prepare directory '{}': {err}", dir.display()))?;
            app.opener()
                .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
                .map_err(|err| format!("Failed to open directory '{}': {err}", dir.display()))
        }
        OpenTarget::RevealFile(file) => app
            .opener()
            .reveal_item_in_dir(&file)
            .map_err(|err| format!("Failed to reveal file '{}': {err}", file.display())),
    }
}

#[tauri::command]
pub async fn toggle_manual_recording(state: State<'_, AppState>) -> Result<(), String> {
    state
        .recorder_tx
        .send(RecorderCmd::ToggleManualRecording)
        .await
        .map_err(|err| format!("Recorder task unavailable: {err}"))
}

#[tauri::command]
pub async fn trigger_manual_mark(state: State<'_, AppState>) -> Result<(), String> {
    state
        .recorder_tx
        .send(RecorderCmd::TriggerManualMark)
        .await
        .map_err(|err| format!("Recorder task unavailable: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{prefix}_{}", Uuid::new_v4()));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn make_resolved_paths(root: &Path) -> ResolvedPaths {
        let cache_dir = root.join("cache");
        let clips_dir = root.join("clips");
        let export_dir = root.join("exports");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&clips_dir).unwrap();
        fs::create_dir_all(&export_dir).unwrap();

        ResolvedPaths {
            app_root: root.to_path_buf(),
            cache_dir,
            clips_dir,
            export_dir,
            demos_dir: None,
            watermark_image: None,
        }
    }

    #[test]
    fn payload_structs_serialize_with_exact_ipc_schema() {
        let root = PathBuf::from("/tmp/pubgautorec-test");
        let bootstrap = BootstrapState {
            app_display_version: APP_DISPLAY_VERSION.to_string(),
            app_semver: APP_SEMVER.to_string(),
            config: AppConfig::default(),
            paths: ResolvedPaths {
                app_root: root.clone(),
                cache_dir: root.join("cache"),
                clips_dir: root.join("clips"),
                export_dir: root.join("exports"),
                demos_dir: None,
                watermark_image: None,
            },
            warnings: vec!["fallback warning".to_string()],
            matches: vec![],
            montage_draft: MontageDraft::default(),
            storage_stats: StorageStats {
                cache_bytes: 1024,
                clips_bytes: 2048,
                exports_bytes: 4096,
            },
            obs_state: ObsConnectionState::Recording {
                started_at_utc_ms: 1_798_460_130_000,
            },
        };

        let bs_val = serde_json::to_value(&bootstrap).unwrap();
        assert_eq!(bs_val["app_display_version"], "alpha0.1");
        assert_eq!(bs_val["app_semver"], "0.1.0-alpha.1");
        assert_eq!(bs_val["obs_state"]["state"], "recording");
        assert_eq!(bs_val["obs_state"]["started_at_utc_ms"], 1_798_460_130_000_i64);
        assert_eq!(bs_val["storage_stats"]["clips_bytes"], 2048);
        assert_eq!(bs_val["warnings"][0], "fallback warning");

        let req = ExportRequest {
            label: "Erangel_4K".to_string(),
            segments: vec![ExportSegmentInput {
                match_folder: "2026-12-28_20-15-30_Erangel_4K_#3".to_string(),
                clip_id: "clip_01".to_string(),
                trim_start_sec: 12.5,
                trim_end_sec: 48.0,
            }],
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back: ExportRequest = serde_json::from_str(&req_json).unwrap();
        assert_eq!(req_back, req);

        let started = ExportStarted {
            job_id: "job-123".to_string(),
            output_path: "/exports/PUBGAutoRec_test.mp4".to_string(),
        };
        let started_val = serde_json::to_value(&started).unwrap();
        assert_eq!(started_val["job_id"], "job-123");
        assert_eq!(started_val["output_path"], "/exports/PUBGAutoRec_test.mp4");

        let progress = ExportProgressPayload {
            job_id: "job-123".to_string(),
            percent: 42.5,
            out_time_sec: 17.0,
            total_sec: 40.0,
        };
        let progress_val = serde_json::to_value(&progress).unwrap();
        assert_eq!(progress_val["job_id"], "job-123");
        assert_eq!(progress_val["percent"], 42.5);
        assert_eq!(progress_val["out_time_sec"], 17.0);
        assert_eq!(progress_val["total_sec"], 40.0);

        let finished = ExportFinishedPayload {
            job_id: "job-123".to_string(),
            output_path: None,
            success: false,
            cancelled: true,
            error: None,
        };
        let finished_val = serde_json::to_value(&finished).unwrap();
        assert_eq!(finished_val["job_id"], "job-123");
        assert!(finished_val["output_path"].is_null());
        assert_eq!(finished_val["success"], false);
        assert_eq!(finished_val["cancelled"], true);
        assert!(finished_val["error"].is_null());

        let mark = ManualMarkPayload {
            timestamp_ms: 1_798_460_500_000,
        };
        let mark_val = serde_json::to_value(&mark).unwrap();
        assert_eq!(mark_val["timestamp_ms"], 1_798_460_500_000_i64);
    }

    #[test]
    fn export_job_registry_insert_cancel_and_remove() {
        let registry = ExportJobRegistry::new();

        let token_a = registry.register("job-a".to_string());
        let token_b = registry.register("job-b".to_string());

        assert!(registry.contains("job-a"));
        assert!(registry.contains("job-b"));
        assert!(!token_a.is_cancelled());
        assert!(!token_b.is_cancelled());

        assert!(registry.cancel("job-a"));
        assert!(token_a.is_cancelled());
        assert!(!token_b.is_cancelled());

        assert!(!registry.cancel("job-missing"));

        let removed = registry.remove("job-a");
        assert!(removed.is_some());
        assert!(!registry.contains("job-a"));
        assert!(registry.contains("job-b"));
        assert!(registry.remove("job-a").is_none());

        assert!(registry.cancel("job-b"));
        assert!(token_b.is_cancelled());
        assert!(registry.remove("job-b").is_some());
        assert!(!registry.contains("job-b"));
    }

    #[test]
    fn open_folder_resolves_managed_dirs_and_rejects_unknown_kind() {
        let tmp = TempDirGuard::new("pubg_open_dirs");
        let paths = make_resolved_paths(tmp.path());

        assert_eq!(
            resolve_open_target("clips", None, &paths).unwrap(),
            OpenTarget::OpenDir(paths.clips_dir.clone())
        );
        assert_eq!(
            resolve_open_target("exports", None, &paths).unwrap(),
            OpenTarget::OpenDir(paths.export_dir.clone())
        );
        assert_eq!(
            resolve_open_target("cache", None, &paths).unwrap(),
            OpenTarget::OpenDir(paths.cache_dir.clone())
        );

        let err = resolve_open_target("system32", None, &paths).unwrap_err();
        assert!(err.contains("Unsupported open_folder kind"));
    }

    #[test]
    fn open_folder_reveal_file_validates_scope_and_blocks_traversal() {
        let app_tmp = TempDirGuard::new("pubg_reveal_app");
        let outside_tmp = TempDirGuard::new("pubg_reveal_outside");
        let paths = make_resolved_paths(app_tmp.path());

        let exported_mp4 = paths.export_dir.join("PUBGAutoRec_test.mp4");
        fs::write(&exported_mp4, b"fake mp4").unwrap();

        let outside_file = outside_tmp.path().join("secret.txt");
        fs::write(&outside_file, b"outside").unwrap();

        // Valid exported file inside managed export_dir
        let resolved = resolve_open_target(
            "reveal_file",
            Some(exported_mp4.to_str().unwrap()),
            &paths,
        )
        .unwrap();
        assert_eq!(
            resolved,
            OpenTarget::RevealFile(fs::canonicalize(&exported_mp4).unwrap())
        );

        // Missing or empty path rejected
        assert!(resolve_open_target("reveal_file", None, &paths).is_err());
        assert!(resolve_open_target("reveal_file", Some("   "), &paths).is_err());

        // NUL byte rejected
        assert!(resolve_open_target("reveal_file", Some("bad\0path.mp4"), &paths).is_err());

        // Parent directory traversal rejected
        let traversal = format!("{}/../secret.txt", paths.export_dir.display());
        assert!(resolve_open_target("reveal_file", Some(&traversal), &paths).is_err());

        // Nonexistent file inside managed dir rejected
        let missing = paths.export_dir.join("does_not_exist.mp4");
        assert!(resolve_open_target("reveal_file", Some(missing.to_str().unwrap()), &paths).is_err());

        // Directory target rejected (must be a file)
        assert!(
            resolve_open_target("reveal_file", Some(paths.export_dir.to_str().unwrap()), &paths)
                .is_err()
        );

        // Existing file OUTSIDE managed directories rejected
        assert!(
            resolve_open_target("reveal_file", Some(outside_file.to_str().unwrap()), &paths)
                .is_err()
        );
    }

    #[test]
    fn parse_shortcut_str_accepts_valid_hotkeys_and_rejects_invalid() {
        assert!(parse_shortcut_str("F8").is_ok());
        assert!(parse_shortcut_str("f8").is_ok());
        assert!(parse_shortcut_str("Ctrl+F8").is_ok());
        assert!(parse_shortcut_str("Alt+Shift+F9").is_ok());

        assert!(parse_shortcut_str("").is_err());
        assert!(parse_shortcut_str("   ").is_err());
        assert!(parse_shortcut_str("NotARealKeyName123").is_err());
    }

    #[test]
    fn should_reregister_hotkey_retries_after_failure_and_skips_unchanged() {
        // Hotkey text changed -> always re-register
        assert!(should_reregister_hotkey("F8", "F9", Some("F8"), true));
        assert!(should_reregister_hotkey("F8", "F9", Some("F8"), false));

        // Unchanged & already matching registered shortcut -> skip
        assert!(!should_reregister_hotkey("F8", "F8", Some("F8"), true));
        assert!(!should_reregister_hotkey("F8", "f8", Some("F8"), true));

        // Unchanged config text, but startup registration failed (registered=None) -> retry when plugin active
        assert!(should_reregister_hotkey("F8", "F8", None, true));
        assert!(!should_reregister_hotkey("F8", "F8", None, false));

        // Previous save failed on F9 and rolled back to F8; retrying save with F9 -> retry!
        assert!(should_reregister_hotkey("F9", "F9", Some("F8"), true));

        // Clearing hotkey while one is still registered -> unregister
        assert!(should_reregister_hotkey("", "", Some("F8"), true));
        assert!(!should_reregister_hotkey("", "", None, true));
    }
}
