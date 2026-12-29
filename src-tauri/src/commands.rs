use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pubgautorec_core::config::{self, AppConfig, ExportAudioMode, LoadedConfig, ResolvedPaths};
use pubgautorec_core::diagnostics::{
    self, DiagnosticExportParams, DiagnosticExportResult, DiagnosticSummaryPreview,
    EditExportUploadRecord, ObsLifecycleEvent, SessionJournal, TracingRingBuffer,
};
use pubgautorec_core::ffmpeg::{self, ExportProgress, ExportSegment};
use pubgautorec_core::gpu_probe::{self, GpuDiagnostics};
use pubgautorec_core::library::{
    self, ExportMetaRecord, ExportedVideoInfo, MatchManifest, MontageDraft, StorageStats,
};
use pubgautorec_core::obs_controller::{
    self, ObsAudioDevices, ObsConnectionState, OBS_SCENE_COLLECTION_NAME,
};
use pubgautorec_core::plugins::{
    self, DiscoveredPlugin, MatchMetaPayload, PluginDiscoveryResult, PluginEvent, PluginHost,
    PluginRequest, SecretDirManager,
};
use pubgautorec_core::pubg_settings::{self, PubgReplayCheckResult, PubgReplayCheckStatus};
use pubgautorec_core::recorder_loop::{RealSystemEnv, SystemEnv};
use pubgautorec_core::rough_cut_queue::{RoughCutJobRecord, RoughCutQueueStore};
use pubgautorec_core::updater::{self, UpdateCheckResult, UpdateProgress};
use pubgautorec_core::{AppError, APP_DISPLAY_VERSION, APP_SEMVER};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcut, GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::tray::{self, TrayMenuHandles};

pub const EVENT_OBS_STATUS: &str = "obs-status";
pub const EVENT_PUBG_STATUS: &str = "pubg-status";
pub const EVENT_MATCH_PROCESSED: &str = "match-processed";
pub const EVENT_ROUGH_CUT_STATUS: &str = "rough-cut-status";
pub const EVENT_MANUAL_MARK: &str = "manual-mark";
pub const EVENT_EXPORT_PROGRESS: &str = "export-progress";
pub const EVENT_EXPORT_FINISHED: &str = "export-finished";
pub const EVENT_APP_WARNING: &str = "app-warning";
pub const EVENT_UPLOAD_PROGRESS: &str = "upload-progress";
pub const EVENT_UPLOAD_FINISHED: &str = "upload-finished";
pub const EVENT_PLUGIN_QR: &str = "plugin-qr";
pub const EVENT_CLOSE_CONFIRM_NEEDED: &str = "close-confirm-needed";
pub const EVENT_UPDATE_AVAILABLE: &str = "update-available";
pub const EVENT_UPDATE_PROGRESS: &str = "update-progress";
pub const EVENT_PUBG_REPLAY_ALERT: &str = "pubg-replay-alert";
pub const EVENT_GPU_DIAGNOSTICS_UPDATED: &str = "gpu-diagnostics-updated";

const PLUGIN_AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const PLUGIN_AUTH_LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const PLUGIN_AUTH_LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const FORCE_EXIT_CANCEL_WAIT: Duration = Duration::from_secs(2);
const FORCE_EXIT_TERMINATE_SETTLE: Duration = Duration::from_millis(500);
const EXIT_STOP_RECORD_WAIT: Duration = Duration::from_secs(5);
const EXIT_OBS_TERMINATE_WAIT: Duration = Duration::from_secs(5);
const RECORDER_RPC_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub pubg_running: bool,
    pub rough_cut_jobs: Vec<RoughCutJobRecord>,
    pub pubg_replay_check: PubgReplayCheckResult,
    pub available_update: Option<UpdateCheckResult>,
    #[serde(default)]
    pub gpu_diagnostics: Option<GpuDiagnostics>,
    #[serde(default)]
    pub diagnostic_summary: Option<DiagnosticSummaryPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PubgStatusPayload {
    pub running: bool,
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
    #[serde(default)]
    pub audio_mode: Option<ExportAudioMode>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActiveWorkloadsSnapshot {
    pub active_uploads: usize,
    pub is_recording: bool,
    pub active_rough_cuts: bool,
    pub active_export: bool,
}

impl ActiveWorkloadsSnapshot {
    pub fn any_active(&self) -> bool {
        self.active_uploads > 0 || self.is_recording || self.active_rough_cuts || self.active_export
    }

    pub fn total_active_count(&self) -> usize {
        self.active_uploads
            + usize::from(self.is_recording)
            + usize::from(self.active_rough_cuts)
            + usize::from(self.active_export)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCloseAction {
    HideToTray,
    PromptActiveWorkloads,
    ExitImmediately,
    AllowClose,
}

/// Decides how `WindowEvent::CloseRequested` should respond based on tray residency mode,
/// force-exit state, and whether any of the 4 tracked workloads are currently active.
pub fn decide_window_close_action(
    close_to_tray: bool,
    force_exiting: bool,
    any_active_workloads: bool,
) -> WindowCloseAction {
    if force_exiting {
        return WindowCloseAction::AllowClose;
    }
    if close_to_tray {
        return WindowCloseAction::HideToTray;
    }
    if any_active_workloads {
        WindowCloseAction::PromptActiveWorkloads
    } else {
        WindowCloseAction::ExitImmediately
    }
}

/// Returns `true` ONLY when PUBGAutoRec owns a spawned managed portable OBS PID AND
/// verified the connected OBS scene collection is `"PUBGAutoRec"`.
///
/// External bring-your-own OBS instances (where `managed_obs_pid` is `None`/`Some(0)` or
/// the active scene collection differs) MUST never be restarted, structurally mutated,
/// or terminated.
pub fn should_manage_obs_lifecycle(
    managed_obs_pid: Option<u32>,
    connected_collection: Option<&str>,
) -> bool {
    managed_obs_pid.is_some_and(|pid| pid != 0)
        && connected_collection == Some(OBS_SCENE_COLLECTION_NAME)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingWgcAction {
    RestartManagedObs,
    WarnExternalObs,
}

/// Decides how to handle a missing `PUBG Window Capture` source when switching to
/// `CaptureMode::WindowWgc`: restarts ONLY managed portable OBS, and emits an actionable warning
/// without touching external bring-your-own OBS.
pub fn decide_missing_wgc_source_action(
    managed_obs_pid: Option<u32>,
    connected_collection: Option<&str>,
) -> MissingWgcAction {
    if should_manage_obs_lifecycle(managed_obs_pid, connected_collection) {
        MissingWgcAction::RestartManagedObs
    } else {
        MissingWgcAction::WarnExternalObs
    }
}

/// Validates an explicit user request to modify Windows `UserGpuPreferences` for portable OBS.
/// Refuses requests when not managing portable OBS or when `mode` is not `"high_performance"` / `"remove"`.
pub fn validate_gpu_preference_request(
    mode: &str,
    is_managed_portable_obs: bool,
) -> Result<(), String> {
    if !is_managed_portable_obs {
        return Err(
            "仅支持对本程序托管的便携版 OBS 设置显卡偏好，无法修改外部 OBS 配置".to_string(),
        );
    }
    match mode {
        "high_performance" | "remove" => Ok(()),
        other => Err(format!(
            "不支持的显卡偏好模式 '{other}'，仅支持 'high_performance' 或 'remove'"
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseConfirmNeededPayload {
    pub active_count: usize,
    pub active_uploads: usize,
    pub is_recording: bool,
    pub active_rough_cuts: bool,
    pub active_export: bool,
    pub reason: String,
}

impl CloseConfirmNeededPayload {
    pub fn from_snapshot(snap: &ActiveWorkloadsSnapshot, reason: impl Into<String>) -> Self {
        Self {
            active_count: snap.total_active_count(),
            active_uploads: snap.active_uploads,
            is_recording: snap.is_recording,
            active_rough_cuts: snap.active_rough_cuts,
            active_export: snap.active_export,
            reason: reason.into(),
        }
    }
}

#[derive(Debug)]
pub enum RecorderCmd {
    UpdateConfig {
        config: Box<AppConfig>,
        paths: Box<ResolvedPaths>,
    },
    ToggleManualRecording,
    TriggerManualMark,
    CheckPubgStatus(oneshot::Sender<bool>),
    ListAudioDevices(oneshot::Sender<Result<ObsAudioDevices, String>>),
    RetryRoughCut {
        job_id: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    DismissRoughCut {
        job_id: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    RestartManagedObs,
    StopRecordingForExit(oneshot::Sender<()>),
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

struct UpdateDownloadGuard<'a> {
    slot: &'a Mutex<Option<CancellationToken>>,
}

impl Drop for UpdateDownloadGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.slot.lock() {
            *guard = None;
        }
    }
}

pub struct AppState {
    pub app_root: PathBuf,
    pub loaded: Mutex<LoadedConfig>,
    pub obs_state: Mutex<ObsConnectionState>,
    pub pubg_running: Arc<AtomicBool>,
    pub managed_obs_pid: Arc<AtomicU32>,
    pub managed_obs_launched_at_ms: Arc<AtomicI64>,
    pub connected_obs_collection: Arc<Mutex<Option<String>>>,
    pub rough_cut_queue: Arc<Mutex<RoughCutQueueStore>>,
    pub pubg_replay_check: Mutex<PubgReplayCheckResult>,
    pub available_update: Mutex<Option<UpdateCheckResult>>,
    pub update_download_cancel: Mutex<Option<CancellationToken>>,
    pub pending_update_script: Mutex<Option<PathBuf>>,
    pub tray_menu: Mutex<Option<TrayMenuHandles>>,
    pub http_client: updater::reqwest::Client,
    pub recorder_tx: mpsc::Sender<RecorderCmd>,
    pub export_jobs: Arc<ExportJobRegistry>,
    pub plugin_host: Arc<PluginHost>,
    pub upload_jobs: Arc<UploadJobRegistry>,
    pub auth_sessions: Arc<AuthSessionRegistry>,
    pub force_exiting: Arc<AtomicBool>,
    pub exit_in_progress: Arc<AtomicBool>,
    pub registered_hotkey: Mutex<Option<String>>,
    pub tracing_ring: Arc<TracingRingBuffer>,
    pub logs_dir: PathBuf,
    pub session_journal: Arc<Mutex<SessionJournal>>,
    pub gpu_diagnostics: Arc<Mutex<GpuDiagnostics>>,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app_root: PathBuf,
        loaded: LoadedConfig,
        recorder_tx: mpsc::Sender<RecorderCmd>,
        initial_pubg_running: bool,
        initial_replay_check: PubgReplayCheckResult,
        rough_cut_queue: Arc<Mutex<RoughCutQueueStore>>,
        tracing_ring: Arc<TracingRingBuffer>,
        logs_dir: PathBuf,
        session_journal: Arc<Mutex<SessionJournal>>,
    ) -> Self {
        let secrets = Arc::new(SecretDirManager::new(
            std::env::temp_dir(),
            loaded.paths.plugins_dir.clone(),
        ));
        let ffmpeg_bin = Some(ffmpeg::resolve_ffmpeg_binary(&app_root));
        let plugin_host = Arc::new(PluginHost::new(secrets, ffmpeg_bin));
        let http_client = updater::build_http_client().unwrap_or_else(|err| {
            warn!("Failed to build configured updater HTTP client; falling back to default: {err}");
            updater::reqwest::Client::new()
        });
        Self {
            app_root,
            loaded: Mutex::new(loaded),
            obs_state: Mutex::new(ObsConnectionState::Disconnected),
            pubg_running: Arc::new(AtomicBool::new(initial_pubg_running)),
            managed_obs_pid: Arc::new(AtomicU32::new(0)),
            managed_obs_launched_at_ms: Arc::new(AtomicI64::new(0)),
            connected_obs_collection: Arc::new(Mutex::new(None)),
            rough_cut_queue,
            pubg_replay_check: Mutex::new(initial_replay_check),
            available_update: Mutex::new(None),
            update_download_cancel: Mutex::new(None),
            pending_update_script: Mutex::new(None),
            tray_menu: Mutex::new(None),
            http_client,
            recorder_tx,
            export_jobs: Arc::new(ExportJobRegistry::new()),
            plugin_host,
            upload_jobs: Arc::new(UploadJobRegistry::new()),
            auth_sessions: Arc::new(AuthSessionRegistry::new()),
            force_exiting: Arc::new(AtomicBool::new(false)),
            exit_in_progress: Arc::new(AtomicBool::new(false)),
            registered_hotkey: Mutex::new(None),
            tracing_ring,
            logs_dir,
            session_journal,
            gpu_diagnostics: Arc::new(Mutex::new(GpuDiagnostics::default())),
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

    pub fn snapshot_pubg_replay_check(&self) -> PubgReplayCheckResult {
        self.pubg_replay_check
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| PubgReplayCheckResult {
                status: PubgReplayCheckStatus::FileNotFound,
                ini_path: String::new(),
                was_readonly_restored: false,
                message: String::new(),
            })
    }

    pub fn snapshot_available_update(&self) -> Option<UpdateCheckResult> {
        self.available_update
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub fn snapshot_rough_cut_jobs(&self) -> Vec<RoughCutJobRecord> {
        self.rough_cut_queue
            .lock()
            .map(|guard| guard.list())
            .unwrap_or_default()
    }

    pub fn snapshot_gpu_diagnostics(&self) -> GpuDiagnostics {
        self.gpu_diagnostics
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn snapshot_diagnostic_summary(&self) -> DiagnosticSummaryPreview {
        let obs_logs_available = diagnostics::has_portable_obs_logs(&self.app_root);
        self.session_journal
            .lock()
            .map(|journal| journal.preview(obs_logs_available))
            .unwrap_or_default()
    }

    pub fn record_edit_export_upload(
        &self,
        category: &str,
        action: &str,
        target: impl Into<String>,
        details: impl Into<String>,
        success: bool,
        note: Option<String>,
    ) {
        if let Ok(mut journal) = self.session_journal.lock() {
            journal.record_edit_export_upload(EditExportUploadRecord {
                timestamp_ms: current_utc_ms(),
                category: category.to_string(),
                action: action.to_string(),
                target: target.into(),
                details: details.into(),
                success,
                note,
            });
        }
    }

    pub fn active_workloads_snapshot(&self) -> ActiveWorkloadsSnapshot {
        let active_uploads = self.upload_jobs.active_count();
        let is_recording = matches!(
            self.snapshot_obs_state(),
            ObsConnectionState::Recording { .. }
        );
        let active_rough_cuts = self
            .rough_cut_queue
            .lock()
            .map(|guard| guard.has_active())
            .unwrap_or(false);
        let active_export = self.export_jobs.active_count() > 0;
        ActiveWorkloadsSnapshot {
            active_uploads,
            is_recording,
            active_rough_cuts,
            active_export,
        }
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
        warn!(
            "Global shortcut plugin is not active on this environment; skipping hotkey '{hotkey}'"
        );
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

            let canonical = fs::canonicalize(&candidate).map_err(|err| {
                format!("Target file does not exist or cannot be accessed: {err}")
            })?;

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
        if let Some(rest) = path
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .filter(|rest| !rest.starts_with("UNC\\"))
        {
            return rest.to_string();
        }
    }
    path.to_string_lossy().into_owned()
}

/// Validates and canonicalizes a file path for upload, ensuring it exists, is a regular file,
/// contains no path traversal (`..`) or NUL bytes, and resides within PUBGAutoRec managed dirs.
pub fn resolve_upload_file(
    raw_path: &str,
    paths: &ResolvedPaths,
) -> Result<(PathBuf, u64), String> {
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

    let canonical =
        fs::canonicalize(&candidate).map_err(|err| format!("待上传文件不存在或无法访问: {err}"))?;

    let meta = fs::metadata(&canonical).map_err(|err| format!("无法读取待上传文件信息: {err}"))?;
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
        .ok_or_else(|| format!("未找到插件 '{plugin_id}'（请检查 ./plugins 目录或刷新插件列表）"))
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

pub fn current_utc_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[tauri::command]
pub fn get_bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    let loaded = state.snapshot_loaded()?;
    let obs_state = state.snapshot_obs_state();
    let pubg_running = state.pubg_running.load(Ordering::SeqCst);
    let rough_cut_jobs = state.snapshot_rough_cut_jobs();
    let pubg_replay_check = state.snapshot_pubg_replay_check();
    let available_update = state.snapshot_available_update();
    let gpu_diagnostics = Some(state.snapshot_gpu_diagnostics());
    let diagnostic_summary = Some(state.snapshot_diagnostic_summary());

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
        pubg_running,
        rough_cut_jobs,
        pubg_replay_check,
        available_update,
        gpu_diagnostics,
        diagnostic_summary,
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

    if paths.cache_dir != previous_loaded.paths.cache_dir {
        if let Ok(mut queue) = state.rough_cut_queue.lock() {
            queue.switch_cache_dir(&paths.cache_dir, current_utc_ms());
        }
    }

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

    if let Ok(mut journal) = state.session_journal.lock() {
        journal.environment.resolved_cache_dir = paths.cache_dir.to_string_lossy().into_owned();
        journal.environment.resolved_clips_dir = paths.clips_dir.to_string_lossy().into_owned();
        journal.environment.resolved_export_dir = paths.export_dir.to_string_lossy().into_owned();
        journal.environment.resolved_demos_dir = paths
            .demos_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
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
    let res = library::update_clip_state(
        &clips_dir,
        &match_folder,
        &clip_id,
        trim_start_sec,
        trim_end_sec,
        selected,
        favorite,
    )
    .map_err(|e| e.to_string());
    let details = format!(
        "trim={trim_start_sec:?}..{trim_end_sec:?}, selected={selected:?}, favorite={favorite:?}"
    );
    match &res {
        Ok(_) => info!("Updated clip {match_folder}/{clip_id} ({details})"),
        Err(err) => warn!("Failed to update clip {match_folder}/{clip_id}: {err}"),
    }
    state.record_edit_export_upload(
        "edit",
        "update_clip",
        format!("{match_folder}/{clip_id}"),
        details,
        res.is_ok(),
        res.as_ref().err().cloned(),
    );
    res
}

#[tauri::command]
pub fn apply_retain_window(
    state: State<'_, AppState>,
    match_folder: String,
    pre_sec: f64,
    post_sec: f64,
) -> Result<MatchManifest, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    let res = library::apply_match_retain_window(&clips_dir, &match_folder, pre_sec, post_sec)
        .map_err(|e| e.to_string());
    let details = format!("pre_sec={pre_sec:.2}, post_sec={post_sec:.2}");
    match &res {
        Ok(_) => info!("Applied retain window to {match_folder} ({details})"),
        Err(err) => warn!("Failed to apply retain window to {match_folder}: {err}"),
    }
    state.record_edit_export_upload(
        "edit",
        "apply_retain_window",
        match_folder,
        details,
        res.is_ok(),
        res.as_ref().err().cloned(),
    );
    res
}

#[tauri::command]
pub fn delete_clip(
    state: State<'_, AppState>,
    match_folder: String,
    clip_id: String,
) -> Result<Option<MatchManifest>, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    let res = library::delete_clip(&clips_dir, &match_folder, &clip_id).map_err(|e| e.to_string());
    match &res {
        Ok(remaining) => info!(
            "Deleted clip {match_folder}/{clip_id} (match_remaining={})",
            remaining.is_some()
        ),
        Err(err) => warn!("Failed to delete clip {match_folder}/{clip_id}: {err}"),
    }
    state.record_edit_export_upload(
        "edit",
        "delete_clip",
        format!("{match_folder}/{clip_id}"),
        format!(
            "match_remaining={}",
            res.as_ref().map(Option::is_some).unwrap_or(false)
        ),
        res.is_ok(),
        res.as_ref().err().cloned(),
    );
    res
}

#[tauri::command]
pub fn delete_match(state: State<'_, AppState>, match_folder: String) -> Result<(), String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    let res = library::delete_match(&clips_dir, &match_folder).map_err(|e| e.to_string());
    match &res {
        Ok(()) => info!("Deleted match folder {match_folder}"),
        Err(err) => warn!("Failed to delete match folder {match_folder}: {err}"),
    }
    state.record_edit_export_upload(
        "edit",
        "delete_match",
        match_folder,
        "delete_match".to_string(),
        res.is_ok(),
        res.as_ref().err().cloned(),
    );
    res
}

#[tauri::command]
pub fn get_montage_draft(state: State<'_, AppState>) -> Result<MontageDraft, String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    library::load_montage_draft(&clips_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_montage_draft(state: State<'_, AppState>, draft: MontageDraft) -> Result<(), String> {
    let clips_dir = state.snapshot_loaded()?.paths.clips_dir;
    let item_count = draft.items.len();
    let res = library::save_montage_draft(&clips_dir, &draft).map_err(|e| e.to_string());
    match &res {
        Ok(()) => info!("Saved montage draft (items={item_count})"),
        Err(err) => warn!("Failed to save montage draft (items={item_count}): {err}"),
    }
    state.record_edit_export_upload(
        "edit",
        "save_montage_draft",
        "montage_draft",
        format!("items={item_count}"),
        res.is_ok(),
        res.as_ref().err().cloned(),
    );
    res
}

fn lookup_manifest_audio_tracks(
    clips_dir: &Path,
    items: &[(String, String, f64, f64)],
) -> Vec<Option<u8>> {
    let mut cache: HashMap<String, Option<MatchManifest>> = HashMap::new();
    let mut out = Vec::with_capacity(items.len());
    for (match_folder, clip_id, _, _) in items {
        let manifest_opt = cache.entry(match_folder.clone()).or_insert_with(|| {
            if library::validate_safe_folder_name(match_folder).is_err() {
                return None;
            }
            let manifest_path = clips_dir.join(match_folder).join("events.json");
            let bytes = fs::read(&manifest_path).ok()?;
            serde_json::from_slice::<MatchManifest>(&bytes).ok()
        });
        let count = manifest_opt
            .as_ref()
            .and_then(|m| m.clips.iter().find(|c| c.id == *clip_id))
            .map(|c| c.audio_track_count);
        out.push(count);
    }
    out
}

#[tauri::command]
pub async fn start_export(
    app: AppHandle,
    state: State<'_, AppState>,
    req: ExportRequest,
) -> Result<ExportStarted, String> {
    if state.force_exiting.load(Ordering::SeqCst) {
        return Err("应用正在退出，无法启动新的导出任务".to_string());
    }
    if req.segments.is_empty() {
        return Err("请至少选择 1 个片段再开始导出".to_string());
    }

    let loaded = state.snapshot_loaded()?;
    let audio_mode = req
        .audio_mode
        .unwrap_or(loaded.config.default_export_audio_mode);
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
    let manifest_audio_counts = lookup_manifest_audio_tracks(&loaded.paths.clips_dir, &items);

    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&state.app_root);
    let probe_bin = ffmpeg_bin.clone();
    let segments = tokio::task::spawn_blocking(move || -> Result<Vec<ExportSegment>, String> {
        let mut out = Vec::with_capacity(resolved_clips.len());
        for ((clip_path, trim_start_sec, trim_end_sec), manifest_count) in
            resolved_clips.into_iter().zip(manifest_audio_counts)
        {
            let audio_stream_count = match ffmpeg::probe_media_streams(&probe_bin, &clip_path) {
                Ok(info) => info.audio_stream_count,
                Err(err) => {
                    let fallback = manifest_count.unwrap_or(0);
                    warn!(
                        "Failed to probe media streams for '{}', falling back to manifest audio_track_count={fallback}: {err}",
                        clip_path.display()
                    );
                    fallback
                }
            };
            let has_audio = audio_stream_count > 0;
            out.push(ExportSegment {
                clip_path,
                trim_start_sec,
                trim_end_sec,
                has_audio,
                audio_stream_count,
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
    let output_file_name = output_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let mut export_meta = derive_export_meta(
        &loaded.paths.clips_dir,
        &req,
        &output_path,
        export_created_ms,
    );
    let job_id = Uuid::new_v4().to_string();

    let cancel_token =
        try_register_export_job(&state.export_jobs, &state.force_exiting, job_id.clone())?;
    let export_jobs = Arc::clone(&state.export_jobs);
    let session_journal = Arc::clone(&state.session_journal);
    let app_for_task = app.clone();
    let job_id_for_task = job_id.clone();
    let export_dir_for_task = loaded.paths.export_dir.clone();
    let output_path_for_task = output_path.clone();
    let output_str_for_task = output_path_str.clone();
    let watermark = loaded.config.watermark.clone();
    let resolved_watermark_image = loaded.paths.watermark_image.clone();
    let export_label = req.label.clone();
    let segment_count = segments.len();
    let total_sec: f64 = segments
        .iter()
        .map(|s| (s.trim_end_sec - s.trim_start_sec).max(0.0))
        .sum();
    let watermark_enabled = watermark.enabled;

    info!(
        "Starting export job_id={} label='{}' file='{}' segments={} total_sec={:.1} audio_mode={:?} watermark={}",
        job_id, export_label, output_file_name, segment_count, total_sec, audio_mode, watermark_enabled
    );
    state.record_edit_export_upload(
        "export",
        "start",
        output_file_name.clone(),
        format!(
            "label={}, segments={}, total_sec={:.1}, audio_mode={:?}, watermark={}",
            export_label, segment_count, total_sec, audio_mode, watermark_enabled
        ),
        true,
        None,
    );

    tauri::async_runtime::spawn(async move {
        let started_instant = std::time::Instant::now();
        let app_progress = app_for_task.clone();
        let job_id_progress = job_id_for_task.clone();

        let result = ffmpeg::run_export(
            &ffmpeg_bin,
            &segments,
            &watermark,
            resolved_watermark_image.as_deref(),
            audio_mode,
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
        let elapsed_ms = started_instant.elapsed().as_millis();

        let finished = match result {
            Ok(fallback_warnings) => {
                let warnings_note = if fallback_warnings.is_empty() {
                    None
                } else {
                    Some(fallback_warnings.join(" | "))
                };
                for warning in fallback_warnings {
                    let _ = app_for_task.emit(EVENT_APP_WARNING, &warning);
                }
                let output_bytes = fs::metadata(&output_path_for_task)
                    .map(|m| m.len())
                    .unwrap_or(0);
                export_meta.created_at_ms = current_utc_ms();
                if let Err(err) = library::record_export_meta(&export_dir_for_task, export_meta) {
                    warn!(
                        "Failed to record export metadata for '{}': {err}",
                        output_str_for_task
                    );
                }
                info!(
                    "Export finished job_id={} file='{}' size_bytes={} elapsed_ms={}",
                    job_id_for_task, output_file_name, output_bytes, elapsed_ms
                );
                if let Ok(mut journal) = session_journal.lock() {
                    journal.record_edit_export_upload(EditExportUploadRecord {
                        timestamp_ms: current_utc_ms(),
                        category: "export".to_string(),
                        action: "export_finish".to_string(),
                        target: output_file_name.clone(),
                        details: format!(
                            "label={}, segments={}, total_sec={:.1}, audio_mode={:?}, watermark={}, output_bytes={}, elapsed_ms={}",
                            export_label,
                            segment_count,
                            total_sec,
                            audio_mode,
                            watermark_enabled,
                            output_bytes,
                            elapsed_ms
                        ),
                        success: true,
                        note: warnings_note,
                    });
                }
                ExportFinishedPayload {
                    job_id: job_id_for_task,
                    output_path: Some(output_str_for_task),
                    success: true,
                    cancelled: false,
                    error: None,
                }
            }
            Err(AppError::Cancelled) => {
                info!(
                    "Export cancelled job_id={} file='{}' elapsed_ms={}",
                    job_id_for_task, output_file_name, elapsed_ms
                );
                if let Ok(mut journal) = session_journal.lock() {
                    journal.record_edit_export_upload(EditExportUploadRecord {
                        timestamp_ms: current_utc_ms(),
                        category: "export".to_string(),
                        action: "export_cancelled".to_string(),
                        target: output_file_name.clone(),
                        details: format!(
                            "label={}, segments={}, total_sec={:.1}, audio_mode={:?}, watermark={}, elapsed_ms={}",
                            export_label,
                            segment_count,
                            total_sec,
                            audio_mode,
                            watermark_enabled,
                            elapsed_ms
                        ),
                        success: false,
                        note: Some("cancelled".to_string()),
                    });
                }
                ExportFinishedPayload {
                    job_id: job_id_for_task,
                    output_path: None,
                    success: false,
                    cancelled: true,
                    error: None,
                }
            }
            Err(err) => {
                let cancelled = cancel_token.is_cancelled();
                let err_str = err.to_string();
                if cancelled {
                    info!(
                        "Export cancelled job_id={} file='{}' elapsed_ms={}",
                        job_id_for_task, output_file_name, elapsed_ms
                    );
                } else {
                    warn!(
                        "Export failed job_id={} file='{}' elapsed_ms={}: {}",
                        job_id_for_task, output_file_name, elapsed_ms, err_str
                    );
                }
                if let Ok(mut journal) = session_journal.lock() {
                    journal.record_edit_export_upload(EditExportUploadRecord {
                        timestamp_ms: current_utc_ms(),
                        category: "export".to_string(),
                        action: if cancelled {
                            "export_cancelled".to_string()
                        } else {
                            "export_error".to_string()
                        },
                        target: output_file_name.clone(),
                        details: format!(
                            "label={}, segments={}, total_sec={:.1}, audio_mode={:?}, watermark={}, elapsed_ms={}",
                            export_label,
                            segment_count,
                            total_sec,
                            audio_mode,
                            watermark_enabled,
                            elapsed_ms
                        ),
                        success: false,
                        note: if cancelled {
                            Some("cancelled".to_string())
                        } else {
                            Some(err_str.clone())
                        },
                    });
                }
                ExportFinishedPayload {
                    job_id: job_id_for_task,
                    output_path: None,
                    success: false,
                    cancelled,
                    error: if cancelled { None } else { Some(err_str) },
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
pub fn list_exported_videos(state: State<'_, AppState>) -> Result<Vec<ExportedVideoInfo>, String> {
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

/// Shared folder-opening helper used by both the `open_folder` IPC command and the system tray.
pub fn open_managed_folder_now(
    app: &AppHandle,
    kind: &str,
    path: Option<&str>,
) -> Result<(), String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "Application state unavailable".to_string())?;
    let paths = state.snapshot_loaded()?.paths;
    let target = resolve_open_target(kind, path, &paths)?;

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
pub fn open_folder(
    app: AppHandle,
    _state: State<'_, AppState>,
    kind: String,
    path: Option<String>,
) -> Result<(), String> {
    open_managed_folder_now(&app, &kind, path.as_deref())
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
    let cancel_token =
        try_insert_upload_job(&state.upload_jobs, &state.force_exiting, job_id.clone())?;
    let plugin_host = Arc::clone(&state.plugin_host);
    let upload_jobs = Arc::clone(&state.upload_jobs);
    let session_journal = Arc::clone(&state.session_journal);
    let app_for_task = app.clone();
    let job_id_for_task = job_id.clone();
    let plugin_id_for_task = canonical_plugin_id.clone();
    let upload_file_name = canonical_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let ephemeral = loaded.config.plugins.ephemeral_auth_on_exit;

    info!(
        "Starting upload job_id={} plugin_id={} file='{}' size_bytes={}",
        job_id, canonical_plugin_id, upload_file_name, file_size
    );
    state.record_edit_export_upload(
        "upload",
        "start",
        format!("{canonical_plugin_id}:{upload_file_name}"),
        format!(
            "plugin_id={canonical_plugin_id}, file_name={upload_file_name}, size_bytes={file_size}"
        ),
        true,
        None,
    );

    tauri::async_runtime::spawn(async move {
        let started_instant = std::time::Instant::now();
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
        let result_code = if finished.success {
            "ok"
        } else if finished.cancelled {
            "cancelled"
        } else {
            finished.error_code.as_deref().unwrap_or("unknown")
        };
        let elapsed_ms = started_instant.elapsed().as_millis();
        if finished.success || finished.cancelled {
            info!(
                "Upload completed plugin_id={} file='{}' result_code={} elapsed_ms={}",
                finished.plugin_id, upload_file_name, result_code, elapsed_ms
            );
        } else {
            warn!(
                "Upload failed plugin_id={} file='{}' result_code={} elapsed_ms={}",
                finished.plugin_id, upload_file_name, result_code, elapsed_ms
            );
        }
        if let Ok(mut journal) = session_journal.lock() {
            journal.record_edit_export_upload(EditExportUploadRecord {
                timestamp_ms: current_utc_ms(),
                category: "upload".to_string(),
                action: if finished.success {
                    "upload_finish".to_string()
                } else if finished.cancelled {
                    "upload_cancelled".to_string()
                } else {
                    "upload_error".to_string()
                },
                target: format!("{}:{}", finished.plugin_id, upload_file_name),
                details: format!(
                    "plugin_id={}, file_name={}, size_bytes={}, result_code={}, elapsed_ms={}",
                    finished.plugin_id, upload_file_name, file_size, result_code, elapsed_ms
                ),
                success: finished.success,
                note: Some(result_code.to_string()),
            });
        }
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

/// Registers an export job token and immediately re-checks `force_exiting` so a concurrent
/// shutdown cannot miss a newly started export job after `cancel_all()`.
pub fn try_register_export_job(
    export_jobs: &ExportJobRegistry,
    force_exiting: &AtomicBool,
    job_id: String,
) -> Result<CancellationToken, String> {
    let token = export_jobs.register(job_id.clone());
    if force_exiting.load(Ordering::SeqCst) {
        token.cancel();
        export_jobs.remove(&job_id);
        return Err("应用正在退出，无法启动新的导出任务".to_string());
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

/// Updates `AppState.pubg_running`, broadcasts `pubg-status`, and refreshes system tray labels.
pub fn publish_pubg_status(app: &AppHandle, running: bool, force_emit: bool) {
    let changed = if let Some(state) = app.try_state::<AppState>() {
        state.pubg_running.swap(running, Ordering::SeqCst) != running
    } else {
        true
    };
    if changed || force_emit {
        let _ = app.emit(EVENT_PUBG_STATUS, &PubgStatusPayload { running });
        tray::sync_tray_state(app);
    }
}

fn is_cmd_safe_path_segment(seg: &std::ffi::OsStr) -> bool {
    let Some(s) = seg.to_str() else {
        return false;
    };
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Computes `(working_dir, script_arg)` for launching `cmd.exe /C <script_arg>` on Windows.
///
/// When `script_path` is `<app_root>/updates/apply_update.cmd` (safe ASCII parent & filename
/// under a non-empty grandparent), sets `working_dir = Some(<app_root>)` and
/// `script_arg = updates/apply_update.cmd` (`updates\apply_update.cmd` on Windows) so:
/// 1. Neither `cmd.exe` nor the newly spawned `PUBGAutoRec_<ver>.exe` holds a CWD handle lock
///    on `<app_root>/updates/`, allowing startup cleanup to delete `updates/` cleanly;
/// 2. `<app_root>` paths with spaces, Chinese characters, or `cmd.exe` metacharacters
///    (`&|^()%!;,=`) never reach `cmd.exe /C` quote-stripping.
pub fn plan_apply_update_cmd(script_path: &Path) -> (Option<PathBuf>, std::ffi::OsString) {
    if let (Some(parent), Some(file_name)) = (script_path.parent(), script_path.file_name()) {
        if !parent.as_os_str().is_empty() && is_cmd_safe_path_segment(file_name) {
            if let (Some(grandparent), Some(parent_name)) = (parent.parent(), parent.file_name()) {
                if !grandparent.as_os_str().is_empty() && is_cmd_safe_path_segment(parent_name) {
                    let rel = Path::new(parent_name).join(file_name);
                    return (Some(grandparent.to_path_buf()), rel.into_os_string());
                }
            }
            return (Some(parent.to_path_buf()), file_name.to_os_string());
        }
    }

    (
        script_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf),
        script_path.as_os_str().to_os_string(),
    )
}

/// Spawns `<app_root>/updates/apply_update.cmd` detached (`CREATE_NO_WINDOW` on Windows)
/// right before the old executable exits.
pub fn spawn_apply_update_script(script_path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

        let (cwd, script_arg) = plan_apply_update_cmd(script_path);
        let mut cmd = std::process::Command::new("cmd.exe");
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        cmd.arg("/C")
            .arg(script_arg)
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.spawn()
            .map(|_| ())
            .map_err(|err| format!("无法启动更新脚本 '{}': {err}", script_path.display()))
    }
    #[cfg(not(windows))]
    {
        info!(
            "Non-Windows host: skipping detached cmd.exe spawn for '{}'",
            script_path.display()
        );
        Ok(())
    }
}

/// Requests a real application exit (`"exit"` or `"update"`).
///
/// Inspects all 4 active workload categories (`active_uploads`, `is_recording`,
/// `active_rough_cuts`, `active_export`). If any is active, restores the main window and
/// emits `close-confirm-needed`; otherwise immediately runs [`execute_graceful_exit`].
pub fn request_true_exit(app: &AppHandle, reason: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        app.exit(0);
        return;
    };
    if state.force_exiting.load(Ordering::SeqCst) {
        return;
    }

    let snap = state.active_workloads_snapshot();
    if snap.any_active() {
        tray::restore_main_window(app);
        let payload = CloseConfirmNeededPayload::from_snapshot(&snap, reason);
        if let Err(err) = app.emit(EVENT_CLOSE_CONFIRM_NEEDED, &payload) {
            warn!("Failed to emit close-confirm-needed event: {err}");
        }
        return;
    }

    execute_graceful_exit(app, reason);
}

/// Executes the ordered graceful exit sequence:
/// 1. `StopRecordingForExit` (up to 5s) so OBS finalizes cache MP4 `moov` cleanly
/// 2. Cancel active export/upload/auth tasks & wipe ephemeral plugin secrets
/// 3. Terminate ONLY managed portable OBS (`should_manage_obs_lifecycle == true`, up to 5s)
/// 4. If `reason == "update"` and a verified `apply_update.cmd` is staged, spawn it detached
/// 5. Set `force_exiting = true` and exit the Tauri runtime (`app.exit(0)`)
pub fn execute_graceful_exit(app: &AppHandle, reason: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        app.exit(0);
        return;
    };

    state.force_exiting.store(true, Ordering::SeqCst);
    if state.exit_in_progress.swap(true, Ordering::SeqCst) {
        return;
    }

    if let Ok(guard) = state.update_download_cancel.lock() {
        if let Some(token) = guard.as_ref() {
            token.cancel();
        }
    }

    let normalized_reason = if reason.eq_ignore_ascii_case("update") {
        "update".to_string()
    } else {
        "exit".to_string()
    };

    let script_to_run = if normalized_reason == "update" {
        state
            .pending_update_script
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    } else {
        None
    };

    let recorder_tx = state.recorder_tx.clone();
    let export_jobs = Arc::clone(&state.export_jobs);
    let upload_jobs = Arc::clone(&state.upload_jobs);
    let auth_sessions = Arc::clone(&state.auth_sessions);
    let plugin_host = Arc::clone(&state.plugin_host);
    let managed_obs_pid = Arc::clone(&state.managed_obs_pid);
    let connected_obs_collection = Arc::clone(&state.connected_obs_collection);
    let app_for_exit = app.clone();

    tauri::async_runtime::spawn(async move {
        // 1. Gracefully stop OBS recording first so active cache MP4 writes `moov` cleanly.
        let (stop_tx, stop_rx) = oneshot::channel();
        if recorder_tx
            .send(RecorderCmd::StopRecordingForExit(stop_tx))
            .await
            .is_ok()
            && tokio::time::timeout(EXIT_STOP_RECORD_WAIT, stop_rx)
                .await
                .is_err()
        {
            warn!("Timed out waiting for OBS StopRecordingForExit during app exit");
        }

        // 2. Cancel active exports, uploads, and plugin auth sessions; wipe ephemeral secrets.
        let cancelled_exports = export_jobs.cancel_all();
        let cancelled_uploads = upload_jobs.cancel_all();
        let cancelled_auth = auth_sessions.cancel_all();
        if cancelled_exports > 0 || cancelled_uploads > 0 || cancelled_auth > 0 {
            info!(
                "Graceful exit ({normalized_reason}): cancelled {cancelled_exports} export(s), {cancelled_uploads} upload(s), {cancelled_auth} auth session(s)"
            );
        }

        let export_deadline = tokio::time::Instant::now() + FORCE_EXIT_CANCEL_WAIT;
        while export_jobs.active_count() > 0 && tokio::time::Instant::now() < export_deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        wait_and_terminate_before_exit(
            &upload_jobs,
            &auth_sessions,
            &plugin_host,
            FORCE_EXIT_CANCEL_WAIT,
            FORCE_EXIT_TERMINATE_SETTLE,
        )
        .await;

        // 3. Terminate ONLY managed portable OBS (NEVER touch external user OBS).
        let pid = managed_obs_pid.load(Ordering::SeqCst);
        let pid_opt = (pid != 0).then_some(pid);
        let collection = connected_obs_collection
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        if should_manage_obs_lifecycle(pid_opt, collection.as_deref()) {
            info!("Gracefully closing managed portable OBS (pid={pid}) before exit");
            let exited = tokio::task::spawn_blocking(move || {
                obs_controller::terminate_managed_obs(pid, EXIT_OBS_TERMINATE_WAIT)
            })
            .await
            .unwrap_or(false);
            if !exited {
                debug!("Managed portable OBS (pid={pid}) did not report exit within timeout");
            }
            managed_obs_pid.store(0, Ordering::SeqCst);
        }

        // 4. Launch detached update helper script right before exiting (update flow only).
        if normalized_reason == "update" {
            if let Some(script_path) = script_to_run {
                if let Err(err) = spawn_apply_update_script(&script_path) {
                    warn!(
                        "Failed to spawn update script '{}': {err}",
                        script_path.display()
                    );
                    let _ = app_for_exit.emit(
                        EVENT_APP_WARNING,
                        format!("启动更新脚本失败：{err}，请手动运行新版主程序"),
                    );
                }
            }
        }

        // 5. Terminate Tauri application cleanly.
        app_for_exit.exit(0);
    });
}

#[tauri::command]
pub async fn check_pubg_status(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let (tx, rx) = oneshot::channel();
    let running = match state
        .recorder_tx
        .send(RecorderCmd::CheckPubgStatus(tx))
        .await
    {
        Ok(()) => match tokio::time::timeout(RECORDER_RPC_TIMEOUT, rx).await {
            Ok(Ok(running)) => running,
            _ => {
                let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&state.app_root);
                let demos_dir = state
                    .snapshot_loaded()
                    .ok()
                    .and_then(|loaded| loaded.paths.demos_dir);
                tokio::task::spawn_blocking(move || {
                    RealSystemEnv::new(ffmpeg_bin, demos_dir).is_pubg_running()
                })
                .await
                .map_err(|err| format!("检测 PUBG 进程状态失败: {err}"))?
            }
        },
        Err(_) => {
            let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&state.app_root);
            let demos_dir = state
                .snapshot_loaded()
                .ok()
                .and_then(|loaded| loaded.paths.demos_dir);
            tokio::task::spawn_blocking(move || {
                RealSystemEnv::new(ffmpeg_bin, demos_dir).is_pubg_running()
            })
            .await
            .map_err(|err| format!("检测 PUBG 进程状态失败: {err}"))?
        }
    };

    publish_pubg_status(&app, running, true);
    Ok(running)
}

#[tauri::command]
pub async fn check_pubg_replay_setting(
    app: AppHandle,
    state: State<'_, AppState>,
    auto_fix: bool,
    force_insert: Option<bool>,
) -> Result<PubgReplayCheckResult, String> {
    let loaded = state.snapshot_loaded()?;
    let demos_dir = loaded.paths.demos_dir.clone();
    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&state.app_root);
    let force_insert_flag = force_insert.unwrap_or(false);

    // Always scan live PUBG process state right before touching GameUserSettings.ini
    // so we strictly uphold the running-game never-write invariant.
    let (pubg_running, result) = tokio::task::spawn_blocking(move || {
        let running = RealSystemEnv::new(ffmpeg_bin, demos_dir.clone()).is_pubg_running();
        let ini_path = pubg_settings::resolve_default_pubg_settings_path(demos_dir.as_deref());
        let res = pubg_settings::check_and_fix_pubg_replay_on_startup(
            ini_path.as_deref(),
            running,
            auto_fix,
            force_insert_flag,
        );
        (running, res)
    })
    .await
    .map_err(|err| format!("检查 PUBG 回放配置失败: {err}"))?;

    publish_pubg_status(&app, pubg_running, false);

    if let Ok(mut guard) = state.pubg_replay_check.lock() {
        *guard = result.clone();
    }
    if let Ok(mut journal) = state.session_journal.lock() {
        journal.environment.pubg_replay_check = Some(result.clone());
    }

    Ok(result)
}

#[tauri::command]
pub async fn list_obs_audio_devices(state: State<'_, AppState>) -> Result<ObsAudioDevices, String> {
    let (tx, rx) = oneshot::channel();
    state
        .recorder_tx
        .send(RecorderCmd::ListAudioDevices(tx))
        .await
        .map_err(|err| format!("录屏后台服务不可用: {err}"))?;

    match tokio::time::timeout(RECORDER_RPC_TIMEOUT, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("获取 OBS 音频设备列表失败：后台通道已关闭".to_string()),
        Err(_) => Err("获取 OBS 音频设备列表超时，请确认 OBS 已连接".to_string()),
    }
}

#[tauri::command]
pub async fn retry_rough_cut(state: State<'_, AppState>, job_id: String) -> Result<(), String> {
    if job_id.trim().is_empty() {
        return Err("无效的粗剪任务 ID".to_string());
    }
    let (tx, rx) = oneshot::channel();
    state
        .recorder_tx
        .send(RecorderCmd::RetryRoughCut { job_id, reply: tx })
        .await
        .map_err(|err| format!("录屏后台服务不可用: {err}"))?;

    rx.await
        .map_err(|_| "重试粗剪失败：后台任务意外中断".to_string())?
}

#[tauri::command]
pub async fn dismiss_rough_cut_job(
    state: State<'_, AppState>,
    job_id: String,
) -> Result<(), String> {
    if job_id.trim().is_empty() {
        return Err("无效的粗剪任务 ID".to_string());
    }
    let (tx, rx) = oneshot::channel();
    state
        .recorder_tx
        .send(RecorderCmd::DismissRoughCut { job_id, reply: tx })
        .await
        .map_err(|err| format!("录屏后台服务不可用: {err}"))?;

    match tokio::time::timeout(RECORDER_RPC_TIMEOUT, rx).await {
        Ok(Ok(Ok(_))) => Ok(()),
        Ok(Ok(Err(err))) => Err(err),
        Ok(Err(_)) => Err("清除粗剪记录失败：后台通道已关闭".to_string()),
        Err(_) => Err("清除粗剪记录超时".to_string()),
    }
}

#[tauri::command]
pub async fn check_for_updates(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UpdateCheckResult, String> {
    let updater_cfg = state.snapshot_loaded()?.config.updater;
    let result =
        updater::check_for_updates(&state.http_client, &updater_cfg, APP_SEMVER, None, None)
            .await
            .map_err(|err| err.to_string())?;

    if let Ok(mut guard) = state.available_update.lock() {
        *guard = Some(result.clone());
    }
    if result.has_update {
        let _ = app.emit(EVENT_UPDATE_AVAILABLE, &result);
    }

    Ok(result)
}

#[tauri::command]
pub async fn download_and_apply_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if state.force_exiting.load(Ordering::SeqCst) {
        return Err("应用正在退出，无法执行更新".to_string());
    }

    let updater_cfg = state.snapshot_loaded()?.config.updater;
    let update = match state.snapshot_available_update() {
        Some(existing) if existing.has_update => existing,
        _ => {
            let fresh = updater::check_for_updates(
                &state.http_client,
                &updater_cfg,
                APP_SEMVER,
                None,
                None,
            )
            .await
            .map_err(|err| err.to_string())?;
            if let Ok(mut guard) = state.available_update.lock() {
                *guard = Some(fresh.clone());
            }
            if !fresh.has_update {
                return Err("当前已是最新版本，无需更新".to_string());
            }
            fresh
        }
    };

    if !update.can_auto_apply {
        return Err(
            "当前更新缺少独立安装包或 SHA-256 校验和，请点击「浏览器打开 Release 页」手动下载"
                .to_string(),
        );
    }

    let cancel_token = {
        let mut guard = state
            .update_download_cancel
            .lock()
            .map_err(|_| "更新状态锁异常".to_string())?;
        if guard.as_ref().is_some_and(|tok| !tok.is_cancelled()) {
            return Err("已有更新正在下载中，请稍候".to_string());
        }
        let token = CancellationToken::new();
        *guard = Some(token.clone());
        token
    };
    let _download_guard = UpdateDownloadGuard {
        slot: &state.update_download_cancel,
    };

    let app_for_progress = app.clone();
    let total_hint = update.size_bytes.unwrap_or(0);
    let download_res = updater::download_and_verify_update(
        &state.http_client,
        &state.app_root,
        &update,
        &updater_cfg,
        cancel_token.clone(),
        move |progress: UpdateProgress| {
            let _ = app_for_progress.emit(EVENT_UPDATE_PROGRESS, &progress);
        },
    )
    .await;

    let staged_exe_path = match download_res {
        Ok(path) => path,
        Err(AppError::Cancelled) => {
            let _ = app.emit(
                EVENT_UPDATE_PROGRESS,
                &UpdateProgress {
                    downloaded_bytes: 0,
                    total_bytes: total_hint,
                    percent: 0.0,
                    stage: "cancelled".to_string(),
                },
            );
            return Ok(());
        }
        Err(err) => {
            let _ = app.emit(
                EVENT_UPDATE_PROGRESS,
                &UpdateProgress {
                    downloaded_bytes: 0,
                    total_bytes: total_hint,
                    percent: 0.0,
                    stage: "error".to_string(),
                },
            );
            return Err(err.to_string());
        }
    };

    let old_exe_path =
        std::env::current_exe().map_err(|err| format!("无法获取当前主程序路径: {err}"))?;
    let normalized_staged = PathBuf::from(strip_windows_verbatim_prefix(&staged_exe_path));
    let normalized_old = PathBuf::from(strip_windows_verbatim_prefix(&old_exe_path));
    let old_pid = std::process::id();
    let script_path = updater::write_apply_update_script(
        &state.app_root,
        old_pid,
        &normalized_staged,
        &normalized_old,
    )
    .map_err(|err| err.to_string())?;

    if let Ok(mut guard) = state.pending_update_script.lock() {
        *guard = Some(script_path);
    }

    // Delegates force_exiting guard, 4-workload check, window restore, modal emit, or exit.
    request_true_exit(&app, "update");
    Ok(())
}

#[tauri::command]
pub fn cancel_update_download(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(guard) = state.update_download_cancel.lock() {
        if let Some(token) = guard.as_ref() {
            token.cancel();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn confirm_app_exit(
    app: AppHandle,
    _state: State<'_, AppState>,
    reason: Option<String>,
) -> Result<(), String> {
    let resolved_reason = reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("exit");
    execute_graceful_exit(&app, resolved_reason);
    Ok(())
}

#[tauri::command]
pub async fn confirm_exit_cancel_uploads(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    confirm_app_exit(app, state, Some("exit".to_string())).await
}

/// Resolves the portable `obs64.exe` binary path under `obs_root`, checking both the standard
/// `<obs_root>/bin/64bit/obs64.exe` layout and the nested fallback used by `ensure_obs_running`.
pub fn resolve_portable_obs_exe(obs_root: &Path) -> PathBuf {
    let direct = obs_root.join("bin").join("64bit").join("obs64.exe");
    if direct.is_file() {
        return direct;
    }
    let nested = obs_root
        .join("obs-portable")
        .join("bin")
        .join("64bit")
        .join("obs64.exe");
    if nested.is_file() {
        return nested;
    }
    direct
}

#[tauri::command]
pub async fn get_gpu_diagnostics(state: State<'_, AppState>) -> Result<GpuDiagnostics, String> {
    let obs_root = state.app_root.join("obs-portable");
    let obs_exe = resolve_portable_obs_exe(&obs_root);
    let pid = state.managed_obs_pid.load(Ordering::SeqCst);
    let collection = state
        .connected_obs_collection
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let is_managed_portable =
        should_manage_obs_lifecycle((pid != 0).then_some(pid), collection.as_deref())
            && obs_exe.is_file();
    let launched_ms = state.managed_obs_launched_at_ms.load(Ordering::SeqCst);
    let launched_filter = (launched_ms > 0).then_some(launched_ms);

    let (pref_opt, log_info_opt) = tokio::task::spawn_blocking(move || {
        let pref = obs_exe
            .is_file()
            .then(|| gpu_probe::read_obs_gpu_preference(&obs_exe));
        let log_info = (is_managed_portable && obs_root.is_dir())
            .then(|| gpu_probe::parse_latest_obs_log_gpu_info(&obs_root, launched_filter));
        (pref, log_info)
    })
    .await
    .unwrap_or((None, None));

    let updated = {
        let mut guard = state
            .gpu_diagnostics
            .lock()
            .map_err(|_| "显卡诊断状态锁异常".to_string())?;
        if !guard.restart_pending || is_managed_portable {
            guard.is_managed_portable_obs = is_managed_portable;
        }
        if let Some(pref) = pref_opt {
            guard.obs_gpu_preference = pref;
        }
        if let Some(log_info) = log_info_opt {
            if log_info.d3d11_adapter.is_some() {
                guard.obs_actual_d3d11_adapter = log_info.d3d11_adapter;
            }
            if log_info.nvenc_cuda_fallback {
                guard.nvenc_cuda_fallback = true;
            }
        }
        gpu_probe::evaluate_obs_gpu_mismatch(&mut guard);
        guard.clone()
    };

    if let Ok(mut journal) = state.session_journal.lock() {
        journal.environment.gpu_diagnostics = Some(updated.clone());
    }

    Ok(updated)
}

#[tauri::command]
pub async fn set_obs_gpu_preference(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<GpuDiagnostics, String> {
    let obs_root = state.app_root.join("obs-portable");
    let obs_exe = resolve_portable_obs_exe(&obs_root);
    let pid = state.managed_obs_pid.load(Ordering::SeqCst);
    let collection = state
        .connected_obs_collection
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let is_managed_portable =
        should_manage_obs_lifecycle((pid != 0).then_some(pid), collection.as_deref())
            && obs_exe.is_file();

    validate_gpu_preference_request(&mode, is_managed_portable)?;

    let mode_for_write = mode.clone();
    let obs_exe_for_write = obs_exe.clone();
    let new_pref = tokio::task::spawn_blocking(move || {
        gpu_probe::write_obs_gpu_preference(&obs_exe_for_write, &mode_for_write)
    })
    .await
    .map_err(|err| format!("写入显卡偏好任务失败: {err}"))?
    .map_err(|err| err.to_string())?;

    let updated = {
        let mut guard = state
            .gpu_diagnostics
            .lock()
            .map_err(|_| "显卡诊断状态锁异常".to_string())?;
        guard.obs_gpu_preference = new_pref;
        guard.is_managed_portable_obs = true;
        guard.restart_pending = true;
        gpu_probe::evaluate_obs_gpu_mismatch(&mut guard);
        guard.clone()
    };

    if let Ok(mut journal) = state.session_journal.lock() {
        journal.environment.gpu_diagnostics = Some(updated.clone());
        journal.record_obs_event(ObsLifecycleEvent {
            timestamp_ms: current_utc_ms(),
            kind: "gpu_preference_updated".to_string(),
            detail: format!("mode={mode}, preference={new_pref:?}"),
        });
    }

    info!(
        "Updated portable OBS GPU preference (mode={mode}, pref={new_pref:?}); requesting symmetrical managed OBS restart"
    );

    let _ = app.emit(EVENT_GPU_DIAGNOSTICS_UPDATED, &updated);

    if let Err(err) = state.recorder_tx.send(RecorderCmd::RestartManagedObs).await {
        warn!("Failed to request managed OBS restart after GPU preference update: {err}");
    }

    Ok(updated)
}

#[tauri::command]
pub fn get_diagnostic_summary(
    state: State<'_, AppState>,
) -> Result<DiagnosticSummaryPreview, String> {
    Ok(state.snapshot_diagnostic_summary())
}

#[tauri::command]
pub async fn export_diagnostic_zip(
    app: AppHandle,
    state: State<'_, AppState>,
    target_path: Option<String>,
    include_obs_logs: bool,
    reveal_after_export: bool,
) -> Result<DiagnosticExportResult, String> {
    let loaded = state.snapshot_loaded()?;
    let resolved_target = match target_path {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.contains('\0') {
                return Err("诊断包目标路径包含非法空字符".to_string());
            } else {
                Some(PathBuf::from(trimmed))
            }
        }
        None => None,
    };

    let journal_snapshot = state
        .session_journal
        .lock()
        .map(|g| g.clone())
        .map_err(|_| "诊断会话台账锁异常".to_string())?;
    let app_root = state.app_root.clone();
    let cache_dir = loaded.paths.cache_dir.clone();
    let logs_dir = state.logs_dir.clone();
    let config_snapshot = loaded.config.clone();
    let ring_buffer = Arc::clone(&state.tracing_ring);

    let result = tokio::task::spawn_blocking(move || {
        diagnostics::export_diagnostic_zip_archive(DiagnosticExportParams {
            app_root: &app_root,
            cache_dir: &cache_dir,
            logs_dir: &logs_dir,
            target_path: resolved_target.as_deref(),
            include_obs_logs,
            config: &config_snapshot,
            journal: &journal_snapshot,
            ring_buffer: &ring_buffer,
        })
    })
    .await
    .map_err(|err| format!("导出诊断包任务失败: {err}"))?
    .map_err(|err| err.to_string())?;

    let zip_name = Path::new(&result.zip_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("diagnostic.zip")
        .to_string();
    info!(
        "Exported diagnostic ZIP '{}' ({} bytes, {} files, {} anomalies)",
        zip_name,
        result.size_bytes,
        result.included_files.len(),
        result.anomaly_count
    );
    state.record_edit_export_upload(
        "diagnostic",
        "export_zip",
        zip_name,
        format!(
            "size_bytes={}, files={}, anomalies={}, include_obs_logs={}",
            result.size_bytes,
            result.included_files.len(),
            result.anomaly_count,
            include_obs_logs
        ),
        true,
        None,
    );

    if reveal_after_export {
        if let Err(err) = app.opener().reveal_item_in_dir(Path::new(&result.zip_path)) {
            warn!(
                "Failed to reveal exported diagnostic ZIP '{}' in file explorer: {err}",
                result.zip_path
            );
        }
    }

    Ok(result)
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
        let root = std::env::temp_dir().join("pubgautorec-test");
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
            pubg_running: true,
            rough_cut_jobs: vec![],
            pubg_replay_check: PubgReplayCheckResult {
                status: PubgReplayCheckStatus::Enabled,
                ini_path: root
                    .join("GameUserSettings.ini")
                    .to_string_lossy()
                    .into_owned(),
                was_readonly_restored: false,
                message: "已开启".to_string(),
            },
            available_update: None,
            gpu_diagnostics: None,
            diagnostic_summary: None,
        };

        let bs_val = serde_json::to_value(&bootstrap).unwrap();
        assert_eq!(bs_val["app_display_version"], "alpha0.4");
        assert_eq!(bs_val["app_semver"], "0.4.0-alpha.4");
        assert_eq!(bs_val["config"]["plugins"]["ephemeral_auth_on_exit"], false);
        assert!(bs_val["config"]["plugins"]["last_plugin_id"].is_null());
        assert_eq!(
            bs_val["paths"]["plugins_dir"],
            root.join("plugins").to_string_lossy().as_ref()
        );
        assert_eq!(bs_val["obs_state"]["state"], "recording");
        assert_eq!(
            bs_val["obs_state"]["started_at_utc_ms"],
            1_798_460_130_000_i64
        );
        assert_eq!(bs_val["pubg_running"], true);
        assert_eq!(bs_val["pubg_replay_check"]["status"], "enabled");
        assert!(bs_val["available_update"].is_null());
        assert_eq!(bs_val["storage_stats"]["clips_bytes"], 2048);
        assert_eq!(bs_val["warnings"][0], "fallback warning");

        let pubg_evt = PubgStatusPayload { running: true };
        assert_eq!(serde_json::to_value(&pubg_evt).unwrap()["running"], true);

        let req = ExportRequest {
            label: "Erangel_4K".to_string(),
            segments: vec![ExportSegmentInput {
                match_folder: "2026-12-28_20-15-30_Erangel_4K_#3".to_string(),
                clip_id: "clip_01".to_string(),
                trim_start_sec: 12.5,
                trim_end_sec: 48.0,
            }],
            audio_mode: Some(ExportAudioMode::ExcludeMic),
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back: ExportRequest = serde_json::from_str(&req_json).unwrap();
        assert_eq!(req_back, req);

        // Legacy ExportRequest without audio_mode still deserializes with audio_mode = None
        let legacy_req: ExportRequest = serde_json::from_str(
            r#"{"label":"Erangel","segments":[{"match_folder":"m1","clip_id":"clip_01","trim_start_sec":0.0,"trim_end_sec":10.0}]}"#,
        )
        .unwrap();
        assert_eq!(legacy_req.audio_mode, None);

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

        let close_evt = CloseConfirmNeededPayload::from_snapshot(
            &ActiveWorkloadsSnapshot {
                active_uploads: 2,
                is_recording: true,
                active_rough_cuts: false,
                active_export: true,
            },
            "update",
        );
        let close_val = serde_json::to_value(&close_evt).unwrap();
        assert_eq!(close_val["active_count"], 4);
        assert_eq!(close_val["active_uploads"], 2);
        assert_eq!(close_val["is_recording"], true);
        assert_eq!(close_val["active_rough_cuts"], false);
        assert_eq!(close_val["active_export"], true);
        assert_eq!(close_val["reason"], "update");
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
            audio_mode: None,
        };
        let single_out = tmp
            .path()
            .join("exports")
            .join("PUBGAutoRec_2026-12-28_Erangel_4K.mp4");
        let single_meta =
            derive_export_meta(&clips_dir, &single_req, &single_out, 1_798_461_000_000);
        assert_eq!(
            single_meta.file_name,
            "PUBGAutoRec_2026-12-28_Erangel_4K.mp4"
        );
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
            audio_mode: Some(ExportAudioMode::All),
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
        fs::write(
            data_dir.join("settings.json"),
            b"{\"base_url\":\"https://dav\"}",
        )
        .unwrap();
        fs::write(
            secrets_dir.join("credential.json"),
            b"{\"password\":\"secret\"}",
        )
        .unwrap();

        // No-op when staying false or already true
        assert!(!maybe_wipe_secrets_on_ephemeral_transition(
            false,
            false,
            &plugins_dir
        ));
        assert!(secrets_dir.exists());
        assert!(!maybe_wipe_secrets_on_ephemeral_transition(
            true,
            true,
            &plugins_dir
        ));
        assert!(secrets_dir.exists());

        // Transition false -> true wipes secrets while preserving settings.json
        assert!(maybe_wipe_secrets_on_ephemeral_transition(
            false,
            true,
            &plugins_dir
        ));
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

        let (resolved, size) = resolve_upload_file(exported_mp4.to_str().unwrap(), &paths).unwrap();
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
        let resolved =
            resolve_open_target("reveal_file", Some(exported_mp4.to_str().unwrap()), &paths)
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
        assert!(
            resolve_open_target("reveal_file", Some(missing.to_str().unwrap()), &paths).is_err()
        );

        // Directory target rejected (must be a file)
        assert!(resolve_open_target(
            "reveal_file",
            Some(paths.export_dir.to_str().unwrap()),
            &paths
        )
        .is_err());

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
        assert!(secrets
            .session_dir()
            .join("stubborn-upload")
            .join("credential.json")
            .is_file());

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

        assert!(
            terminated >= 1,
            "expected stubborn process to be force-terminated"
        );
        assert_eq!(host.active_process_count(), 0);
        assert_eq!(upload_jobs.active_count(), 0);
        assert!(
            !secrets.session_dir().exists(),
            "ephemeral session dir must be removed"
        );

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
        assert!(secrets
            .session_dir()
            .join("stubborn-qr")
            .join("credential.json")
            .is_file());

        let (cancelled_uploads, cancelled_auth, terminated_procs) =
            shutdown_plugins_and_cleanup_secrets(&upload_jobs, &auth_sessions, &host);

        assert_eq!(cancelled_uploads, 0);
        assert_eq!(cancelled_auth, 1);
        assert_eq!(terminated_procs, 1);
        assert!(auth_token.is_cancelled());
        assert_eq!(host.active_process_count(), 0);
        assert!(
            !secrets.session_dir().exists(),
            "ephemeral session dir must be removed on exit"
        );

        let res = tokio::time::timeout(Duration::from_secs(2), login_handle)
            .await
            .expect("QR login task should finish promptly after RunEvent::Exit termination")
            .unwrap();
        assert!(matches!(res, Err(AppError::Cancelled)));
    }

    #[test]
    fn close_action_decision_respects_tray_mode_force_exit_and_all_four_workloads() {
        assert_eq!(
            decide_window_close_action(true, false, false),
            WindowCloseAction::HideToTray
        );
        assert_eq!(
            decide_window_close_action(true, false, true),
            WindowCloseAction::HideToTray
        );
        assert_eq!(
            decide_window_close_action(false, false, true),
            WindowCloseAction::PromptActiveWorkloads
        );
        assert_eq!(
            decide_window_close_action(false, false, false),
            WindowCloseAction::ExitImmediately
        );
        assert_eq!(
            decide_window_close_action(true, true, true),
            WindowCloseAction::AllowClose
        );
        assert_eq!(
            decide_window_close_action(false, true, true),
            WindowCloseAction::AllowClose
        );

        let idle = ActiveWorkloadsSnapshot::default();
        assert!(!idle.any_active());
        assert_eq!(idle.total_active_count(), 0);

        let recording_snap = ActiveWorkloadsSnapshot {
            active_uploads: 0,
            is_recording: true,
            active_rough_cuts: false,
            active_export: false,
        };
        assert!(recording_snap.any_active());
        assert_eq!(recording_snap.total_active_count(), 1);

        let uploads_snap = ActiveWorkloadsSnapshot {
            active_uploads: 2,
            is_recording: false,
            active_rough_cuts: false,
            active_export: false,
        };
        assert!(uploads_snap.any_active());
        assert_eq!(uploads_snap.total_active_count(), 2);

        let rough_cut_snap = ActiveWorkloadsSnapshot {
            active_uploads: 0,
            is_recording: false,
            active_rough_cuts: true,
            active_export: false,
        };
        assert!(rough_cut_snap.any_active());
        assert_eq!(rough_cut_snap.total_active_count(), 1);

        let export_snap = ActiveWorkloadsSnapshot {
            active_uploads: 0,
            is_recording: false,
            active_rough_cuts: false,
            active_export: true,
        };
        assert!(export_snap.any_active());
        assert_eq!(export_snap.total_active_count(), 1);

        let payload = CloseConfirmNeededPayload::from_snapshot(&recording_snap, "exit");
        assert_eq!(payload.active_count, 1);
        assert_eq!(payload.active_uploads, 0);
        assert!(payload.is_recording);
        assert!(!payload.active_rough_cuts);
        assert!(!payload.active_export);
        assert_eq!(payload.reason, "exit");
    }

    #[test]
    fn external_obs_never_restarted_or_terminated_by_managed_lifecycle() {
        // Review Focus #5: when managed_obs_pid is None/0 OR collection != "PUBGAutoRec",
        // should_manage_obs_lifecycle(...) returns false.
        assert!(should_manage_obs_lifecycle(
            Some(1234),
            Some(OBS_SCENE_COLLECTION_NAME)
        ));
        assert!(!should_manage_obs_lifecycle(
            None,
            Some(OBS_SCENE_COLLECTION_NAME)
        ));
        assert!(!should_manage_obs_lifecycle(
            Some(0),
            Some(OBS_SCENE_COLLECTION_NAME)
        ));
        assert!(!should_manage_obs_lifecycle(
            Some(1234),
            Some("MyCustomStreamScene")
        ));
        assert!(!should_manage_obs_lifecycle(Some(1234), None));
        assert!(!should_manage_obs_lifecycle(None, None));
    }

    #[test]
    fn export_job_registry_tracks_active_count_and_cancel_all() {
        let registry = ExportJobRegistry::new();
        assert_eq!(registry.active_count(), 0);
        assert_eq!(registry.cancel_all(), 0);

        let tok_a = registry.register("exp-a".to_string());
        let tok_b = registry.register("exp-b".to_string());
        assert_eq!(registry.active_count(), 2);
        assert!(!tok_a.is_cancelled());
        assert!(!tok_b.is_cancelled());

        assert_eq!(registry.cancel_all(), 2);
        assert!(tok_a.is_cancelled());
        assert!(tok_b.is_cancelled());

        registry.remove("exp-a");
        assert_eq!(registry.active_count(), 1);
        registry.remove("exp-b");
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn lookup_manifest_audio_tracks_reads_persisted_counts_cross_platform() {
        let tmp = TempDirGuard::new("pubg_manifest_audio");
        let clips_dir = tmp.path().join("clips");
        let folder = "2026-12-28_20-15-30_Erangel_4K_#1";
        fs::create_dir_all(clips_dir.join(folder)).unwrap();

        let manifest = MatchManifest {
            schema_version: 1,
            match_id: "m-audio".to_string(),
            folder_name: folder.to_string(),
            started_at_ms: 1_798_460_130_000,
            map_raw: "Baltic_Main".to_string(),
            map_name: "Erangel".to_string(),
            mode: "squad".to_string(),
            player_name: "Tester".to_string(),
            kills: 4,
            rank: Some(1),
            match_duration_sec: 1200.0,
            clips: vec![library::MatchClip {
                id: "clip_01".to_string(),
                file: "clip_01.mp4".to_string(),
                match_start_sec: 0.0,
                match_end_sec: 30.0,
                duration_sec: 30.0,
                trim_start_sec: 2.0,
                trim_end_sec: 28.0,
                selected: true,
                favorite: false,
                events: vec![],
                audio_track_count: 4,
                audio_track_labels: vec![
                    "full_mix".to_string(),
                    "desktop_only".to_string(),
                    "mic_only".to_string(),
                    "game_only".to_string(),
                ],
            }],
        };
        library::write_match_manifest(&clips_dir.join(folder), &manifest).unwrap();

        let counts = lookup_manifest_audio_tracks(
            &clips_dir,
            &[
                (folder.to_string(), "clip_01".to_string(), 2.0, 28.0),
                (folder.to_string(), "clip_missing".to_string(), 0.0, 10.0),
            ],
        );
        assert_eq!(counts, vec![Some(4), None]);
    }

    #[test]
    fn plan_apply_update_cmd_uses_app_root_cwd_and_relative_updates_script() {
        let app_root = std::env::temp_dir().join("网吧 录屏 (1) & 100%");
        let script = app_root.join("updates").join("apply_update.cmd");

        let (cwd, arg) = plan_apply_update_cmd(&script);
        assert_eq!(cwd, Some(app_root));
        assert_eq!(
            arg,
            Path::new("updates")
                .join("apply_update.cmd")
                .into_os_string()
        );

        // Unsafe parent folder name falls back to parent CWD + bare safe filename
        let weird_parent = std::env::temp_dir().join("dir with space & (1)");
        let weird_script = weird_parent.join("apply_update.cmd");
        let (cwd2, arg2) = plan_apply_update_cmd(&weird_script);
        assert_eq!(cwd2, Some(weird_parent));
        assert_eq!(arg2, std::ffi::OsString::from("apply_update.cmd"));
    }

    #[test]
    fn try_register_export_job_rejects_atomically_when_force_exiting() {
        let export_jobs = ExportJobRegistry::new();
        let force_exiting = AtomicBool::new(false);

        let tok = try_register_export_job(&export_jobs, &force_exiting, "exp-1".to_string())
            .expect("export registration succeeds when not exiting");
        assert!(!tok.is_cancelled());
        assert_eq!(export_jobs.active_count(), 1);

        force_exiting.store(true, Ordering::SeqCst);
        let err =
            try_register_export_job(&export_jobs, &force_exiting, "exp-2".to_string()).unwrap_err();
        assert!(err.contains("退出"));
        assert!(!export_jobs.contains("exp-2"));
        assert_eq!(export_jobs.active_count(), 1);
    }

    #[test]
    fn bootstrap_state_serializes_alpha04_gpu_and_diagnostic_fields() {
        let root = std::env::temp_dir().join("pubgautorec-alpha04-test");
        let gpu = gpu_probe::GpuDiagnostics {
            is_hybrid_laptop: true,
            selected_encoder: obs_controller::ObsEncoder::JimNvenc,
            selected_encoder_id: "jim_nvenc".to_string(),
            ..Default::default()
        };
        let diag_preview = diagnostics::DiagnosticSummaryPreview {
            segment_count: 2,
            total_recorded_sec: 125.0,
            rough_cut_matches: 1,
            rough_cut_clips: 6,
            export_count: 1,
            anomaly_count: 0,
            anomalies: vec![],
            obs_logs_available: true,
        };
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
            warnings: vec![],
            matches: vec![],
            montage_draft: MontageDraft::default(),
            storage_stats: StorageStats {
                cache_bytes: 0,
                clips_bytes: 0,
                exports_bytes: 0,
            },
            obs_state: ObsConnectionState::Idle,
            pubg_running: false,
            rough_cut_jobs: vec![],
            pubg_replay_check: PubgReplayCheckResult {
                status: PubgReplayCheckStatus::Enabled,
                ini_path: String::new(),
                was_readonly_restored: false,
                message: String::new(),
            },
            available_update: None,
            gpu_diagnostics: Some(gpu),
            diagnostic_summary: Some(diag_preview),
        };
        let bs_val = serde_json::to_value(&bootstrap).unwrap();
        assert_eq!(
            (&bs_val["app_display_version"], &bs_val["app_semver"]),
            (
                &serde_json::json!("alpha0.4"),
                &serde_json::json!("0.4.0-alpha.4")
            )
        );
        assert_eq!(
            (
                &bs_val["gpu_diagnostics"]["is_hybrid_laptop"],
                &bs_val["gpu_diagnostics"]["selected_encoder_id"],
                &bs_val["diagnostic_summary"]["segment_count"],
            ),
            (
                &serde_json::json!(true),
                &serde_json::json!("jim_nvenc"),
                &serde_json::json!(2),
            )
        );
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
        assert_eq!(
            decide_missing_wgc_source_action(Some(1234), Some(OBS_SCENE_COLLECTION_NAME)),
            MissingWgcAction::RestartManagedObs
        );
        assert_eq!(
            decide_missing_wgc_source_action(None, Some(OBS_SCENE_COLLECTION_NAME)),
            MissingWgcAction::WarnExternalObs
        );
        assert_eq!(
            decide_missing_wgc_source_action(Some(0), Some(OBS_SCENE_COLLECTION_NAME)),
            MissingWgcAction::WarnExternalObs
        );
        assert_eq!(
            decide_missing_wgc_source_action(Some(1234), Some("ExternalStreamScenes")),
            MissingWgcAction::WarnExternalObs
        );
    }

    #[test]
    fn export_diagnostic_zip_allows_user_selected_path_outside_app_root() {
        let app_dir = TempDirGuard::new("pubg_diag_app");
        let desktop_dir = TempDirGuard::new("pubg_diag_desktop");
        let custom_zip = desktop_dir
            .path()
            .join("PUBGAutoRec-diag-20261229-120000.zip");
        let res = diagnostics::export_diagnostic_zip_archive(DiagnosticExportParams {
            app_root: app_dir.path(),
            cache_dir: &app_dir.path().join("cache"),
            logs_dir: &app_dir.path().join("logs"),
            target_path: Some(&custom_zip),
            include_obs_logs: false,
            config: &AppConfig::default(),
            journal: &SessionJournal::default(),
            ring_buffer: &TracingRingBuffer::new(),
        })
        .unwrap();
        assert_eq!(PathBuf::from(&res.zip_path), custom_zip);
        assert!(custom_zip.is_file());
    }
}
