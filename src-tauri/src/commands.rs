use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pubgautorec_core::config::{self, AppConfig, LoadedConfig, ResolvedPaths};
use pubgautorec_core::ffmpeg::{self, ExportProgress, ExportSegment};
use pubgautorec_core::library::{
    self, ExportMetaRecord, ExportedVideoInfo, MatchManifest, MontageDraft, StorageStats,
};
use pubgautorec_core::obs_controller::ObsConnectionState;
use pubgautorec_core::plugins::{
    self, DiscoveredPlugin, MatchMetaPayload, PluginDiscoveryResult, PluginEvent, PluginHost,
    PluginRequest, SecretDirManager,
};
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
pub const EVENT_UPLOAD_PROGRESS: &str = "upload-progress";
pub const EVENT_UPLOAD_FINISHED: &str = "upload-finished";
pub const EVENT_PLUGIN_QR: &str = "plugin-qr";
pub const EVENT_CLOSE_CONFIRM_NEEDED: &str = "close-confirm-needed";

const PLUGIN_AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const PLUGIN_AUTH_LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const PLUGIN_AUTH_LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const FORCE_EXIT_CANCEL_WAIT: Duration = Duration::from_secs(2);
const FORCE_EXIT_TERMINATE_SETTLE: Duration = Duration::from_millis(500);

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadRequest {
    pub plugin_id: String,
    pub file_path: String,
    #[serde(default)]
    pub fields: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStarted {
    pub job_id: String,
    pub plugin_id: String,
    pub file_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadProgressPayload {
    pub job_id: String,
    pub plugin_id: String,
    pub percent: f32,
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub stage: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadFinishedPayload {
    pub job_id: String,
    pub plugin_id: String,
    pub success: bool,
    pub cancelled: bool,
    pub url: Option<String>,
    pub error_code: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginQrPayload {
    pub session_id: String,
    pub plugin_id: String,
    pub event_type: String,
    pub qr_content: Option<String>,
    pub status: Option<String>,
    pub hint: Option<String>,
    pub expires_in_sec: Option<u32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAuthResultPayload {
    pub plugin_id: String,
    pub logged_in: bool,
    pub account_name: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseConfirmNeededPayload {
    pub active_count: usize,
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

#[derive(Debug, Default)]
pub struct UploadJobRegistry {
    tokens: Mutex<HashMap<String, CancellationToken>>,
}

impl UploadJobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, job_id: String) -> CancellationToken {
        let token = CancellationToken::new();
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(job_id, token.clone());
        token
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        let guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = guard.get(job_id) {
            token.cancel();
            return true;
        }
        false
    }

    pub fn remove(&self, job_id: &str) -> Option<CancellationToken> {
        let mut guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(job_id)
    }

    pub fn active_count(&self) -> usize {
        let guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        guard.len()
    }

    pub fn cancel_all(&self) -> usize {
        let guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        for token in guard.values() {
            token.cancel();
        }
        guard.len()
    }

    pub fn contains(&self, job_id: &str) -> bool {
        let guard = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        guard.contains_key(job_id)
    }
}

#[derive(Debug, Default)]
pub struct AuthSessionRegistry {
    sessions: Mutex<HashMap<String, (String, CancellationToken)>>,
}

impl AuthSessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new login cancellation token for `plugin_id`, cancelling any superseded
    /// in-flight login session for the same plugin.
    pub fn register(&self, plugin_id: String, session_id: String) -> CancellationToken {
        let token = CancellationToken::new();
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, prev_token)) = guard.insert(plugin_id, (session_id, token.clone())) {
            prev_token.cancel();
        }
        token
    }

    pub fn cancel(&self, plugin_id: &str) -> bool {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, token)) = guard.get(plugin_id) {
            token.cancel();
            return true;
        }
        false
    }

    pub fn remove_if_matches(&self, plugin_id: &str, session_id: &str) -> bool {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .get(plugin_id)
            .is_some_and(|(stored_id, _)| stored_id == session_id)
        {
            guard.remove(plugin_id);
            return true;
        }
        false
    }

    pub fn active_count(&self) -> usize {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.len()
    }

    pub fn cancel_all(&self) -> usize {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        for (_, token) in guard.values() {
            token.cancel();
        }
        guard.len()
    }
}

struct UploadJobGuard {
    registry: Arc<UploadJobRegistry>,
    job_id: String,
}

impl Drop for UploadJobGuard {
    fn drop(&mut self) {
        self.registry.remove(&self.job_id);
    }
}

struct AuthSessionGuard {
    registry: Arc<AuthSessionRegistry>,
    plugin_id: String,
    session_id: String,
}

impl Drop for AuthSessionGuard {
    fn drop(&mut self) {
        self.registry
            .remove_if_matches(&self.plugin_id, &self.session_id);
    }
}

pub struct AppState {
    pub app_root: PathBuf,
    pub loaded: Mutex<LoadedConfig>,
    pub obs_state: Mutex<ObsConnectionState>,
    pub recorder_tx: mpsc::Sender<RecorderCmd>,
    pub export_jobs: Arc<ExportJobRegistry>,
    pub plugin_host: Arc<PluginHost>,
    pub upload_jobs: Arc<UploadJobRegistry>,
    pub auth_sessions: Arc<AuthSessionRegistry>,
    pub force_exiting: Arc<AtomicBool>,
    pub registered_hotkey: Mutex<Option<String>>,
}

impl AppState {
    pub fn new(
        app_root: PathBuf,
        loaded: LoadedConfig,
        recorder_tx: mpsc::Sender<RecorderCmd>,
    ) -> Self {
        let secrets = Arc::new(SecretDirManager::new(
            std::env::temp_dir(),
            loaded.paths.plugins_dir.clone(),
        ));
        let ffmpeg_bin = Some(ffmpeg::resolve_ffmpeg_binary(&app_root));
        let plugin_host = Arc::new(PluginHost::new(secrets, ffmpeg_bin));
        Self {
            app_root,
            loaded: Mutex::new(loaded),
            obs_state: Mutex::new(ObsConnectionState::Disconnected),
            recorder_tx,
            export_jobs: Arc::new(ExportJobRegistry::new()),
            plugin_host,
            upload_jobs: Arc::new(UploadJobRegistry::new()),
            auth_sessions: Arc::new(AuthSessionRegistry::new()),
            force_exiting: Arc::new(AtomicBool::new(false)),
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
        "plugins" => Ok(OpenTarget::OpenDir(paths.plugins_dir.clone())),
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
                &paths.plugins_dir,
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

/// Ensures a target directory exists before opening it in the system file explorer.
pub fn prepare_open_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|err| format!("Failed to prepare directory '{}': {err}", dir.display()))
}

/// Returns `true` when window close should be intercepted to prompt the user about active uploads.
pub fn should_intercept_close(active_uploads: usize, force_exiting: bool) -> bool {
    active_uploads > 0 && !force_exiting
}

/// Immediately wipes persisted `<plugins_dir>/*/data/secrets` directories when
/// `ephemeral_auth_on_exit` transitions from `false` to `true` mid-session.
pub fn maybe_wipe_secrets_on_ephemeral_transition(
    previous_ephemeral: bool,
    next_ephemeral: bool,
    plugins_dir: &Path,
) -> bool {
    if !previous_ephemeral && next_ephemeral {
        info!("ephemeral_auth_on_exit enabled mid-session; wiping persisted plugin secrets");
        SecretDirManager::wipe_persisted_secrets(plugins_dir);
        return true;
    }
    false
}

/// Derives an [`ExportMetaRecord`] for a completed export.
///
/// When all segments belong to a single match folder and its `events.json` manifest is readable,
/// populates `map_name`, `kills`, and `rank` from that match. For cross-match montages (or when
/// the manifest cannot be read), leaves match-specific fields `None` while preserving `req.label`.
pub fn derive_export_meta(
    clips_dir: &Path,
    req: &ExportRequest,
    output_path: &Path,
    created_at_ms: i64,
) -> ExportMetaRecord {
    let file_name = output_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();

    let single_match_folder = req.segments.first().and_then(|first| {
        let folder = first.match_folder.as_str();
        if req.segments.iter().all(|seg| seg.match_folder == folder) {
            Some(folder)
        } else {
            None
        }
    });

    if let Some(match_folder) = single_match_folder {
        if library::validate_safe_folder_name(match_folder).is_ok() {
            let manifest_path = clips_dir.join(match_folder).join("events.json");
            if let Ok(bytes) = fs::read(&manifest_path) {
                if let Ok(manifest) = serde_json::from_slice::<MatchManifest>(&bytes) {
                    let map_name = {
                        let trimmed = manifest.map_name.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        }
                    };
                    let label = if req.label.trim().is_empty() {
                        map_name.clone().unwrap_or_default()
                    } else {
                        req.label.clone()
                    };
                    return ExportMetaRecord {
                        file_name,
                        map_name,
                        kills: Some(manifest.kills),
                        rank: manifest.rank,
                        label,
                        created_at_ms,
                    };
                }
            }
        }
    }

    ExportMetaRecord {
        file_name,
        map_name: None,
        kills: None,
        rank: None,
        label: req.label.clone(),
        created_at_ms,
    }
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                if !rest.starts_with("UNC\\") {
                    return rest.to_string();
                }
            }
        }
    }
    path.to_string_lossy().into_owned()
}

/// Validates and canonicalizes a file path for upload, ensuring it exists, is a regular file,
/// contains no path traversal (`..`) or NUL bytes, and resides within PUBGAutoRec managed dirs.
pub fn resolve_upload_file(raw_path: &str, paths: &ResolvedPaths) -> Result<(PathBuf, u64), String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("待上传文件路径不能为空".to_string());
    }
    if trimmed.contains('\0') {
        return Err("待上传文件路径包含非法空字符".to_string());
    }

    let normalized_slashes = trimmed.replace('\\', "/");
    for candidate_raw in [Path::new(trimmed), Path::new(&normalized_slashes)] {
        if candidate_raw
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err("待上传文件路径禁止包含上级目录遍历 ('..')".to_string());
        }
    }

    let raw_p = Path::new(trimmed);
    let candidate = if raw_p.is_relative() {
        paths.app_root.join(raw_p)
    } else {
        raw_p.to_path_buf()
    };

    let canonical = fs::canonicalize(&candidate)
        .map_err(|err| format!("待上传文件不存在或无法访问: {err}"))?;

    let meta =
        fs::metadata(&canonical).map_err(|err| format!("无法读取待上传文件信息: {err}"))?;
    if !meta.is_file() {
        return Err("待上传目标必须是有效文件".to_string());
    }

    let allowed_roots: Vec<PathBuf> = [
        &paths.export_dir,
        &paths.clips_dir,
        &paths.cache_dir,
        &paths.app_root,
    ]
    .into_iter()
    .filter_map(|root| fs::canonicalize(root).ok())
    .collect();

    if !allowed_roots.iter().any(|root| canonical.starts_with(root)) {
        return Err("待上传文件不在 PUBGAutoRec 托管目录内，已拒绝上传".to_string());
    }

    Ok((canonical, meta.len()))
}

fn find_plugin_by_id(plugins_dir: &Path, plugin_id: &str) -> Result<DiscoveredPlugin, String> {
    plugins::validate_plugin_id(plugin_id).map_err(|e| e.to_string())?;
    let discovered = plugins::discover_plugins(plugins_dir);
    discovered
        .plugins
        .into_iter()
        .find(|p| p.manifest.id == plugin_id)
        .ok_or_else(|| {
            format!("未找到插件 '{plugin_id}'（请检查 ./plugins 目录或刷新插件列表）")
        })
}

fn build_upload_finished_payload(
    job_id: String,
    plugin_id: String,
    result: Result<PluginEvent, AppError>,
    was_cancelled: bool,
    last_error: Option<(String, String)>,
) -> UploadFinishedPayload {
    match result {
        Ok(PluginEvent::Done { url, message }) => UploadFinishedPayload {
            job_id,
            plugin_id,
            success: true,
            cancelled: false,
            url,
            error_code: None,
            message,
        },
        Ok(other) => UploadFinishedPayload {
            job_id,
            plugin_id,
            success: false,
            cancelled: false,
            url: None,
            error_code: Some("unknown".to_string()),
            message: Some(format!("插件返回了非预期结果: {other:?}")),
        },
        Err(AppError::Cancelled) => UploadFinishedPayload {
            job_id,
            plugin_id,
            success: false,
            cancelled: true,
            url: None,
            error_code: Some("cancelled".to_string()),
            message: Some("已取消上传".to_string()),
        },
        Err(err) => {
            if was_cancelled {
                UploadFinishedPayload {
                    job_id,
                    plugin_id,
                    success: false,
                    cancelled: true,
                    url: None,
                    error_code: Some("cancelled".to_string()),
                    message: Some("已取消上传".to_string()),
                }
            } else if let Some((code, message)) = last_error {
                let cancelled = code.eq_ignore_ascii_case("cancelled");
                UploadFinishedPayload {
                    job_id,
                    plugin_id,
                    success: false,
                    cancelled,
                    url: None,
                    error_code: Some(code),
                    message: Some(message),
                }
            } else {
                UploadFinishedPayload {
                    job_id,
                    plugin_id,
                    success: false,
                    cancelled: false,
                    url: None,
                    error_code: Some("unknown".to_string()),
                    message: Some(err.to_string()),
                }
            }
        }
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
    let previous_loaded = state.snapshot_loaded()?;
    let previous_hotkey = previous_loaded.config.manual_hotkey.trim().to_string();
    let previous_ephemeral = previous_loaded.config.plugins.ephemeral_auth_on_exit;
    let registered_hotkey = state
        .registered_hotkey
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    let shortcut_plugin_active = app.try_state::<GlobalShortcut<tauri::Wry>>().is_some();

    let (paths, mut warnings) =
        config::resolve_paths(&state.app_root, &mut config).map_err(|e| e.to_string())?;
    config::save_config(&state.app_root, &config).map_err(|e| e.to_string())?;

    if previous_ephemeral != config.plugins.ephemeral_auth_on_exit {
        state.auth_sessions.cancel_all();
    }
    maybe_wipe_secrets_on_ephemeral_transition(
        previous_ephemeral,
        config.plugins.ephemeral_auth_on_exit,
        &paths.plugins_dir,
    );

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

    let export_created_ms = current_utc_ms();
    let output_path =
        library::next_unique_export_path(&loaded.paths.export_dir, &req.label, export_created_ms);
    let output_path_str = output_path.to_string_lossy().into_owned();
    let mut export_meta = derive_export_meta(
        &loaded.paths.clips_dir,
        &req,
        &output_path,
        export_created_ms,
    );
    let job_id = Uuid::new_v4().to_string();

    let cancel_token = state.export_jobs.register(job_id.clone());
    let export_jobs = Arc::clone(&state.export_jobs);
    let app_for_task = app.clone();
    let job_id_for_task = job_id.clone();
    let export_dir_for_task = loaded.paths.export_dir.clone();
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
            Ok(()) => {
                export_meta.created_at_ms = current_utc_ms();
                if let Err(err) = library::record_export_meta(&export_dir_for_task, export_meta) {
                    warn!(
                        "Failed to record export metadata for '{}': {err}",
                        output_str_for_task
                    );
                }
                ExportFinishedPayload {
                    job_id: job_id_for_task,
                    output_path: Some(output_str_for_task),
                    success: true,
                    cancelled: false,
                    error: None,
                }
            }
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
            prepare_open_dir(&dir)?;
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

#[tauri::command]
pub fn list_plugins(state: State<'_, AppState>) -> Result<PluginDiscoveryResult, String> {
    let plugins_dir = state.snapshot_loaded()?.paths.plugins_dir;
    Ok(plugins::discover_plugins(&plugins_dir))
}

#[tauri::command]
pub async fn plugin_auth_status(
    state: State<'_, AppState>,
    plugin_id: String,
) -> Result<PluginAuthResultPayload, String> {
    let loaded = state.snapshot_loaded()?;
    let plugin = find_plugin_by_id(&loaded.paths.plugins_dir, &plugin_id)?;
    let ephemeral = loaded.config.plugins.ephemeral_auth_on_exit;
    let last_error: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let last_error_cb = Arc::clone(&last_error);

    let result = state
        .plugin_host
        .run_action(
            &plugin,
            PluginRequest::AuthStatus,
            ephemeral,
            Some(PLUGIN_AUTH_STATUS_TIMEOUT),
            CancellationToken::new(),
            move |evt| {
                if let PluginEvent::Error { code, message } = evt {
                    if let Ok(mut guard) = last_error_cb.lock() {
                        *guard = Some((code, message));
                    }
                }
            },
        )
        .await;

    match result {
        Ok(PluginEvent::AuthResult {
            logged_in,
            account_name,
            message,
        }) => Ok(PluginAuthResultPayload {
            plugin_id: plugin.manifest.id,
            logged_in,
            account_name,
            message,
        }),
        Ok(other) => Err(format!(
            "插件 '{}' 返回了非预期的登录状态响应: {other:?}",
            plugin.manifest.id
        )),
        Err(err) => {
            if let Some((_, msg)) = last_error.lock().ok().and_then(|mut g| g.take()) {
                Err(msg)
            } else {
                Err(err.to_string())
            }
        }
    }
}

#[tauri::command]
pub async fn plugin_auth_login(
    app: AppHandle,
    state: State<'_, AppState>,
    plugin_id: String,
    auth_fields: serde_json::Value,
) -> Result<PluginAuthResultPayload, String> {
    if state.force_exiting.load(Ordering::SeqCst) {
        return Err("应用正在退出，无法发起插件登录".to_string());
    }

    let loaded = state.snapshot_loaded()?;
    let plugin = find_plugin_by_id(&loaded.paths.plugins_dir, &plugin_id)?;
    let canonical_plugin_id = plugin.manifest.id.clone();
    let ephemeral = loaded.config.plugins.ephemeral_auth_on_exit;
    let normalized_fields = if auth_fields.is_null() {
        serde_json::json!({})
    } else {
        auth_fields
    };

    let session_id = Uuid::new_v4().to_string();
    let cancel_token = try_register_auth_session(
        &state.auth_sessions,
        &state.force_exiting,
        canonical_plugin_id.clone(),
        session_id.clone(),
    )?;
    let _auth_guard = AuthSessionGuard {
        registry: Arc::clone(&state.auth_sessions),
        plugin_id: canonical_plugin_id.clone(),
        session_id: session_id.clone(),
    };

    let app_for_cb = app.clone();
    let plugin_id_for_cb = canonical_plugin_id.clone();
    let session_id_for_cb = session_id.clone();
    let last_error: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let last_error_cb = Arc::clone(&last_error);

    let result = state
        .plugin_host
        .run_action(
            &plugin,
            PluginRequest::AuthLogin {
                auth_fields: normalized_fields,
            },
            ephemeral,
            Some(PLUGIN_AUTH_LOGIN_TIMEOUT),
            cancel_token.clone(),
            move |evt| match evt {
                PluginEvent::Qr {
                    qr_content,
                    hint,
                    expires_in_sec,
                } => {
                    let payload = PluginQrPayload {
                        session_id: session_id_for_cb.clone(),
                        plugin_id: plugin_id_for_cb.clone(),
                        event_type: "qr".to_string(),
                        qr_content: Some(qr_content),
                        status: Some("waiting".to_string()),
                        hint,
                        expires_in_sec,
                        message: None,
                    };
                    let _ = app_for_cb.emit(EVENT_PLUGIN_QR, &payload);
                }
                PluginEvent::QrStatus { status, message } => {
                    let payload = PluginQrPayload {
                        session_id: session_id_for_cb.clone(),
                        plugin_id: plugin_id_for_cb.clone(),
                        event_type: "qr_status".to_string(),
                        qr_content: None,
                        status: Some(status),
                        hint: None,
                        expires_in_sec: None,
                        message,
                    };
                    let _ = app_for_cb.emit(EVENT_PLUGIN_QR, &payload);
                }
                PluginEvent::Error { code, message } => {
                    if let Ok(mut guard) = last_error_cb.lock() {
                        *guard = Some((code, message));
                    }
                }
                _ => {}
            },
        )
        .await;

    match result {
        Ok(PluginEvent::AuthResult {
            logged_in,
            account_name,
            message,
        }) => Ok(PluginAuthResultPayload {
            plugin_id: canonical_plugin_id,
            logged_in,
            account_name,
            message,
        }),
        Ok(other) => Err(format!(
            "插件 '{canonical_plugin_id}' 返回了非预期的登录结果: {other:?}"
        )),
        Err(AppError::Cancelled) => Ok(PluginAuthResultPayload {
            plugin_id: canonical_plugin_id,
            logged_in: false,
            account_name: None,
            message: Some("已取消登录".to_string()),
        }),
        Err(err) => {
            if cancel_token.is_cancelled() {
                Ok(PluginAuthResultPayload {
                    plugin_id: canonical_plugin_id,
                    logged_in: false,
                    account_name: None,
                    message: Some("已取消登录".to_string()),
                })
            } else if let Some((_, msg)) = last_error.lock().ok().and_then(|mut g| g.take()) {
                Err(msg)
            } else {
                Err(err.to_string())
            }
        }
    }
}

#[tauri::command]
pub fn cancel_plugin_auth(state: State<'_, AppState>, plugin_id: String) -> Result<(), String> {
    if plugin_id.trim().is_empty() {
        return Err("Invalid plugin_id".to_string());
    }
    if !state.auth_sessions.cancel(&plugin_id) {
        debug!("cancel_plugin_auth called with no active auth session for '{plugin_id}'");
    }
    Ok(())
}

#[tauri::command]
pub async fn plugin_auth_logout(
    state: State<'_, AppState>,
    plugin_id: String,
) -> Result<PluginAuthResultPayload, String> {
    let loaded = state.snapshot_loaded()?;
    let plugin = find_plugin_by_id(&loaded.paths.plugins_dir, &plugin_id)?;
    let canonical_plugin_id = plugin.manifest.id.clone();

    // Cancel any in-flight login session for the same plugin so logout is not blocked on its lock.
    state.auth_sessions.cancel(&canonical_plugin_id);

    let ephemeral = loaded.config.plugins.ephemeral_auth_on_exit;
    let last_error: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let last_error_cb = Arc::clone(&last_error);

    let result = state
        .plugin_host
        .run_action(
            &plugin,
            PluginRequest::AuthLogout,
            ephemeral,
            Some(PLUGIN_AUTH_LOGOUT_TIMEOUT),
            CancellationToken::new(),
            move |evt| {
                if let PluginEvent::Error { code, message } = evt {
                    if let Ok(mut guard) = last_error_cb.lock() {
                        *guard = Some((code, message));
                    }
                }
            },
        )
        .await;

    match result {
        Ok(PluginEvent::AuthResult {
            logged_in,
            account_name,
            message,
        }) => Ok(PluginAuthResultPayload {
            plugin_id: canonical_plugin_id,
            logged_in,
            account_name,
            message,
        }),
        Ok(other) => Err(format!(
            "插件 '{canonical_plugin_id}' 返回了非预期的登出响应: {other:?}"
        )),
        Err(err) => {
            if let Some((_, msg)) = last_error.lock().ok().and_then(|mut g| g.take()) {
                Err(msg)
            } else {
                Err(err.to_string())
            }
        }
    }
}

#[tauri::command]
pub async fn start_upload(
    app: AppHandle,
    state: State<'_, AppState>,
    req: UploadRequest,
) -> Result<UploadStarted, String> {
    if state.force_exiting.load(Ordering::SeqCst) {
        return Err("应用正在退出，无法启动新的上传任务".to_string());
    }

    let loaded = state.snapshot_loaded()?;
    let plugin = find_plugin_by_id(&loaded.paths.plugins_dir, &req.plugin_id)?;
    let canonical_plugin_id = plugin.manifest.id.clone();

    let (canonical_file, file_size) = resolve_upload_file(&req.file_path, &loaded.paths)?;
    let file_path_for_plugin = strip_windows_verbatim_prefix(&canonical_file);

    let match_meta = library::find_export_meta(&loaded.paths.export_dir, &file_path_for_plugin)
        .map(|rec| MatchMetaPayload {
            map_name: rec.map_name,
            kills: rec.kills,
            rank: rec.rank,
            label: if rec.label.trim().is_empty() {
                None
            } else {
                Some(rec.label)
            },
        });

    let normalized_fields = if req.fields.is_null() {
        serde_json::json!({})
    } else {
        req.fields
    };

    // Remember the last used plugin in config.json (best effort; never blocks upload start).
    let cfg_to_save = if let Ok(mut guard) = state.loaded.lock() {
        if guard.config.plugins.last_plugin_id.as_deref() != Some(canonical_plugin_id.as_str()) {
            guard.config.plugins.last_plugin_id = Some(canonical_plugin_id.clone());
            Some(guard.config.clone())
        } else {
            None
        }
    } else {
        None
    };
    if let Some(updated_cfg) = cfg_to_save {
        if let Err(err) = config::save_config(&state.app_root, &updated_cfg) {
            warn!("Failed to persist last_plugin_id '{canonical_plugin_id}': {err}");
        }
    }

    let upload_request = PluginRequest::Upload {
        file_path: file_path_for_plugin.clone(),
        file_size,
        match_meta,
        fields: normalized_fields,
    };

    let job_id = Uuid::new_v4().to_string();
    let cancel_token = try_insert_upload_job(
        &state.upload_jobs,
        &state.force_exiting,
        job_id.clone(),
    )?;
    let plugin_host = Arc::clone(&state.plugin_host);
    let upload_jobs = Arc::clone(&state.upload_jobs);
    let app_for_task = app.clone();
    let job_id_for_task = job_id.clone();
    let plugin_id_for_task = canonical_plugin_id.clone();
    let ephemeral = loaded.config.plugins.ephemeral_auth_on_exit;

    tauri::async_runtime::spawn(async move {
        let job_guard = UploadJobGuard {
            registry: upload_jobs,
            job_id: job_id_for_task.clone(),
        };

        let app_for_cb = app_for_task.clone();
        let job_id_for_cb = job_id_for_task.clone();
        let plugin_id_for_cb = plugin_id_for_task.clone();
        let last_error: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let last_error_cb = Arc::clone(&last_error);

        let result = plugin_host
            .run_action(
                &plugin,
                upload_request,
                ephemeral,
                None,
                cancel_token.clone(),
                move |evt| match evt {
                    PluginEvent::Progress {
                        percent,
                        uploaded_bytes,
                        total_bytes,
                        speed_bps,
                        stage,
                        message,
                    } => {
                        let payload = UploadProgressPayload {
                            job_id: job_id_for_cb.clone(),
                            plugin_id: plugin_id_for_cb.clone(),
                            percent,
                            uploaded_bytes,
                            total_bytes,
                            speed_bps,
                            stage,
                            message,
                        };
                        let _ = app_for_cb.emit(EVENT_UPLOAD_PROGRESS, &payload);
                    }
                    PluginEvent::Error { code, message } => {
                        if let Ok(mut guard) = last_error_cb.lock() {
                            *guard = Some((code, message));
                        }
                    }
                    _ => {}
                },
            )
            .await;

        drop(job_guard);

        let captured_error = last_error.lock().ok().and_then(|mut g| g.take());
        let finished = build_upload_finished_payload(
            job_id_for_task,
            plugin_id_for_task,
            result,
            cancel_token.is_cancelled(),
            captured_error,
        );
        let _ = app_for_task.emit(EVENT_UPLOAD_FINISHED, &finished);
    });

    Ok(UploadStarted {
        job_id,
        plugin_id: canonical_plugin_id,
        file_path: file_path_for_plugin,
    })
}

#[tauri::command]
pub fn cancel_upload(state: State<'_, AppState>, job_id: String) -> Result<(), String> {
    if job_id.trim().is_empty() {
        return Err("Invalid upload job_id".to_string());
    }
    if !state.upload_jobs.cancel(&job_id) {
        debug!("cancel_upload called for inactive or completed upload job '{job_id}'");
    }
    Ok(())
}

#[tauri::command]
pub fn get_export_meta(
    state: State<'_, AppState>,
    file_path: String,
) -> Result<Option<ExportMetaRecord>, String> {
    let export_dir = state.snapshot_loaded()?.paths.export_dir;
    Ok(library::find_export_meta(&export_dir, &file_path))
}

/// Inserts an upload job token and immediately re-checks `force_exiting` so a concurrent
/// shutdown cannot miss a newly inserted job after `cancel_all()`.
pub fn try_insert_upload_job(
    upload_jobs: &UploadJobRegistry,
    force_exiting: &AtomicBool,
    job_id: String,
) -> Result<CancellationToken, String> {
    let token = upload_jobs.insert(job_id.clone());
    if force_exiting.load(Ordering::SeqCst) {
        token.cancel();
        upload_jobs.remove(&job_id);
        return Err("应用正在退出，无法启动新的上传任务".to_string());
    }
    Ok(token)
}

/// Registers an auth session token and immediately re-checks `force_exiting` so a concurrent
/// shutdown cannot miss a newly registered login session after `cancel_all()`.
pub fn try_register_auth_session(
    auth_sessions: &AuthSessionRegistry,
    force_exiting: &AtomicBool,
    plugin_id: String,
    session_id: String,
) -> Result<CancellationToken, String> {
    let token = auth_sessions.register(plugin_id.clone(), session_id.clone());
    if force_exiting.load(Ordering::SeqCst) {
        token.cancel();
        auth_sessions.remove_if_matches(&plugin_id, &session_id);
        return Err("应用正在退出，无法发起插件登录".to_string());
    }
    Ok(token)
}

/// Synchronously cancels all tracked upload/auth tokens, terminates any live plugin
/// subprocess trees (including Windows Job Objects), and deletes this run's ephemeral
/// `%TEMP%/PUBGAutoRec-session-*` directory.
///
/// Returns `(cancelled_uploads, cancelled_auth, terminated_procs)`.
pub fn shutdown_plugins_and_cleanup_secrets(
    upload_jobs: &UploadJobRegistry,
    auth_sessions: &AuthSessionRegistry,
    plugin_host: &PluginHost,
) -> (usize, usize, usize) {
    let cancelled_uploads = upload_jobs.cancel_all();
    let cancelled_auth = auth_sessions.cancel_all();
    let terminated_procs = plugin_host.terminate_all_active();
    if cancelled_uploads > 0 || cancelled_auth > 0 || terminated_procs > 0 {
        info!(
            "App exit: cancelled {cancelled_uploads} upload(s), {cancelled_auth} auth session(s), terminated {terminated_procs} active plugin process(es)"
        );
    }
    if let Err(err) = plugin_host.secrets().cleanup_ephemeral_session() {
        warn!("Failed to clean up ephemeral plugin session dir on exit: {err}");
    }
    (cancelled_uploads, cancelled_auth, terminated_procs)
}

/// Waits up to `graceful_wait` for cancelled upload/auth tasks and plugin processes to exit
/// cleanly. If any remain active after `graceful_wait`, force-terminates all active plugin
/// subprocess trees via [`PluginHost::terminate_all_active`] and waits up to `settle_wait`
/// for process teardown before synchronously wiping the ephemeral secret directory.
///
/// Returns the number of stubborn plugin processes force-terminated.
pub async fn wait_and_terminate_before_exit(
    upload_jobs: &UploadJobRegistry,
    auth_sessions: &AuthSessionRegistry,
    plugin_host: &PluginHost,
    graceful_wait: Duration,
    settle_wait: Duration,
) -> usize {
    let has_active = || {
        upload_jobs.active_count() > 0
            || auth_sessions.active_count() > 0
            || plugin_host.active_process_count() > 0
    };

    let graceful_deadline = tokio::time::Instant::now() + graceful_wait;
    while has_active() && tokio::time::Instant::now() < graceful_deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut terminated = 0;
    if has_active() {
        terminated = plugin_host.terminate_all_active();
        if terminated > 0 {
            info!(
                "Force exit: terminated {terminated} remaining active plugin process(es); waiting for settle"
            );
        }
        let settle_deadline = tokio::time::Instant::now() + settle_wait;
        while has_active() && tokio::time::Instant::now() < settle_deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // Final sweep in case a process spawned right before termination completed.
        terminated += plugin_host.terminate_all_active();
    }

    if let Err(err) = plugin_host.secrets().cleanup_ephemeral_session() {
        warn!("Failed to clean up ephemeral plugin session dir before exit: {err}");
    }
    terminated
}

#[tauri::command]
pub async fn confirm_exit_cancel_uploads(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state.force_exiting.store(true, Ordering::SeqCst);
    let cancelled_uploads = state.upload_jobs.cancel_all();
    let cancelled_auth = state.auth_sessions.cancel_all();
    info!(
        "Force exit confirmed: cancelling {cancelled_uploads} active upload(s) and {cancelled_auth} auth session(s)"
    );

    let upload_jobs = Arc::clone(&state.upload_jobs);
    let auth_sessions = Arc::clone(&state.auth_sessions);
    let plugin_host = Arc::clone(&state.plugin_host);
    let app_for_exit = app.clone();

    tauri::async_runtime::spawn(async move {
        wait_and_terminate_before_exit(
            &upload_jobs,
            &auth_sessions,
            &plugin_host,
            FORCE_EXIT_CANCEL_WAIT,
            FORCE_EXIT_TERMINATE_SETTLE,
        )
        .await;
        app_for_exit.exit(0);
    });

    Ok(())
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
        let plugins_dir = root.join("plugins");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&clips_dir).unwrap();
        fs::create_dir_all(&export_dir).unwrap();

        ResolvedPaths {
            app_root: root.to_path_buf(),
            cache_dir,
            clips_dir,
            export_dir,
            plugins_dir,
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
                plugins_dir: root.join("plugins"),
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
        assert_eq!(bs_val["app_display_version"], "alpha0.2");
        assert_eq!(bs_val["app_semver"], "0.2.0-alpha.2");
        assert_eq!(bs_val["config"]["plugins"]["ephemeral_auth_on_exit"], false);
        assert!(bs_val["config"]["plugins"]["last_plugin_id"].is_null());
        assert_eq!(
            bs_val["paths"]["plugins_dir"],
            root.join("plugins").to_string_lossy().as_ref()
        );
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

        let up_req = UploadRequest {
            plugin_id: "pan115".to_string(),
            file_path: "/exports/clip.mp4".to_string(),
            fields: serde_json::json!({ "target_cid": "0" }),
        };
        let up_req_back: UploadRequest =
            serde_json::from_str(&serde_json::to_string(&up_req).unwrap()).unwrap();
        assert_eq!(up_req_back, up_req);

        let up_started = UploadStarted {
            job_id: "up-1".to_string(),
            plugin_id: "pan115".to_string(),
            file_path: "/exports/clip.mp4".to_string(),
        };
        let up_started_val = serde_json::to_value(&up_started).unwrap();
        assert_eq!(up_started_val["job_id"], "up-1");
        assert_eq!(up_started_val["plugin_id"], "pan115");
        assert_eq!(up_started_val["file_path"], "/exports/clip.mp4");

        let up_prog = UploadProgressPayload {
            job_id: "up-1".to_string(),
            plugin_id: "pan115".to_string(),
            percent: 55.5,
            uploaded_bytes: 555,
            total_bytes: 1000,
            speed_bps: 12345,
            stage: "uploading".to_string(),
            message: Some("分片 2/4".to_string()),
        };
        let up_prog_val = serde_json::to_value(&up_prog).unwrap();
        assert_eq!(up_prog_val["job_id"], "up-1");
        assert_eq!(up_prog_val["plugin_id"], "pan115");
        assert_eq!(up_prog_val["percent"], 55.5);
        assert_eq!(up_prog_val["uploaded_bytes"], 555);
        assert_eq!(up_prog_val["total_bytes"], 1000);
        assert_eq!(up_prog_val["speed_bps"], 12345);
        assert_eq!(up_prog_val["stage"], "uploading");
        assert_eq!(up_prog_val["message"], "分片 2/4");

        let up_fin = UploadFinishedPayload {
            job_id: "up-1".to_string(),
            plugin_id: "bilibili".to_string(),
            success: false,
            cancelled: false,
            url: None,
            error_code: Some("risk_control".to_string()),
            message: Some("触发风控".to_string()),
        };
        let up_fin_val = serde_json::to_value(&up_fin).unwrap();
        assert_eq!(up_fin_val["success"], false);
        assert_eq!(up_fin_val["cancelled"], false);
        assert!(up_fin_val["url"].is_null());
        assert_eq!(up_fin_val["error_code"], "risk_control");
        assert_eq!(up_fin_val["message"], "触发风控");

        let qr_evt = PluginQrPayload {
            session_id: "sess-1".to_string(),
            plugin_id: "pan115".to_string(),
            event_type: "qr".to_string(),
            qr_content: Some("https://115.com/qr".to_string()),
            status: Some("waiting".to_string()),
            hint: Some("请扫码".to_string()),
            expires_in_sec: Some(120),
            message: None,
        };
        let qr_val = serde_json::to_value(&qr_evt).unwrap();
        assert_eq!(qr_val["session_id"], "sess-1");
        assert_eq!(qr_val["plugin_id"], "pan115");
        assert_eq!(qr_val["event_type"], "qr");
        assert_eq!(qr_val["qr_content"], "https://115.com/qr");
        assert_eq!(qr_val["status"], "waiting");
        assert_eq!(qr_val["hint"], "请扫码");
        assert_eq!(qr_val["expires_in_sec"], 120);
        assert!(qr_val["message"].is_null());

        let auth_res = PluginAuthResultPayload {
            plugin_id: "webdav".to_string(),
            logged_in: true,
            account_name: Some("user@dav".to_string()),
            message: Some("已连接".to_string()),
        };
        let auth_val = serde_json::to_value(&auth_res).unwrap();
        assert_eq!(auth_val["plugin_id"], "webdav");
        assert_eq!(auth_val["logged_in"], true);
        assert_eq!(auth_val["account_name"], "user@dav");
        assert_eq!(auth_val["message"], "已连接");

        let close_evt = CloseConfirmNeededPayload { active_count: 2 };
        let close_val = serde_json::to_value(&close_evt).unwrap();
        assert_eq!(close_val["active_count"], 2);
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
    fn upload_job_registry_tracks_active_count_and_cancel_all() {
        let registry = UploadJobRegistry::new();
        assert_eq!(registry.active_count(), 0);
        assert_eq!(registry.cancel_all(), 0);

        let token_a = registry.insert("up-a".to_string());
        let token_b = registry.insert("up-b".to_string());
        let token_c = registry.insert("up-c".to_string());
        assert_eq!(registry.active_count(), 3);
        assert!(registry.contains("up-a"));
        assert!(!token_a.is_cancelled());
        assert!(!token_b.is_cancelled());
        assert!(!token_c.is_cancelled());

        // Single job cancellation affects only that token
        assert!(registry.cancel("up-a"));
        assert!(token_a.is_cancelled());
        assert!(!token_b.is_cancelled());
        assert!(!registry.cancel("up-missing"));

        // Removing completed/cancelled job decrements active_count
        assert!(registry.remove("up-a").is_some());
        assert_eq!(registry.active_count(), 2);
        assert!(!registry.contains("up-a"));

        // cancel_all cancels all remaining jobs and leaves removal to task exit cleanup
        assert_eq!(registry.cancel_all(), 2);
        assert!(token_b.is_cancelled());
        assert!(token_c.is_cancelled());
        assert_eq!(registry.active_count(), 2);

        assert!(registry.remove("up-b").is_some());
        assert!(registry.remove("up-c").is_some());
        assert_eq!(registry.active_count(), 0);
        assert_eq!(registry.cancel_all(), 0);
    }

    #[test]
    fn auth_session_registry_supersedes_and_matches_session_ids() {
        let registry = AuthSessionRegistry::new();
        assert_eq!(registry.active_count(), 0);

        let first = registry.register("pan115".to_string(), "sess-1".to_string());
        assert_eq!(registry.active_count(), 1);
        assert!(!first.is_cancelled());

        // Registering a new session for the same plugin cancels the superseded one
        let second = registry.register("pan115".to_string(), "sess-2".to_string());
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
        assert_eq!(registry.active_count(), 1);

        // Old session completing must NOT remove the newer session
        assert!(!registry.remove_if_matches("pan115", "sess-1"));
        assert_eq!(registry.active_count(), 1);

        let bili = registry.register("bilibili".to_string(), "sess-b".to_string());
        assert_eq!(registry.active_count(), 2);

        assert_eq!(registry.cancel_all(), 2);
        assert!(second.is_cancelled());
        assert!(bili.is_cancelled());

        assert!(registry.remove_if_matches("pan115", "sess-2"));
        assert!(registry.remove_if_matches("bilibili", "sess-b"));
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn derive_export_meta_single_match_vs_montage() {
        let tmp = TempDirGuard::new("pubg_export_meta");
        let clips_dir = tmp.path().join("clips");
        let match_a = "2026-12-28_20-15-30_Erangel_4K_#3";
        let match_b = "2026-12-28_21-00-00_Taego_2K_#10";
        fs::create_dir_all(clips_dir.join(match_a)).unwrap();
        fs::create_dir_all(clips_dir.join(match_b)).unwrap();

        let manifest_a = MatchManifest {
            schema_version: 1,
            match_id: "match-a".to_string(),
            folder_name: match_a.to_string(),
            started_at_ms: 1_798_460_130_000,
            map_raw: "Baltic_Main".to_string(),
            map_name: "Erangel".to_string(),
            mode: "squad".to_string(),
            player_name: "PlayerOne".to_string(),
            kills: 4,
            rank: Some(3),
            match_duration_sec: 1620.0,
            clips: vec![],
        };
        library::write_match_manifest(&clips_dir.join(match_a), &manifest_a).unwrap();

        let manifest_b = MatchManifest {
            schema_version: 1,
            match_id: "match-b".to_string(),
            folder_name: match_b.to_string(),
            started_at_ms: 1_798_462_800_000,
            map_raw: "Tiger_Main".to_string(),
            map_name: "Taego".to_string(),
            mode: "squad".to_string(),
            player_name: "PlayerOne".to_string(),
            kills: 2,
            rank: Some(10),
            match_duration_sec: 950.0,
            clips: vec![],
        };
        library::write_match_manifest(&clips_dir.join(match_b), &manifest_b).unwrap();

        // Single-match export (multiple clips from the same match_folder) -> populates map/kills/rank
        let single_req = ExportRequest {
            label: "Erangel_4K".to_string(),
            segments: vec![
                ExportSegmentInput {
                    match_folder: match_a.to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 10.0,
                    trim_end_sec: 25.0,
                },
                ExportSegmentInput {
                    match_folder: match_a.to_string(),
                    clip_id: "clip_02".to_string(),
                    trim_start_sec: 5.0,
                    trim_end_sec: 18.0,
                },
            ],
        };
        let single_out = tmp
            .path()
            .join("exports")
            .join("PUBGAutoRec_2026-12-28_Erangel_4K.mp4");
        let single_meta = derive_export_meta(&clips_dir, &single_req, &single_out, 1_798_461_000_000);
        assert_eq!(single_meta.file_name, "PUBGAutoRec_2026-12-28_Erangel_4K.mp4");
        assert_eq!(single_meta.map_name.as_deref(), Some("Erangel"));
        assert_eq!(single_meta.kills, Some(4));
        assert_eq!(single_meta.rank, Some(3));
        assert_eq!(single_meta.label, "Erangel_4K");
        assert_eq!(single_meta.created_at_ms, 1_798_461_000_000);

        // Cross-match montage -> match-specific fields are None, label is preserved
        let montage_req = ExportRequest {
            label: "今晚下饭合集".to_string(),
            segments: vec![
                ExportSegmentInput {
                    match_folder: match_a.to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 10.0,
                    trim_end_sec: 25.0,
                },
                ExportSegmentInput {
                    match_folder: match_b.to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 2.0,
                    trim_end_sec: 12.0,
                },
            ],
        };
        let montage_out = tmp
            .path()
            .join("exports")
            .join("PUBGAutoRec_2026-12-28_Montage.mp4");
        let montage_meta =
            derive_export_meta(&clips_dir, &montage_req, &montage_out, 1_798_463_000_000);
        assert_eq!(montage_meta.file_name, "PUBGAutoRec_2026-12-28_Montage.mp4");
        assert_eq!(montage_meta.map_name, None);
        assert_eq!(montage_meta.kills, None);
        assert_eq!(montage_meta.rank, None);
        assert_eq!(montage_meta.label, "今晚下饭合集");
        assert_eq!(montage_meta.created_at_ms, 1_798_463_000_000);
    }

    #[test]
    fn open_folder_supports_plugins_dir() {
        let tmp = TempDirGuard::new("pubg_open_plugins");
        let paths = make_resolved_paths(tmp.path());

        // plugins_dir is not auto-created on startup
        assert!(!paths.plugins_dir.exists());

        let target = resolve_open_target("plugins", None, &paths).unwrap();
        assert_eq!(target, OpenTarget::OpenDir(paths.plugins_dir.clone()));

        if let OpenTarget::OpenDir(dir) = target {
            prepare_open_dir(&dir).unwrap();
            assert!(dir.is_dir());
        } else {
            panic!("expected OpenTarget::OpenDir for plugins");
        }
    }

    #[test]
    fn close_guard_and_ephemeral_transition_helpers_work() {
        assert!(!should_intercept_close(0, false));
        assert!(!should_intercept_close(0, true));
        assert!(should_intercept_close(1, false));
        assert!(should_intercept_close(3, false));
        assert!(!should_intercept_close(2, true));

        let tmp = TempDirGuard::new("pubg_ephemeral_wipe");
        let plugins_dir = tmp.path().join("plugins");
        let data_dir = plugins_dir.join("webdav").join("data");
        let secrets_dir = data_dir.join("secrets");
        fs::create_dir_all(&secrets_dir).unwrap();
        fs::write(data_dir.join("settings.json"), b"{\"base_url\":\"https://dav\"}").unwrap();
        fs::write(secrets_dir.join("credential.json"), b"{\"password\":\"secret\"}").unwrap();

        // No-op when staying false or already true
        assert!(!maybe_wipe_secrets_on_ephemeral_transition(false, false, &plugins_dir));
        assert!(secrets_dir.exists());
        assert!(!maybe_wipe_secrets_on_ephemeral_transition(true, true, &plugins_dir));
        assert!(secrets_dir.exists());

        // Transition false -> true wipes secrets while preserving settings.json
        assert!(maybe_wipe_secrets_on_ephemeral_transition(false, true, &plugins_dir));
        assert!(!secrets_dir.exists());
        assert!(data_dir.join("settings.json").is_file());
    }

    #[test]
    fn resolve_upload_file_validates_managed_paths_and_rejects_escape() {
        let app_tmp = TempDirGuard::new("pubg_upload_app");
        let outside_tmp = TempDirGuard::new("pubg_upload_outside");
        let paths = make_resolved_paths(app_tmp.path());

        let exported_mp4 = paths.export_dir.join("clip.mp4");
        fs::write(&exported_mp4, b"0123456789").unwrap();
        let outside_file = outside_tmp.path().join("secret.mp4");
        fs::write(&outside_file, b"outside").unwrap();

        let (resolved, size) =
            resolve_upload_file(exported_mp4.to_str().unwrap(), &paths).unwrap();
        assert_eq!(resolved, fs::canonicalize(&exported_mp4).unwrap());
        assert_eq!(size, 10);

        assert!(resolve_upload_file("", &paths).is_err());
        assert!(resolve_upload_file("bad\0.mp4", &paths).is_err());
        let traversal = format!("{}/../secret.mp4", paths.export_dir.display());
        assert!(resolve_upload_file(&traversal, &paths).is_err());
        assert!(resolve_upload_file(paths.export_dir.to_str().unwrap(), &paths).is_err());
        assert!(resolve_upload_file(outside_file.to_str().unwrap(), &paths).is_err());
    }

    #[test]
    fn build_upload_finished_payload_maps_done_cancel_and_error_codes() {
        let done = build_upload_finished_payload(
            "job-1".to_string(),
            "pan115".to_string(),
            Ok(PluginEvent::Done {
                url: Some("https://115.com/?cid=0".to_string()),
                message: Some("秒传成功".to_string()),
            }),
            false,
            None,
        );
        assert!(done.success);
        assert!(!done.cancelled);
        assert_eq!(done.url.as_deref(), Some("https://115.com/?cid=0"));
        assert_eq!(done.error_code, None);

        let cancelled = build_upload_finished_payload(
            "job-2".to_string(),
            "bilibili".to_string(),
            Err(AppError::Cancelled),
            true,
            None,
        );
        assert!(!cancelled.success);
        assert!(cancelled.cancelled);
        assert_eq!(cancelled.error_code.as_deref(), Some("cancelled"));

        let risk = build_upload_finished_payload(
            "job-3".to_string(),
            "bilibili".to_string(),
            Err(AppError::Plugin("[risk_control] 触发风控".to_string())),
            false,
            Some(("risk_control".to_string(), "触发风控".to_string())),
        );
        assert!(!risk.success);
        assert!(!risk.cancelled);
        assert_eq!(risk.error_code.as_deref(), Some("risk_control"));
        assert_eq!(risk.message.as_deref(), Some("触发风控"));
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
        assert_eq!(
            resolve_open_target("plugins", None, &paths).unwrap(),
            OpenTarget::OpenDir(paths.plugins_dir.clone())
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

    fn make_stubborn_python_plugin(
        plugins_dir: &Path,
        id: &str,
        initial_event_json: &str,
    ) -> DiscoveredPlugin {
        let dir = plugins_dir.join(id);
        fs::create_dir_all(&dir).unwrap();
        let script = format!(
            r#"import json, os, pathlib, sys, time
_req = sys.stdin.readline()
secret_dir = pathlib.Path(os.environ["PUBGAUTOREC_PLUGIN_SECRET_DIR"])
secret_dir.mkdir(parents=True, exist_ok=True)
(secret_dir / "credential.json").write_text('{{"token":"ephemeral"}}', encoding="utf-8")
print({event_literal}, flush=True)
time.sleep(30)
"#,
            event_literal = serde_json::to_string(initial_event_json).unwrap()
        );
        fs::write(dir.join("stubborn.py"), script).unwrap();
        let manifest = serde_json::json!({
            "api_version": 1,
            "id": id,
            "name": format!("Stubborn {id}"),
            "version": "0.2.0",
            "category": "cloud_drive",
            "runtime": "python",
            "entry": {
                "windows": "stubborn.py",
                "unix": "stubborn.py"
            },
            "capabilities": {
                "supports_progress": true,
                "supports_cancel": true
            }
        });
        fs::write(
            dir.join("plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let discovered = plugins::discover_plugins(plugins_dir);
        discovered
            .plugins
            .into_iter()
            .find(|p| p.manifest.id == id)
            .expect("stubborn test plugin discovered")
    }

    #[test]
    fn force_exit_rejects_new_upload_and_auth_registration_atomically() {
        let upload_jobs = UploadJobRegistry::new();
        let auth_sessions = AuthSessionRegistry::new();
        let force_exiting = AtomicBool::new(false);

        let up_tok =
            try_insert_upload_job(&upload_jobs, &force_exiting, "up-1".to_string()).unwrap();
        let auth_tok = try_register_auth_session(
            &auth_sessions,
            &force_exiting,
            "pan115".to_string(),
            "sess-1".to_string(),
        )
        .unwrap();
        assert!(!up_tok.is_cancelled());
        assert!(!auth_tok.is_cancelled());
        assert_eq!(upload_jobs.active_count(), 1);
        assert_eq!(auth_sessions.active_count(), 1);

        // Once force_exiting is set, new upload/auth registrations are rejected and never linger
        force_exiting.store(true, Ordering::SeqCst);

        assert!(try_insert_upload_job(&upload_jobs, &force_exiting, "up-2".to_string()).is_err());
        assert!(!upload_jobs.contains("up-2"));
        assert_eq!(upload_jobs.active_count(), 1);

        assert!(try_register_auth_session(
            &auth_sessions,
            &force_exiting,
            "bilibili".to_string(),
            "sess-2".to_string(),
        )
        .is_err());
        assert_eq!(auth_sessions.active_count(), 1);
    }

    #[tokio::test]
    async fn wait_and_terminate_before_exit_terminates_stubborn_plugin_and_wipes_ephemeral_dir() {
        let tmp = TempDirGuard::new("pubg_force_exit_stubborn");
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let plugin = make_stubborn_python_plugin(
            &plugins_dir,
            "stubborn-upload",
            r#"{"type":"progress","percent":10.0,"uploaded_bytes":10,"total_bytes":100,"speed_bps":10,"stage":"uploading"}"#,
        );
        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = Arc::new(PluginHost::new(Arc::clone(&secrets), None));
        let upload_jobs = Arc::new(UploadJobRegistry::new());
        let auth_sessions = Arc::new(AuthSessionRegistry::new());

        let cancel_token = upload_jobs.insert("up-stubborn".to_string());
        let started_notify = Arc::new(tokio::sync::Notify::new());
        let started_cb = Arc::clone(&started_notify);

        let host_task = Arc::clone(&host);
        let jobs_task = Arc::clone(&upload_jobs);
        let cancel_task = cancel_token.clone();
        let upload_handle = tokio::spawn(async move {
            let _guard = UploadJobGuard {
                registry: jobs_task,
                job_id: "up-stubborn".to_string(),
            };
            host_task
                .run_action(
                    &plugin,
                    PluginRequest::Upload {
                        file_path: "dummy.mp4".to_string(),
                        file_size: 100,
                        match_meta: None,
                        fields: serde_json::json!({}),
                    },
                    true,
                    None,
                    cancel_task,
                    move |evt| {
                        if matches!(evt, PluginEvent::Progress { .. }) {
                            started_cb.notify_one();
                        }
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(5), started_notify.notified())
            .await
            .expect("stubborn upload plugin should emit initial progress");

        assert_eq!(host.active_process_count(), 1);
        assert!(secrets.session_dir().join("stubborn-upload").join("credential.json").is_file());

        // Trigger force-exit cancel + wait_and_terminate_before_exit with short graceful wait
        // (smaller than PluginHost's 2s CANCEL_GRACE_PERIOD) to exercise terminate_all_active + settle.
        assert_eq!(upload_jobs.cancel_all(), 1);
        let terminated = wait_and_terminate_before_exit(
            &upload_jobs,
            &auth_sessions,
            &host,
            Duration::from_millis(120),
            Duration::from_millis(1000),
        )
        .await;

        assert!(terminated >= 1, "expected stubborn process to be force-terminated");
        assert_eq!(host.active_process_count(), 0);
        assert_eq!(upload_jobs.active_count(), 0);
        assert!(!secrets.session_dir().exists(), "ephemeral session dir must be removed");

        let res = tokio::time::timeout(Duration::from_secs(2), upload_handle)
            .await
            .expect("upload task should finish promptly after force termination")
            .unwrap();
        assert!(matches!(res, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn shutdown_plugins_and_cleanup_secrets_terminates_active_plugin_before_wipe() {
        let tmp = TempDirGuard::new("pubg_exit_active_auth");
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let plugin = make_stubborn_python_plugin(
            &plugins_dir,
            "stubborn-qr",
            r#"{"type":"qr","qr_content":"https://example.com/qr","hint":"scan","expires_in_sec":120}"#,
        );
        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = Arc::new(PluginHost::new(Arc::clone(&secrets), None));
        let upload_jobs = Arc::new(UploadJobRegistry::new());
        let auth_sessions = Arc::new(AuthSessionRegistry::new());

        let auth_token = auth_sessions.register("stubborn-qr".to_string(), "sess-qr".to_string());
        let qr_notify = Arc::new(tokio::sync::Notify::new());
        let qr_cb = Arc::clone(&qr_notify);

        let host_task = Arc::clone(&host);
        let auth_task_reg = Arc::clone(&auth_sessions);
        let auth_token_task = auth_token.clone();
        let login_handle = tokio::spawn(async move {
            let _guard = AuthSessionGuard {
                registry: auth_task_reg,
                plugin_id: "stubborn-qr".to_string(),
                session_id: "sess-qr".to_string(),
            };
            host_task
                .run_action(
                    &plugin,
                    PluginRequest::AuthLogin {
                        auth_fields: serde_json::json!({}),
                    },
                    true,
                    Some(Duration::from_secs(30)),
                    auth_token_task,
                    move |evt| {
                        if matches!(evt, PluginEvent::Qr { .. }) {
                            qr_cb.notify_one();
                        }
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(5), qr_notify.notified())
            .await
            .expect("stubborn QR plugin should emit qr event");

        // Simulates RunEvent::Exit when closing window during QR login (0 active uploads)
        assert_eq!(upload_jobs.active_count(), 0);
        assert_eq!(host.active_process_count(), 1);
        assert!(secrets.session_dir().join("stubborn-qr").join("credential.json").is_file());

        let (cancelled_uploads, cancelled_auth, terminated_procs) =
            shutdown_plugins_and_cleanup_secrets(&upload_jobs, &auth_sessions, &host);

        assert_eq!(cancelled_uploads, 0);
        assert_eq!(cancelled_auth, 1);
        assert_eq!(terminated_procs, 1);
        assert!(auth_token.is_cancelled());
        assert_eq!(host.active_process_count(), 0);
        assert!(!secrets.session_dir().exists(), "ephemeral session dir must be removed on exit");

        let res = tokio::time::timeout(Duration::from_secs(2), login_handle)
            .await
            .expect("QR login task should finish promptly after RunEvent::Exit termination")
            .unwrap();
        assert!(matches!(res, Err(AppError::Cancelled)));
    }
}
