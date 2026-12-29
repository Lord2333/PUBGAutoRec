pub mod commands;
pub mod tray;

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pubgautorec_core::config::{self, AppConfig, CaptureMode, LoadedConfig, ResolvedPaths};
use pubgautorec_core::diagnostics::{
    FaultTolerantLogWriter, ObsLifecycleEvent, RollingCrashLogFile, SessionJournal,
    TracingRingBuffer,
};
use pubgautorec_core::ffmpeg;
use pubgautorec_core::gpu_probe::{self, GpuDiagnostics};
use pubgautorec_core::obs_controller::{
    self, DisplaySize, ObsAudioDevices, ObsClient, ObsConnectionState, ObsEncoder, ObsStats,
    ObsWsClient, MISSING_WINDOW_CAPTURE_ERR_PREFIX, OBS_DESKTOP_AUDIO_NAME, OBS_GAME_CAPTURE_NAME,
    OBS_MIC_INPUT_NAME, OBS_SCENE_COLLECTION_NAME,
};
use pubgautorec_core::plugins::SecretDirManager;
use pubgautorec_core::pubg_settings;
use pubgautorec_core::recorder_loop::{
    RealSystemEnv, RecorderCoordinator, RecorderEvent, SystemEnv,
};
use pubgautorec_core::rough_cut_queue::RoughCutQueueStore;
use pubgautorec_core::updater::{self, CLEANUP_OLD_FLAG};
use pubgautorec_core::{AppError, APP_DISPLAY_VERSION, APP_SEMVER};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{broadcast, mpsc};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use tracing_subscriber::EnvFilter;

use crate::commands::{
    decide_missing_wgc_source_action, decide_window_close_action, publish_pubg_status,
    should_manage_obs_lifecycle, AppState, ManualMarkPayload, MissingWgcAction, RecorderCmd,
    WindowCloseAction, EVENT_APP_WARNING, EVENT_GPU_DIAGNOSTICS_UPDATED, EVENT_MANUAL_MARK,
    EVENT_MATCH_PROCESSED, EVENT_OBS_STATUS, EVENT_PUBG_REPLAY_ALERT, EVENT_ROUGH_CUT_STATUS,
    EVENT_UPDATE_AVAILABLE,
};

const RECORDER_TICK_INTERVAL: Duration = Duration::from_secs(2);
const OBS_RECONNECT_INTERVAL: Duration = Duration::from_secs(5);
const OBS_LAUNCH_SETTLE_DELAY: Duration = Duration::from_millis(1500);
const OBS_PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const OBS_LAUNCH_COOLDOWN: Duration = Duration::from_secs(15);
const OBS_HEALTH_CHECK_EVERY_TICKS: u32 = 5;
const OBS_RESTART_TERMINATE_TIMEOUT: Duration = Duration::from_secs(5);
const CLEANUP_OLD_MAX_ATTEMPTS: usize = 10;
const CLEANUP_OLD_RETRY_DELAY: Duration = Duration::from_millis(500);

const SOFTWARE_X264_FALLBACK_WARNING: &str =
    "未检测到可用硬件编码器，当前使用 CPU 软编，高分辨率下可能影响帧率";
const EXTERNAL_OBS_MISSING_WGC_WARNING: &str =
    "当前连接的外部 OBS 场景缺少「PUBG Window Capture (WGC)」源，请重启 OBS 或重新导入 PUBGAutoRec 场景后再切换至 WGC 模式";
const MANAGED_OBS_MISSING_WGC_FALLBACK_WARNING: &str =
    "便携版 OBS 重启后场景仍缺少「PUBG Window Capture (WGC)」源，请检查便携 OBS 安装完整性或切换其他捕获模式";
const DEFERRED_GPU_PREF_RESTART_WARNING: &str =
    "显卡偏好已更新，将在本局录屏结束后自动重启便携 OBS 生效";

struct FaultTolerantMakeWriter {
    ring: Arc<TracingRingBuffer>,
    crash_file: Arc<RollingCrashLogFile>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for FaultTolerantMakeWriter {
    type Writer = FaultTolerantLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        FaultTolerantLogWriter::new(
            Arc::clone(&self.ring),
            Arc::clone(&self.crash_file),
            Some(Box::new(std::io::stdout())),
        )
    }
}

fn init_tracing(app_root: &Path) -> (Arc<TracingRingBuffer>, PathBuf) {
    let logs_dir = app_root.join("logs");
    let ring = Arc::new(TracingRingBuffer::new());
    let crash_file = Arc::new(RollingCrashLogFile::init_at(&logs_dir));
    let make_writer = FaultTolerantMakeWriter {
        ring: Arc::clone(&ring),
        crash_file,
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,pubgautorec_core=debug,pubgautorec_lib=debug"));
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter(filter)
        .with_writer(make_writer)
        .try_init();
    (ring, logs_dir)
}

/// Parses `--cleanup-old <path>` (or `--cleanup-old=<path>`) from process command-line arguments.
pub fn parse_cleanup_old_arg<I, S>(args: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let arg_os = arg.as_ref();
        if arg_os == OsStr::new(CLEANUP_OLD_FLAG) {
            if let Some(next_arg) = iter.next() {
                let path = PathBuf::from(next_arg.as_ref());
                if !path.as_os_str().is_empty() {
                    return Some(path);
                }
            }
            return None;
        }
        if let Some(s) = arg_os.to_str() {
            if let Some(rest) = s.strip_prefix(&format!("{CLEANUP_OLD_FLAG}=")) {
                let trimmed = rest.trim();
                if !trimmed.is_empty() {
                    return Some(PathBuf::from(trimmed));
                }
            }
        }
    }
    None
}

fn load_startup_config(app_root: &Path) -> LoadedConfig {
    match config::load_or_init_config(app_root) {
        Ok(loaded) => loaded,
        Err(err) => {
            warn!("Failed to load portable config.json; falling back to defaults: {err}");
            let mut fallback_cfg = AppConfig::default();
            let (paths, mut warnings) = config::resolve_paths(app_root, &mut fallback_cfg)
                .unwrap_or_else(|resolve_err| {
                    warn!("Fallback path resolution failed: {resolve_err}");
                    (
                        ResolvedPaths {
                            app_root: app_root.to_path_buf(),
                            cache_dir: app_root.join("cache"),
                            clips_dir: app_root.join("clips"),
                            export_dir: app_root.join("exports"),
                            plugins_dir: app_root.join("plugins"),
                            demos_dir: None,
                            watermark_image: None,
                        },
                        vec![],
                    )
                });
            warnings.insert(
                0,
                format!("读取 config.json 失败（{err}），已使用默认便携配置启动"),
            );
            LoadedConfig {
                config: fallback_cfg,
                paths,
                warnings,
            }
        }
    }
}

fn detect_primary_display_size(app: &AppHandle) -> DisplaySize {
    if let Ok(Some(monitor)) = app.primary_monitor() {
        let size = monitor.size();
        if size.width > 0 && size.height > 0 {
            return DisplaySize {
                width: size.width,
                height: size.height,
            };
        }
    }
    DisplaySize {
        width: 1920,
        height: 1080,
    }
}

fn record_obs_lifecycle_event(
    session_journal: &Arc<Mutex<SessionJournal>>,
    kind: &str,
    detail: impl Into<String>,
) {
    if let Ok(mut journal) = session_journal.lock() {
        journal.record_obs_event(ObsLifecycleEvent {
            timestamp_ms: commands::current_utc_ms(),
            kind: kind.to_string(),
            detail: detail.into(),
        });
    }
}

fn publish_obs_state(app: &AppHandle, next_state: ObsConnectionState) {
    if let Some(app_state) = app.try_state::<AppState>() {
        if let Ok(mut guard) = app_state.obs_state.lock() {
            if *guard == next_state {
                return;
            }
            *guard = next_state.clone();
        }
    }
    let _ = app.emit(EVENT_OBS_STATUS, &next_state);
    tray::sync_tray_state(app);
}

fn forward_recorder_event(app: &AppHandle, event: RecorderEvent) {
    match event {
        RecorderEvent::ObsStateChanged(state) => {
            publish_obs_state(app, state);
        }
        RecorderEvent::PubgStatusChanged(running) => {
            publish_pubg_status(app, running, false);
        }
        RecorderEvent::MatchProcessed(manifest) => {
            let _ = app.emit(EVENT_MATCH_PROCESSED, &manifest);
        }
        RecorderEvent::RoughCutJobUpdated(job) => {
            let _ = app.emit(EVENT_ROUGH_CUT_STATUS, &job);
        }
        RecorderEvent::PubgReplayCheckAlert(result) => {
            if let Some(state) = app.try_state::<AppState>() {
                if let Ok(mut guard) = state.pubg_replay_check.lock() {
                    *guard = result.clone();
                }
                if let Ok(mut journal) = state.session_journal.lock() {
                    journal.environment.pubg_replay_check = Some(result.clone());
                }
            }
            let _ = app.emit(EVENT_PUBG_REPLAY_ALERT, &result);
        }
        RecorderEvent::ManualMarkAdded { timestamp_ms } => {
            let _ = app.emit(EVENT_MANUAL_MARK, &ManualMarkPayload { timestamp_ms });
        }
        RecorderEvent::Warning(message) => {
            warn!("Recorder warning: {message}");
            let _ = app.emit(EVENT_APP_WARNING, &message);
        }
        RecorderEvent::Error(message) => {
            warn!("Recorder error: {message}");
            let _ = app.emit(EVENT_APP_WARNING, &message);
        }
    }
}

fn sync_portable_obs_if_present(
    obs_root: &Path,
    display_size: DisplaySize,
    config: &AppConfig,
    encoder: ObsEncoder,
    cache_dir: &Path,
    is_hybrid_laptop: bool,
) {
    if !obs_root.exists() {
        return;
    }
    if let Err(err) = obs_controller::sync_obs_portable_config(
        obs_root,
        display_size,
        config,
        encoder,
        cache_dir,
        is_hybrid_laptop,
    ) {
        warn!(
            "Failed to sync portable OBS config at '{}': {err}",
            obs_root.display()
        );
    }
}

/// Offline `ObsClient` stub used only so `retry_rough_cut` works cleanly even when OBS is disconnected.
struct DisconnectedObsClient;

impl ObsClient for DisconnectedObsClient {
    fn set_record_directory<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _dir: &'life1 Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn set_mic_muted<'life0, 'async_trait>(
        &'life0 self,
        _muted: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn start_record<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<i64, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn stop_record<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn is_recording<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<bool, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn current_scene_collection<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<String, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn list_audio_devices<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<ObsAudioDevices, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn set_audio_device<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _input_name: &'life1 str,
        _device_id: &'life2 str,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn apply_capture_mode<'life0, 'async_trait>(
        &'life0 self,
        _mode: CaptureMode,
        _is_hybrid_laptop: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn discover_pubg_window<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _input_name: &'life1 str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn sync_pubg_window_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _window_id: &'life1 str,
        _has_pubg_audio_track: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn discover_primary_monitor_id<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn sync_display_capture_monitor<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _monitor_id: &'life1 str,
        _is_hybrid_laptop: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }

    fn get_stats<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<ObsStats, AppError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(AppError::Obs("OBS 未连接".to_string())) })
    }
}

#[derive(Debug, Default)]
struct ObsWarningDeduper {
    last_emitted: Option<String>,
}

impl ObsWarningDeduper {
    fn should_emit(&mut self, message: &str) -> bool {
        if self.last_emitted.as_deref() == Some(message) {
            return false;
        }
        self.last_emitted = Some(message.to_string());
        true
    }

    fn reset(&mut self) {
        self.last_emitted = None;
    }
}

async fn is_obs_ws_port_reachable(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            OBS_PORT_PROBE_TIMEOUT,
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

fn should_launch_obs(
    port_reachable: bool,
    last_launch_at: Option<tokio::time::Instant>,
    now: tokio::time::Instant,
    cooldown: Duration,
) -> bool {
    if port_reachable {
        return false;
    }
    match last_launch_at {
        Some(prev) => now.saturating_duration_since(prev) >= cooldown,
        None => true,
    }
}

fn cancel_window_discovery(slot: &mut Option<(CancellationToken, tokio::task::JoinHandle<()>)>) {
    if let Some((token, handle)) = slot.take() {
        token.cancel();
        handle.abort();
    }
}

fn spawn_pubg_window_discovery_retry(
    ws_client: Arc<ObsWsClient>,
    session_journal: Arc<Mutex<SessionJournal>>,
    has_pubg_audio_track: bool,
) -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let cancel = CancellationToken::new();
    let cancel_child = cancel.clone();
    let handle = tokio::spawn(async move {
        // Cumulative offsets from trigger: 3s, 8s (+5s), 15s (+7s).
        const RELATIVE_DELAYS: [Duration; 3] = [
            Duration::from_secs(3),
            Duration::from_secs(5),
            Duration::from_secs(7),
        ];

        for (idx, delay) in RELATIVE_DELAYS.into_iter().enumerate() {
            tokio::select! {
                _ = cancel_child.cancelled() => {
                    debug!("Cancelled debounced PUBG window discovery retry task");
                    return;
                }
                _ = tokio::time::sleep(delay) => {}
            }
            if cancel_child.is_cancelled() {
                return;
            }

            match ws_client.discover_pubg_window(OBS_GAME_CAPTURE_NAME).await {
                Ok(Some(window_id)) => {
                    info!(
                        "Dynamic PUBG window discovery hit on attempt {}: {}",
                        idx + 1,
                        window_id
                    );
                    if let Err(err) = ws_client
                        .sync_pubg_window_target(&window_id, has_pubg_audio_track)
                        .await
                    {
                        warn!("Failed to sync discovered PUBG window target: {err}");
                        record_obs_lifecycle_event(
                            &session_journal,
                            "discover_pubg_window_sync_error",
                            format!("attempt={} window={} err={err}", idx + 1, window_id),
                        );
                    } else {
                        record_obs_lifecycle_event(
                            &session_journal,
                            "discover_pubg_window",
                            format!("attempt={} matched={}", idx + 1, window_id),
                        );
                    }
                    return;
                }
                Ok(None) => {
                    debug!(
                        "Dynamic PUBG window discovery attempt {} did not find UnrealWindow yet",
                        idx + 1
                    );
                }
                Err(err) => {
                    warn!(
                        "Dynamic PUBG window discovery attempt {} failed: {err}",
                        idx + 1
                    );
                }
            }
        }

        record_obs_lifecycle_event(
            &session_journal,
            "discover_pubg_window",
            "exhausted_retries_3s_8s_15s",
        );
    });
    (cancel, handle)
}

async fn maybe_launch_portable_obs(
    obs_root: &Path,
    ws_port: u16,
    managed_obs_pid: &AtomicU32,
    managed_obs_launched_at_ms: &AtomicI64,
    session_journal: &Arc<Mutex<SessionJournal>>,
    last_launch_at: &mut Option<tokio::time::Instant>,
) -> bool {
    let port_reachable = is_obs_ws_port_reachable(ws_port).await;
    let now = tokio::time::Instant::now();
    if !should_launch_obs(port_reachable, *last_launch_at, now, OBS_LAUNCH_COOLDOWN) {
        debug!(
            "Skipping portable OBS launch (port_reachable={port_reachable}, cooldown_active={})",
            last_launch_at
                .is_some_and(|prev| now.saturating_duration_since(prev) < OBS_LAUNCH_COOLDOWN)
        );
        return false;
    }

    // Capture launch timestamp immediately before spawning obs64.exe so post-launch
    // Optimus/D3D11 log inspection strictly filters out stale pre-launch OBS logs.
    let pre_launch_ms = commands::current_utc_ms();

    match obs_controller::ensure_obs_running(obs_root) {
        Ok(Some(pid)) => {
            managed_obs_launched_at_ms.store(pre_launch_ms, Ordering::SeqCst);
            managed_obs_pid.store(pid, Ordering::SeqCst);
            *last_launch_at = Some(tokio::time::Instant::now());
            info!("Launched managed portable OBS (pid={pid}); waiting for WebSocket server");
            record_obs_lifecycle_event(
                session_journal,
                "launched_managed_obs",
                format!("pid={pid}, ws_port={ws_port}"),
            );
            true
        }
        Ok(None) => {
            debug!("Portable OBS binary not launched automatically on this host");
            false
        }
        Err(err) => {
            warn!("Failed to launch portable OBS: {err}");
            record_obs_lifecycle_event(
                session_journal,
                "launch_managed_obs_error",
                format!("ws_port={ws_port}, err={err}"),
            );
            false
        }
    }
}

async fn scan_pubg_running(env: &Arc<RealSystemEnv>) -> bool {
    let env_clone = Arc::clone(env);
    tokio::task::spawn_blocking(move || env_clone.is_pubg_running())
        .await
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
async fn run_offline_rough_cut_retry(
    app: &AppHandle,
    env: &Arc<RealSystemEnv>,
    config: &AppConfig,
    paths: &ResolvedPaths,
    rough_cut_queue: &Arc<Mutex<RoughCutQueueStore>>,
    session_journal: &Arc<Mutex<SessionJournal>>,
    obs_encoder: ObsEncoder,
    job_id: &str,
) -> Result<(), String> {
    let (event_tx, mut event_rx) = broadcast::channel::<RecorderEvent>(128);
    let app_for_events = app.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match event_rx.recv().await {
                Ok(ev) => forward_recorder_event(&app_for_events, ev),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!("Offline retry event receiver lagged by {skipped} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let result = {
        let mut temp_coord = RecorderCoordinator::with_journal(
            Arc::new(DisconnectedObsClient),
            Arc::clone(env),
            config.clone(),
            paths.clone(),
            Arc::clone(rough_cut_queue),
            Arc::clone(session_journal),
            event_tx,
        );
        temp_coord.set_active_encoder(obs_encoder);
        temp_coord
            .retry_rough_cut_job(job_id)
            .await
            .map_err(|err| err.to_string())
    };
    let _ = forwarder.await;
    result
}

fn spawn_event_forwarder(
    app: AppHandle,
    mut event_rx: broadcast::Receiver<RecorderEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match event_rx.recv().await {
                Ok(ev) => forward_recorder_event(&app, ev),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!("Recorder event receiver lagged by {skipped} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

enum ReconnectWaitOutcome {
    RetryNow,
    Shutdown,
}

#[allow(clippy::too_many_arguments)]
async fn wait_before_obs_reconnect(
    app: &AppHandle,
    obs_root: &Path,
    display_size: DisplaySize,
    obs_encoder: ObsEncoder,
    is_hybrid_laptop: bool,
    env: &Arc<RealSystemEnv>,
    rough_cut_queue: &Arc<Mutex<RoughCutQueueStore>>,
    session_journal: &Arc<Mutex<SessionJournal>>,
    managed_obs_pid: &Arc<AtomicU32>,
    managed_obs_launched_at_ms: &Arc<AtomicI64>,
    connected_obs_collection: &Arc<Mutex<Option<String>>>,
    cmd_rx: &mut mpsc::Receiver<RecorderCmd>,
    current_config: &mut AppConfig,
    current_paths: &mut ResolvedPaths,
    logged_disconnect_once: &mut bool,
    pending_toggle_after_connect: &mut bool,
    pending_obs_restart: &mut bool,
    last_obs_launch_at: &mut Option<tokio::time::Instant>,
    warning_deduper: &mut ObsWarningDeduper,
) -> ReconnectWaitOutcome {
    let sleep = tokio::time::sleep(OBS_RECONNECT_INTERVAL);
    tokio::pin!(sleep);
    let mut pubg_poll = tokio::time::interval(RECORDER_TICK_INTERVAL);
    pubg_poll.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = &mut sleep => {
                return ReconnectWaitOutcome::RetryNow;
            }
            _ = pubg_poll.tick() => {
                let running = scan_pubg_running(env).await;
                publish_pubg_status(app, running, false);
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    None => {
                        info!("Recorder command channel closed; stopping recorder task");
                        return ReconnectWaitOutcome::Shutdown;
                    }
                    Some(RecorderCmd::StopRecordingForExit(reply)) => {
                        let _ = reply.send(());
                        return ReconnectWaitOutcome::Shutdown;
                    }
                    Some(RecorderCmd::UpdateConfig { config, paths }) => {
                        *current_config = *config;
                        *current_paths = *paths;
                        env.set_demos_dir(current_paths.demos_dir.clone());
                        *logged_disconnect_once = false;
                        warning_deduper.reset();

                        // Only write portable OBS disk files when OBS is confirmed NOT running.
                        if managed_obs_pid.load(Ordering::SeqCst) == 0
                            && !is_obs_ws_port_reachable(current_config.obs_ws_port).await
                        {
                            sync_portable_obs_if_present(
                                obs_root,
                                display_size,
                                current_config,
                                obs_encoder,
                                &current_paths.cache_dir,
                                is_hybrid_laptop,
                            );
                        }
                        return ReconnectWaitOutcome::RetryNow;
                    }
                    Some(RecorderCmd::ToggleManualRecording) => {
                        *logged_disconnect_once = false;
                        if managed_obs_pid.load(Ordering::SeqCst) == 0
                            && !is_obs_ws_port_reachable(current_config.obs_ws_port).await
                        {
                            sync_portable_obs_if_present(
                                obs_root,
                                display_size,
                                current_config,
                                obs_encoder,
                                &current_paths.cache_dir,
                                is_hybrid_laptop,
                            );
                        }
                        if maybe_launch_portable_obs(
                            obs_root,
                            current_config.obs_ws_port,
                            managed_obs_pid,
                            managed_obs_launched_at_ms,
                            session_journal,
                            last_obs_launch_at,
                        )
                        .await
                        {
                            tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
                        }
                        *pending_toggle_after_connect = true;
                        return ReconnectWaitOutcome::RetryNow;
                    }
                    Some(RecorderCmd::RestartManagedObs) => {
                        let rough_cut_busy = rough_cut_queue
                            .lock()
                            .map(|q| q.has_active())
                            .unwrap_or(false);
                        if rough_cut_busy {
                            *pending_obs_restart = true;
                            record_obs_lifecycle_event(
                                session_journal,
                                "restart_deferred",
                                "reconnect_wait_rough_cut_active",
                            );
                            let _ = app.emit(EVENT_APP_WARNING, DEFERRED_GPU_PREF_RESTART_WARNING);
                            continue;
                        }

                        let pid = managed_obs_pid.load(Ordering::SeqCst);
                        let collection = connected_obs_collection
                            .lock()
                            .ok()
                            .and_then(|g| g.clone());
                        if should_manage_obs_lifecycle(
                            (pid != 0).then_some(pid),
                            collection.as_deref(),
                        ) {
                            let exited = tokio::task::spawn_blocking(move || {
                                obs_controller::terminate_managed_obs(
                                    pid,
                                    OBS_RESTART_TERMINATE_TIMEOUT,
                                )
                            })
                            .await
                            .unwrap_or(false);

                            if exited {
                                managed_obs_pid.store(0, Ordering::SeqCst);
                                managed_obs_launched_at_ms.store(0, Ordering::SeqCst);
                                if let Ok(mut guard) = connected_obs_collection.lock() {
                                    *guard = None;
                                }
                                *last_obs_launch_at = None;
                                *logged_disconnect_once = false;
                                sync_portable_obs_if_present(
                                    obs_root,
                                    display_size,
                                    current_config,
                                    obs_encoder,
                                    &current_paths.cache_dir,
                                    is_hybrid_laptop,
                                );
                                if maybe_launch_portable_obs(
                                    obs_root,
                                    current_config.obs_ws_port,
                                    managed_obs_pid,
                                    managed_obs_launched_at_ms,
                                    session_journal,
                                    last_obs_launch_at,
                                )
                                .await
                                {
                                    tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
                                }
                                return ReconnectWaitOutcome::RetryNow;
                            }

                            warn!(
                                "Managed portable OBS (pid={pid}) did not exit during reconnect-wait restart"
                            );
                            let _ = app.emit(
                                EVENT_APP_WARNING,
                                "便携版 OBS 未在预期时间内关闭，已跳过配置覆写与重启；请稍后手动重启软件生效",
                            );
                        } else if pid == 0
                            && !is_obs_ws_port_reachable(current_config.obs_ws_port).await
                        {
                            *last_obs_launch_at = None;
                            *logged_disconnect_once = false;
                            sync_portable_obs_if_present(
                                obs_root,
                                display_size,
                                current_config,
                                obs_encoder,
                                &current_paths.cache_dir,
                                is_hybrid_laptop,
                            );
                            if maybe_launch_portable_obs(
                                obs_root,
                                current_config.obs_ws_port,
                                managed_obs_pid,
                                managed_obs_launched_at_ms,
                                session_journal,
                                last_obs_launch_at,
                            )
                            .await
                            {
                                tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
                            }
                            return ReconnectWaitOutcome::RetryNow;
                        } else if pid != 0 {
                            *pending_obs_restart = true;
                            *logged_disconnect_once = false;
                            return ReconnectWaitOutcome::RetryNow;
                        } else {
                            warn!(
                                "Ignoring RestartManagedObs during reconnect wait: external OBS detected"
                            );
                        }
                    }
                    Some(RecorderCmd::TriggerManualMark) => {
                        let _ = app.emit(
                            EVENT_APP_WARNING,
                            "OBS 未连接，无法记录手动标记",
                        );
                    }
                    Some(RecorderCmd::CheckPubgStatus(reply)) => {
                        let running = scan_pubg_running(env).await;
                        publish_pubg_status(app, running, true);
                        let _ = reply.send(running);
                    }
                    Some(RecorderCmd::ListAudioDevices(reply)) => {
                        let _ = reply.send(Err(
                            "OBS 未连接，无法获取音频设备列表（请先启动并连接 OBS）".to_string(),
                        ));
                    }
                    Some(RecorderCmd::RetryRoughCut { job_id, reply }) => {
                        let res = run_offline_rough_cut_retry(
                            app,
                            env,
                            current_config,
                            current_paths,
                            rough_cut_queue,
                            session_journal,
                            obs_encoder,
                            &job_id,
                        )
                        .await;
                        let _ = reply.send(res);
                    }
                    Some(RecorderCmd::DismissRoughCut { job_id, reply }) => {
                        let res = rough_cut_queue
                            .lock()
                            .map_err(|_| "粗剪队列状态锁异常".to_string())
                            .and_then(|mut q| q.dismiss(&job_id).map_err(|e| e.to_string()));
                        let _ = reply.send(res);
                    }
                }
            }
        }
    }
}

/// Applies non-structural OBS WebSocket settings hot.
/// Returns `true` if switching to `WindowWgc` on managed portable OBS discovered a missing
/// `PUBG Window Capture` source and requires a managed OBS restart.
#[allow(clippy::too_many_arguments)]
async fn apply_hot_obs_ws_settings(
    app: &AppHandle,
    ws_client: &ObsWsClient,
    prev_config: &AppConfig,
    prev_paths: &ResolvedPaths,
    next_config: &AppConfig,
    next_paths: &ResolvedPaths,
    is_managed_collection: bool,
    is_hybrid_laptop: bool,
    managed_obs_pid: &AtomicU32,
    current_collection: Option<&str>,
    session_journal: &Arc<Mutex<SessionJournal>>,
) -> bool {
    let mut needs_managed_restart_for_missing_wgc = false;

    if next_paths.cache_dir != prev_paths.cache_dir {
        if let Err(err) = ws_client.set_record_directory(&next_paths.cache_dir).await {
            warn!("Failed to update OBS record directory: {err}");
        }
    }
    if next_config.record_mic != prev_config.record_mic {
        if let Err(err) = ws_client.set_mic_muted(!next_config.record_mic).await {
            warn!("Failed to update OBS mic mute: {err}");
        }
    }
    if is_managed_collection {
        if next_config.desktop_audio_device_id != prev_config.desktop_audio_device_id {
            if let Err(err) = ws_client
                .set_audio_device(OBS_DESKTOP_AUDIO_NAME, &next_config.desktop_audio_device_id)
                .await
            {
                warn!("Failed to update OBS desktop audio device: {err}");
            }
        }
        if next_config.mic_audio_device_id != prev_config.mic_audio_device_id {
            if let Err(err) = ws_client
                .set_audio_device(OBS_MIC_INPUT_NAME, &next_config.mic_audio_device_id)
                .await
            {
                warn!("Failed to update OBS mic audio device: {err}");
            }
        }
        if next_config.capture_mode != prev_config.capture_mode {
            match ws_client
                .apply_capture_mode(next_config.capture_mode, is_hybrid_laptop)
                .await
            {
                Ok(()) => {
                    record_obs_lifecycle_event(
                        session_journal,
                        "capture_mode_hot_switched",
                        format!(
                            "mode={:?}, is_hybrid_laptop={}",
                            next_config.capture_mode, is_hybrid_laptop
                        ),
                    );
                    if matches!(
                        next_config.capture_mode,
                        CaptureMode::Game | CaptureMode::WindowWgc
                    ) && next_config.capture_pubg_audio_track
                    {
                        match ws_client.discover_pubg_window(OBS_GAME_CAPTURE_NAME).await {
                            Ok(Some(window_id)) => {
                                if let Err(err) =
                                    ws_client.sync_pubg_window_target(&window_id, true).await
                                {
                                    warn!(
                                        "Failed to sync Track 4 PUBG audio window after hot capture-mode switch: {err}"
                                    );
                                } else {
                                    record_obs_lifecycle_event(
                                        session_journal,
                                        "sync_pubg_window_target",
                                        format!("hot_switch window={window_id}"),
                                    );
                                }
                            }
                            Ok(None) => {}
                            Err(err) => {
                                debug!(
                                    "Skipping live PUBG window discovery after hot capture-mode switch: {err}"
                                );
                            }
                        }
                    }
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    if err_msg.contains(MISSING_WINDOW_CAPTURE_ERR_PREFIX) {
                        let pid = managed_obs_pid.load(Ordering::SeqCst);
                        match decide_missing_wgc_source_action(
                            (pid != 0).then_some(pid),
                            current_collection,
                        ) {
                            MissingWgcAction::RestartManagedObs => {
                                warn!(
                                    "Managed portable OBS missing WGC source during hot switch; scheduling restart"
                                );
                                record_obs_lifecycle_event(
                                    session_journal,
                                    "missing_wgc_source_managed",
                                    "hot_switch_restart_requested",
                                );
                                needs_managed_restart_for_missing_wgc = true;
                            }
                            MissingWgcAction::WarnExternalObs => {
                                warn!(
                                    "External OBS missing WGC source during hot switch; warning user without restart"
                                );
                                record_obs_lifecycle_event(
                                    session_journal,
                                    "missing_wgc_source_external",
                                    "hot_switch_warned",
                                );
                                let _ =
                                    app.emit(EVENT_APP_WARNING, EXTERNAL_OBS_MISSING_WGC_WARNING);
                            }
                        }
                    } else {
                        warn!("Failed to apply OBS capture mode: {err}");
                    }
                }
            }
        }
    }

    needs_managed_restart_for_missing_wgc
}

async fn sync_obs_audio_devices_on_connect(
    app: &AppHandle,
    app_root: &Path,
    ws_client: &ObsWsClient,
    current_config: &mut AppConfig,
    is_managed_collection: bool,
    session_journal: &Arc<Mutex<SessionJournal>>,
) {
    let devices = match ws_client.list_audio_devices().await {
        Ok(devs) => devs,
        Err(err) => {
            debug!("Skipping audio device validation on OBS connect: {err}");
            return;
        }
    };

    let (resolved_desktop, desktop_fell_back) = obs_controller::resolve_fallback_device_id(
        &current_config.desktop_audio_device_id,
        &devices.desktop,
    );
    let (resolved_mic, mic_fell_back) = obs_controller::resolve_fallback_device_id(
        &current_config.mic_audio_device_id,
        &devices.mic,
    );

    if desktop_fell_back {
        current_config.desktop_audio_device_id = resolved_desktop.clone();
        record_obs_lifecycle_event(
            session_journal,
            "audio_device_fallback",
            "desktop_audio_fallback_to_default",
        );
        let _ = app.emit(
            EVENT_APP_WARNING,
            "上次保存的电脑音频设备已不存在，已自动回退为系统默认设备",
        );
    }
    if mic_fell_back {
        current_config.mic_audio_device_id = resolved_mic.clone();
        record_obs_lifecycle_event(
            session_journal,
            "audio_device_fallback",
            "mic_audio_fallback_to_default",
        );
        let _ = app.emit(
            EVENT_APP_WARNING,
            "上次保存的麦克风设备已不存在，已自动回退为系统默认设备",
        );
    }

    if desktop_fell_back || mic_fell_back {
        if let Some(state) = app.try_state::<AppState>() {
            let cfg_to_persist = if let Ok(mut guard) = state.loaded.lock() {
                guard.config.desktop_audio_device_id =
                    current_config.desktop_audio_device_id.clone();
                guard.config.mic_audio_device_id = current_config.mic_audio_device_id.clone();
                Some(guard.config.clone())
            } else {
                None
            };
            if let Some(cfg) = cfg_to_persist {
                if let Err(err) = config::save_config(app_root, &cfg) {
                    warn!("Failed to persist fallback audio device IDs: {err}");
                }
            }
        }
    }

    if is_managed_collection {
        if let Err(err) = ws_client
            .set_audio_device(OBS_DESKTOP_AUDIO_NAME, &resolved_desktop)
            .await
        {
            warn!("Failed to sync OBS desktop audio device on connect: {err}");
        }
        if let Err(err) = ws_client
            .set_audio_device(OBS_MIC_INPUT_NAME, &resolved_mic)
            .await
        {
            warn!("Failed to sync OBS mic audio device on connect: {err}");
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_recorder_background_loop(
    app: AppHandle,
    app_root: PathBuf,
    display_size: DisplaySize,
    initial_config: AppConfig,
    initial_paths: ResolvedPaths,
    rough_cut_queue: Arc<Mutex<RoughCutQueueStore>>,
    session_journal: Arc<Mutex<SessionJournal>>,
    gpu_diagnostics: Arc<Mutex<GpuDiagnostics>>,
    managed_obs_pid: Arc<AtomicU32>,
    managed_obs_launched_at_ms: Arc<AtomicI64>,
    connected_obs_collection: Arc<Mutex<Option<String>>>,
    mut cmd_rx: mpsc::Receiver<RecorderCmd>,
) {
    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&app_root);
    let env = Arc::new(RealSystemEnv::new(
        ffmpeg_bin.clone(),
        initial_paths.demos_dir.clone(),
    ));
    let obs_root = app_root.join("obs-portable");

    let initial_gpu_diag = tokio::task::spawn_blocking({
        let obs_root_clone = obs_root.clone();
        move || {
            let opt_root = obs_root_clone.exists().then_some(obs_root_clone.as_path());
            gpu_probe::probe_system_gpu_and_encoders(opt_root)
        }
    })
    .await
    .unwrap_or_default();

    let obs_encoder = initial_gpu_diag.selected_encoder;
    let is_hybrid_laptop = initial_gpu_diag.is_hybrid_laptop;

    if let Ok(mut guard) = gpu_diagnostics.lock() {
        *guard = initial_gpu_diag.clone();
    }
    if let Ok(mut journal) = session_journal.lock() {
        journal.environment.gpu_diagnostics = Some(initial_gpu_diag.clone());
    }
    let _ = app.emit(EVENT_GPU_DIAGNOSTICS_UPDATED, &initial_gpu_diag);

    if obs_encoder == ObsEncoder::ObsX264 {
        let _ = app.emit(EVENT_APP_WARNING, SOFTWARE_X264_FALLBACK_WARNING);
    }

    info!(
        "Recorder task initialized (display={}x{}, obs_encoder={}, is_hybrid_laptop={}, adapters={}, ffmpeg={})",
        display_size.width,
        display_size.height,
        obs_encoder.as_obs_id(),
        is_hybrid_laptop,
        initial_gpu_diag.adapters.len(),
        ffmpeg_bin.display()
    );

    let mut current_config = initial_config;
    let mut current_paths = initial_paths;
    let mut last_obs_launch_at: Option<tokio::time::Instant> = None;

    // Only write portable OBS disk files before launching when OBS is NOT already alive.
    if !is_obs_ws_port_reachable(current_config.obs_ws_port).await {
        sync_portable_obs_if_present(
            &obs_root,
            display_size,
            &current_config,
            obs_encoder,
            &current_paths.cache_dir,
            is_hybrid_laptop,
        );

        if maybe_launch_portable_obs(
            &obs_root,
            current_config.obs_ws_port,
            &managed_obs_pid,
            &managed_obs_launched_at_ms,
            &session_journal,
            &mut last_obs_launch_at,
        )
        .await
        {
            tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
        }
    } else {
        info!(
            "OBS WebSocket already listening on 127.0.0.1:{}; attaching without touching portable disk config",
            current_config.obs_ws_port
        );
        record_obs_lifecycle_event(
            &session_journal,
            "attached_existing_obs",
            format!("ws_port={}", current_config.obs_ws_port),
        );
    }

    let mut logged_disconnect_once = false;
    let mut pending_toggle_after_connect = false;
    let mut pending_obs_restart = false;
    let mut emitted_igpu_warning_this_session = false;
    let mut restarted_for_missing_wgc = false;
    let mut warning_deduper = ObsWarningDeduper::default();

    loop {
        if !logged_disconnect_once {
            publish_obs_state(&app, ObsConnectionState::Connecting);
        }

        let ws_client =
            match ObsWsClient::connect(current_config.obs_ws_port, &current_config.obs_ws_password)
                .await
            {
                Ok(client) => {
                    logged_disconnect_once = false;
                    Arc::new(client)
                }
                Err(err) => {
                    if !logged_disconnect_once {
                        warn!(
                            "OBS WebSocket not connected on 127.0.0.1:{}: {err}",
                            current_config.obs_ws_port
                        );
                        logged_disconnect_once = true;
                    } else {
                        debug!("OBS WebSocket reconnect retry failed: {err}");
                    }
                    if let Ok(mut guard) = connected_obs_collection.lock() {
                        *guard = None;
                    }
                    publish_obs_state(&app, ObsConnectionState::Disconnected);

                    if pending_toggle_after_connect {
                        pending_toggle_after_connect = false;
                        let _ = app.emit(
                            EVENT_APP_WARNING,
                            "OBS 未连接，无法手动启停录制（请确认 OBS 已启动并开启 WebSocket）",
                        );
                    }

                    if matches!(
                        wait_before_obs_reconnect(
                            &app,
                            &obs_root,
                            display_size,
                            obs_encoder,
                            is_hybrid_laptop,
                            &env,
                            &rough_cut_queue,
                            &session_journal,
                            &managed_obs_pid,
                            &managed_obs_launched_at_ms,
                            &connected_obs_collection,
                            &mut cmd_rx,
                            &mut current_config,
                            &mut current_paths,
                            &mut logged_disconnect_once,
                            &mut pending_toggle_after_connect,
                            &mut pending_obs_restart,
                            &mut last_obs_launch_at,
                            &mut warning_deduper,
                        )
                        .await,
                        ReconnectWaitOutcome::Shutdown
                    ) {
                        return;
                    }
                    continue;
                }
            };

        let current_collection = match ws_client.current_scene_collection().await {
            Ok(name) => Some(name),
            Err(err) => {
                warn!("Failed to query active OBS scene collection: {err}");
                None
            }
        };
        if let Ok(mut guard) = connected_obs_collection.lock() {
            *guard = current_collection.clone();
        }
        let is_managed_collection =
            current_collection.as_deref() == Some(OBS_SCENE_COLLECTION_NAME);
        let cur_managed_pid = managed_obs_pid.load(Ordering::SeqCst);

        info!(
            "Connected to OBS WebSocket on 127.0.0.1:{} (collection={:?}, managed_pid={})",
            current_config.obs_ws_port, current_collection, cur_managed_pid
        );
        record_obs_lifecycle_event(
            &session_journal,
            "obs_connected",
            format!(
                "ws_port={}, collection={:?}, managed_pid={}",
                current_config.obs_ws_port, current_collection, cur_managed_pid
            ),
        );

        let mut reconnect_needed = false;
        let mut reconnect_immediate = false;
        let mut restart_managed_obs_now = false;
        let mut ws_changed_reconnect = false;
        let mut shutdown_requested = false;
        let mut window_discovery_task: Option<(CancellationToken, tokio::task::JoinHandle<()>)> =
            None;

        if let Err(err) = ws_client
            .set_record_directory(&current_paths.cache_dir)
            .await
        {
            warn!("Failed to sync OBS record directory after connect: {err}");
        }
        if let Err(err) = ws_client.set_mic_muted(!current_config.record_mic).await {
            warn!("Failed to sync OBS mic mute state after connect: {err}");
        }

        // Inspect post-launch portable OBS log & refresh Optimus/GPU diagnostics snapshot.
        let is_managed_portable = should_manage_obs_lifecycle(
            (cur_managed_pid != 0).then_some(cur_managed_pid),
            current_collection.as_deref(),
        );
        if cur_managed_pid != 0 && is_managed_portable {
            let launched_ms = managed_obs_launched_at_ms.load(Ordering::SeqCst);
            let launched_filter = (launched_ms > 0).then_some(launched_ms);
            let obs_root_for_log = obs_root.clone();
            let (log_info, pref) = tokio::task::spawn_blocking(move || {
                let info =
                    gpu_probe::parse_latest_obs_log_gpu_info(&obs_root_for_log, launched_filter);
                let obs_exe = commands::resolve_portable_obs_exe(&obs_root_for_log);
                let pref = gpu_probe::read_obs_gpu_preference(&obs_exe);
                (info, pref)
            })
            .await
            .unwrap_or_default();

            let updated_diag = {
                let mut guard = gpu_diagnostics.lock().unwrap_or_else(|e| e.into_inner());
                guard.is_managed_portable_obs = true;
                if !pending_obs_restart {
                    guard.restart_pending = false;
                }
                guard.obs_gpu_preference = pref;
                guard.obs_actual_d3d11_adapter = log_info.d3d11_adapter;
                guard.nvenc_cuda_fallback = log_info.nvenc_cuda_fallback;
                gpu_probe::evaluate_obs_gpu_mismatch(&mut guard);
                guard.clone()
            };

            if let Ok(mut journal) = session_journal.lock() {
                journal.environment.gpu_diagnostics = Some(updated_diag.clone());
            }
            record_obs_lifecycle_event(
                &session_journal,
                "obs_gpu_inspected",
                format!(
                    "adapter={:?}, on_igpu={}, cuda_fallback={}, pref={:?}",
                    updated_diag.obs_actual_d3d11_adapter,
                    updated_diag.obs_running_on_igpu,
                    updated_diag.nvenc_cuda_fallback,
                    updated_diag.obs_gpu_preference
                ),
            );
            let _ = app.emit(EVENT_GPU_DIAGNOSTICS_UPDATED, &updated_diag);

            if !pending_obs_restart
                && (updated_diag.obs_running_on_igpu || updated_diag.nvenc_cuda_fallback)
                && !emitted_igpu_warning_this_session
            {
                emitted_igpu_warning_this_session = true;
                let msg = updated_diag.warning_message.clone().unwrap_or_else(|| {
                    "检测到便携 OBS 运行在核显或触发 NVENC 兼容回退，可在「设置 → 录制与热键」中锁定高性能独显".to_string()
                });
                let _ = app.emit(EVENT_APP_WARNING, &msg);
            }
        } else {
            let updated_diag = {
                let mut guard = gpu_diagnostics.lock().unwrap_or_else(|e| e.into_inner());
                guard.is_managed_portable_obs = false;
                guard.restart_pending = false;
                guard.obs_actual_d3d11_adapter = None;
                guard.nvenc_cuda_fallback = false;
                guard.obs_running_on_igpu = false;
                gpu_probe::evaluate_obs_gpu_mismatch(&mut guard);
                guard.clone()
            };
            if let Ok(mut journal) = session_journal.lock() {
                journal.environment.gpu_diagnostics = Some(updated_diag.clone());
            }
            let _ = app.emit(EVENT_GPU_DIAGNOSTICS_UPDATED, &updated_diag);
        }

        let pubg_running_at_connect = scan_pubg_running(&env).await;
        publish_pubg_status(&app, pubg_running_at_connect, false);

        if is_managed_collection {
            // 1. Unconditionally discover & sync primary monitor_id on connect (Spec §5.2B.2).
            match ws_client.discover_primary_monitor_id().await {
                Ok(Some(mon_id)) => {
                    if let Err(err) = ws_client
                        .sync_display_capture_monitor(&mon_id, is_hybrid_laptop)
                        .await
                    {
                        warn!(
                            "Failed to sync discovered primary monitor '{mon_id}' on connect: {err}"
                        );
                    } else {
                        record_obs_lifecycle_event(
                            &session_journal,
                            "discover_primary_monitor",
                            format!("monitor_id={mon_id}, is_hybrid_laptop={is_hybrid_laptop}"),
                        );
                    }
                }
                Ok(None) => {
                    record_obs_lifecycle_event(
                        &session_journal,
                        "discover_primary_monitor",
                        "none_found_keeping_fallback",
                    );
                }
                Err(err) => {
                    warn!("Failed to discover primary OBS monitor_id on connect: {err}");
                }
            }

            // 2. Apply configured capture mode (handling missing WGC source safely).
            match ws_client
                .apply_capture_mode(current_config.capture_mode, is_hybrid_laptop)
                .await
            {
                Ok(()) => {
                    restarted_for_missing_wgc = false;
                    record_obs_lifecycle_event(
                        &session_journal,
                        "capture_mode_applied",
                        format!(
                            "mode={:?}, is_hybrid_laptop={is_hybrid_laptop}",
                            current_config.capture_mode
                        ),
                    );
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    if err_msg.contains(MISSING_WINDOW_CAPTURE_ERR_PREFIX) {
                        match decide_missing_wgc_source_action(
                            (cur_managed_pid != 0).then_some(cur_managed_pid),
                            current_collection.as_deref(),
                        ) {
                            MissingWgcAction::RestartManagedObs => {
                                record_obs_lifecycle_event(
                                    &session_journal,
                                    "missing_wgc_source_managed",
                                    "connect_time_restart",
                                );
                                if !restarted_for_missing_wgc {
                                    warn!(
                                        "Managed portable OBS missing WGC source on connect; restarting once to refresh scene config"
                                    );
                                    restarted_for_missing_wgc = true;
                                    pending_obs_restart = false;
                                    restart_managed_obs_now = true;
                                    reconnect_needed = true;
                                    reconnect_immediate = true;
                                    logged_disconnect_once = false;
                                } else {
                                    warn!(
                                        "Managed portable OBS still missing WGC source after restart; skipping retry loop"
                                    );
                                    let _ = app.emit(
                                        EVENT_APP_WARNING,
                                        MANAGED_OBS_MISSING_WGC_FALLBACK_WARNING,
                                    );
                                }
                            }
                            MissingWgcAction::WarnExternalObs => {
                                warn!(
                                    "External OBS missing WGC source on connect; warning user without restart"
                                );
                                record_obs_lifecycle_event(
                                    &session_journal,
                                    "missing_wgc_source_external",
                                    "connect_time_warned",
                                );
                                let _ =
                                    app.emit(EVENT_APP_WARNING, EXTERNAL_OBS_MISSING_WGC_WARNING);
                            }
                        }
                    } else {
                        warn!("Failed to sync OBS capture mode after connect: {err}");
                    }
                }
            }

            // 3. If PUBG is already running on connect, discover and sync its live UnrealWindow target.
            if !reconnect_needed && pubg_running_at_connect {
                match ws_client.discover_pubg_window(OBS_GAME_CAPTURE_NAME).await {
                    Ok(Some(window_id)) => {
                        if let Err(err) = ws_client
                            .sync_pubg_window_target(
                                &window_id,
                                current_config.capture_pubg_audio_track,
                            )
                            .await
                        {
                            warn!("Failed to sync PUBG window target on connect: {err}");
                        } else {
                            record_obs_lifecycle_event(
                                &session_journal,
                                "discover_pubg_window",
                                format!("on_connect matched={window_id}"),
                            );
                        }
                    }
                    Ok(None) => {
                        record_obs_lifecycle_event(
                            &session_journal,
                            "discover_pubg_window",
                            "on_connect_not_found_scheduling_retry",
                        );
                        window_discovery_task = Some(spawn_pubg_window_discovery_retry(
                            Arc::clone(&ws_client),
                            Arc::clone(&session_journal),
                            current_config.capture_pubg_audio_track,
                        ));
                    }
                    Err(err) => {
                        warn!("Failed to discover PUBG window on connect: {err}");
                    }
                }
            }
        }

        if !reconnect_needed {
            sync_obs_audio_devices_on_connect(
                &app,
                &app_root,
                &ws_client,
                &mut current_config,
                is_managed_collection,
                &session_journal,
            )
            .await;
        }

        let (event_tx, event_rx) = broadcast::channel::<RecorderEvent>(128);
        let event_forwarder = spawn_event_forwarder(app.clone(), event_rx);
        let mut coordinator = RecorderCoordinator::with_journal(
            Arc::clone(&ws_client),
            Arc::clone(&env),
            current_config.clone(),
            current_paths.clone(),
            Arc::clone(&rough_cut_queue),
            Arc::clone(&session_journal),
            event_tx,
        );
        coordinator.set_active_encoder(obs_encoder);

        if !reconnect_needed
            && pending_obs_restart
            && is_managed_portable
            && !coordinator.has_active_rough_cuts()
        {
            info!(
                "Executing queued managed portable OBS restart immediately after connect (before recording)"
            );
            record_obs_lifecycle_event(
                &session_journal,
                "restart_executing_on_connect",
                format!("pid={cur_managed_pid}"),
            );
            pending_obs_restart = false;
            restart_managed_obs_now = true;
            reconnect_needed = true;
            reconnect_immediate = true;
            logged_disconnect_once = false;
        }

        if !reconnect_needed {
            publish_obs_state(&app, coordinator.current_obs_state());
        }

        if !reconnect_needed && pending_toggle_after_connect {
            pending_toggle_after_connect = false;
            match coordinator.toggle_manual_recording().await {
                Ok(()) => {}
                Err(AppError::Obs(msg)) => {
                    warn!("OBS connection error during manual toggle: {msg}");
                    let _ = app.emit(EVENT_APP_WARNING, format!("OBS 操作失败: {msg}"));
                    reconnect_needed = true;
                }
                Err(err) => {
                    let _ = app.emit(EVENT_APP_WARNING, format!("手动启停录制失败: {err}"));
                }
            }
        }

        let mut tick_interval = tokio::time::interval(RECORDER_TICK_INTERVAL);
        tick_interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut ticks_since_health_check: u32 = 0;
        let mut prev_pubg_running = pubg_running_at_connect;

        while !reconnect_needed && !shutdown_requested {
            tokio::select! {
                _ = tick_interval.tick() => {
                    match coordinator.tick().await {
                        Ok(()) => {
                            warning_deduper.reset();

                            // Debounced PUBG window discovery hook on `false -> true` transition.
                            let now_pubg_running = coordinator.is_pubg_running();
                            if !prev_pubg_running && now_pubg_running && is_managed_collection {
                                cancel_window_discovery(&mut window_discovery_task);
                                window_discovery_task = Some(spawn_pubg_window_discovery_retry(
                                    Arc::clone(&ws_client),
                                    Arc::clone(&session_journal),
                                    current_config.capture_pubg_audio_track,
                                ));
                            } else if prev_pubg_running && !now_pubg_running {
                                cancel_window_discovery(&mut window_discovery_task);
                            }
                            prev_pubg_running = now_pubg_running;

                            ticks_since_health_check = ticks_since_health_check.wrapping_add(1);
                            if ticks_since_health_check >= OBS_HEALTH_CHECK_EVERY_TICKS {
                                ticks_since_health_check = 0;
                                if let Err(AppError::Obs(msg)) = ws_client.is_recording().await {
                                    warn!("OBS health check failed; will reconnect: {msg}");
                                    reconnect_needed = true;
                                }
                            }
                        }
                        Err(AppError::Obs(msg)) => {
                            let warning_text = format!("OBS 连接异常: {msg}");
                            if warning_deduper.should_emit(&warning_text) {
                                warn!("OBS error during recorder tick; will reconnect: {msg}");
                                let _ = app.emit(EVENT_APP_WARNING, &warning_text);
                            } else {
                                debug!("Suppressed repeated OBS tick error: {msg}");
                            }
                            reconnect_needed = true;
                        }
                        Err(err) => {
                            warn!("Recorder tick returned error: {err}");
                        }
                    }

                    // Trigger deferred managed OBS restart once recording and rough-cut are idle.
                    if pending_obs_restart
                        && !matches!(
                            coordinator.current_obs_state(),
                            ObsConnectionState::Recording { .. }
                        )
                        && !coordinator.has_active_rough_cuts()
                    {
                        let pid = managed_obs_pid.load(Ordering::SeqCst);
                        pending_obs_restart = false;
                        if should_manage_obs_lifecycle(
                            (pid != 0).then_some(pid),
                            current_collection.as_deref(),
                        ) {
                            info!("Recording & rough-cut idle; executing deferred managed OBS restart");
                            record_obs_lifecycle_event(
                                &session_journal,
                                "restart_executing_deferred",
                                format!("pid={pid}"),
                            );
                            restart_managed_obs_now = true;
                            reconnect_needed = true;
                            reconnect_immediate = true;
                            logged_disconnect_once = false;
                        }
                    }
                }
                cmd = cmd_rx.recv() => {
                    match cmd {
                        None => {
                            info!("Recorder command channel closed; stopping recorder task");
                            shutdown_requested = true;
                        }
                        Some(RecorderCmd::StopRecordingForExit(reply)) => {
                            if let Err(err) = coordinator.stop_recording_for_exit().await {
                                warn!("Failed to stop OBS recording during exit teardown: {err}");
                            }
                            let _ = reply.send(());
                            shutdown_requested = true;
                        }
                        Some(RecorderCmd::UpdateConfig { config, paths }) => {
                            let prev_config = current_config.clone();
                            let prev_paths = current_paths.clone();
                            current_config = *config;
                            current_paths = *paths;
                            env.set_demos_dir(current_paths.demos_dir.clone());
                            warning_deduper.reset();

                            let requires_restart = obs_controller::obs_config_requires_restart(
                                &prev_config,
                                &current_config,
                            );
                            let ws_changed = current_config.obs_ws_port != prev_config.obs_ws_port
                                || current_config.obs_ws_password != prev_config.obs_ws_password;
                            let pid = managed_obs_pid.load(Ordering::SeqCst);
                            let managed_lifecycle = should_manage_obs_lifecycle(
                                (pid != 0).then_some(pid),
                                current_collection.as_deref(),
                            );
                            let busy = matches!(
                                coordinator.current_obs_state(),
                                ObsConnectionState::Recording { .. }
                            ) || coordinator.has_active_rough_cuts();

                            // CRITICAL: NEVER write basic.ini / PUBGAutoRec.json while OBS is alive!
                            if requires_restart && managed_lifecycle {
                                if busy {
                                    pending_obs_restart = true;
                                    let _ = app.emit(
                                        EVENT_APP_WARNING,
                                        "新音轨/分辨率设置将在本局录屏结束后自动生效",
                                    );
                                    let _ = apply_hot_obs_ws_settings(
                                        &app,
                                        &ws_client,
                                        &prev_config,
                                        &prev_paths,
                                        &current_config,
                                        &current_paths,
                                        is_managed_collection,
                                        is_hybrid_laptop,
                                        &managed_obs_pid,
                                        current_collection.as_deref(),
                                        &session_journal,
                                    )
                                    .await;
                                    coordinator.update_config(
                                        current_config.clone(),
                                        current_paths.clone(),
                                    );
                                } else {
                                    info!("Structural OBS config changed while idle; restarting managed portable OBS");
                                    pending_obs_restart = false;
                                    restart_managed_obs_now = true;
                                    reconnect_needed = true;
                                    reconnect_immediate = true;
                                    logged_disconnect_once = false;
                                }
                            } else if ws_changed {
                                info!("OBS WebSocket endpoint config changed; reconnecting without restarting external OBS");
                                ws_changed_reconnect = true;
                                reconnect_needed = true;
                                reconnect_immediate = true;
                                logged_disconnect_once = false;
                            } else {
                                let needs_wgc_restart = apply_hot_obs_ws_settings(
                                    &app,
                                    &ws_client,
                                    &prev_config,
                                    &prev_paths,
                                    &current_config,
                                    &current_paths,
                                    is_managed_collection,
                                    is_hybrid_laptop,
                                    &managed_obs_pid,
                                    current_collection.as_deref(),
                                    &session_journal,
                                )
                                .await;
                                coordinator.update_config(
                                    current_config.clone(),
                                    current_paths.clone(),
                                );
                                if needs_wgc_restart && managed_lifecycle {
                                    if busy {
                                        pending_obs_restart = true;
                                        let _ = app.emit(
                                            EVENT_APP_WARNING,
                                            "便携 OBS 场景缺少 WGC 捕获源，将在本局录屏结束后自动重启生效",
                                        );
                                    } else {
                                        pending_obs_restart = false;
                                        restart_managed_obs_now = true;
                                        reconnect_needed = true;
                                        reconnect_immediate = true;
                                        logged_disconnect_once = false;
                                    }
                                }
                            }
                        }
                        Some(RecorderCmd::RestartManagedObs) => {
                            let pid = managed_obs_pid.load(Ordering::SeqCst);
                            if should_manage_obs_lifecycle(
                                (pid != 0).then_some(pid),
                                current_collection.as_deref(),
                            ) {
                                let busy = matches!(
                                    coordinator.current_obs_state(),
                                    ObsConnectionState::Recording { .. }
                                ) || coordinator.has_active_rough_cuts();
                                if busy {
                                    pending_obs_restart = true;
                                    record_obs_lifecycle_event(
                                        &session_journal,
                                        "restart_deferred",
                                        "gpu_preference_update_busy",
                                    );
                                    let _ = app.emit(
                                        EVENT_APP_WARNING,
                                        DEFERRED_GPU_PREF_RESTART_WARNING,
                                    );
                                } else {
                                    info!(
                                        "Executing immediate managed portable OBS restart (GPU preference updated)"
                                    );
                                    record_obs_lifecycle_event(
                                        &session_journal,
                                        "restart_immediate",
                                        "gpu_preference_update_idle",
                                    );
                                    pending_obs_restart = false;
                                    restart_managed_obs_now = true;
                                    reconnect_needed = true;
                                    reconnect_immediate = true;
                                    logged_disconnect_once = false;
                                }
                            } else {
                                warn!(
                                    "Ignoring RestartManagedObs: connected OBS is not managed portable OBS"
                                );
                            }
                        }
                        Some(RecorderCmd::ToggleManualRecording) => {
                            match coordinator.toggle_manual_recording().await {
                                Ok(()) => {}
                                Err(AppError::Obs(msg)) => {
                                    warn!("OBS error during manual recording toggle: {msg}");
                                    let _ = app.emit(
                                        EVENT_APP_WARNING,
                                        format!("OBS 操作失败: {msg}"),
                                    );
                                    reconnect_needed = true;
                                }
                                Err(err) => {
                                    let _ = app.emit(
                                        EVENT_APP_WARNING,
                                        format!("手动启停录制失败: {err}"),
                                    );
                                }
                            }

                            if pending_obs_restart
                                && !matches!(
                                    coordinator.current_obs_state(),
                                    ObsConnectionState::Recording { .. }
                                )
                                && !coordinator.has_active_rough_cuts()
                            {
                                let pid = managed_obs_pid.load(Ordering::SeqCst);
                                pending_obs_restart = false;
                                if should_manage_obs_lifecycle(
                                    (pid != 0).then_some(pid),
                                    current_collection.as_deref(),
                                ) {
                                    restart_managed_obs_now = true;
                                    reconnect_needed = true;
                                    reconnect_immediate = true;
                                    logged_disconnect_once = false;
                                }
                            }
                        }
                        Some(RecorderCmd::TriggerManualMark) => {
                            if matches!(
                                coordinator.current_obs_state(),
                                ObsConnectionState::Recording { .. }
                            ) {
                                coordinator.register_manual_mark();
                            } else {
                                let _ = app.emit(
                                    EVENT_APP_WARNING,
                                    "当前未在录制中，请先开始录制后再打手动标记",
                                );
                            }
                        }
                        Some(RecorderCmd::CheckPubgStatus(reply)) => {
                            let running = scan_pubg_running(&env).await;
                            publish_pubg_status(&app, running, true);
                            let _ = reply.send(running);
                        }
                        Some(RecorderCmd::ListAudioDevices(reply)) => {
                            let res = ws_client
                                .list_audio_devices()
                                .await
                                .map_err(|err| err.to_string());
                            let _ = reply.send(res);
                        }
                        Some(RecorderCmd::RetryRoughCut { job_id, reply }) => {
                            let res = coordinator
                                .retry_rough_cut_job(&job_id)
                                .await
                                .map_err(|err| err.to_string());
                            let _ = reply.send(res);
                        }
                        Some(RecorderCmd::DismissRoughCut { job_id, reply }) => {
                            let res = rough_cut_queue
                                .lock()
                                .map_err(|_| "粗剪队列状态锁异常".to_string())
                                .and_then(|mut q| q.dismiss(&job_id).map_err(|e| e.to_string()));
                            let _ = reply.send(res);
                        }
                    }
                }
            }
        }

        cancel_window_discovery(&mut window_discovery_task);
        drop(coordinator);
        let _ = event_forwarder.await;
        drop(ws_client);

        if shutdown_requested {
            return;
        }

        if restart_managed_obs_now {
            let pid = managed_obs_pid.load(Ordering::SeqCst);
            if should_manage_obs_lifecycle((pid != 0).then_some(pid), current_collection.as_deref())
            {
                let exited = tokio::task::spawn_blocking(move || {
                    obs_controller::terminate_managed_obs(pid, OBS_RESTART_TERMINATE_TIMEOUT)
                })
                .await
                .unwrap_or(false);

                if exited {
                    managed_obs_pid.store(0, Ordering::SeqCst);
                    managed_obs_launched_at_ms.store(0, Ordering::SeqCst);
                    if let Ok(mut guard) = connected_obs_collection.lock() {
                        *guard = None;
                    }
                    last_obs_launch_at = None;
                    sync_portable_obs_if_present(
                        &obs_root,
                        display_size,
                        &current_config,
                        obs_encoder,
                        &current_paths.cache_dir,
                        is_hybrid_laptop,
                    );
                    if maybe_launch_portable_obs(
                        &obs_root,
                        current_config.obs_ws_port,
                        &managed_obs_pid,
                        &managed_obs_launched_at_ms,
                        &session_journal,
                        &mut last_obs_launch_at,
                    )
                    .await
                    {
                        tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
                    }
                } else {
                    warn!(
                        "Managed portable OBS (pid={pid}) did not exit within {:?}; skipping disk config sync and relaunch",
                        OBS_RESTART_TERMINATE_TIMEOUT
                    );
                    record_obs_lifecycle_event(
                        &session_journal,
                        "restart_terminate_timeout",
                        format!("pid={pid}"),
                    );
                    let _ = app.emit(
                        EVENT_APP_WARNING,
                        "便携版 OBS 未在预期时间内关闭，已跳过配置覆写与重启；请稍后手动重启软件生效",
                    );
                }
            }
        } else {
            if let Ok(mut guard) = connected_obs_collection.lock() {
                *guard = None;
            }
            if !ws_changed_reconnect {
                record_obs_lifecycle_event(
                    &session_journal,
                    "obs_disconnected_during_session",
                    format!(
                        "ws_port={}, collection={:?}",
                        current_config.obs_ws_port, current_collection
                    ),
                );
                if managed_obs_pid.load(Ordering::SeqCst) != 0
                    && !is_obs_ws_port_reachable(current_config.obs_ws_port).await
                {
                    let stale_pid = managed_obs_pid.swap(0, Ordering::SeqCst);
                    managed_obs_launched_at_ms.store(0, Ordering::SeqCst);
                    info!(
                        "Connected managed portable OBS (pid={stale_pid}) exited unexpectedly; cleared stale managed PID"
                    );
                }
            }
        }

        publish_obs_state(&app, ObsConnectionState::Disconnected);

        if !reconnect_immediate
            && matches!(
                wait_before_obs_reconnect(
                    &app,
                    &obs_root,
                    display_size,
                    obs_encoder,
                    is_hybrid_laptop,
                    &env,
                    &rough_cut_queue,
                    &session_journal,
                    &managed_obs_pid,
                    &managed_obs_launched_at_ms,
                    &connected_obs_collection,
                    &mut cmd_rx,
                    &mut current_config,
                    &mut current_paths,
                    &mut logged_disconnect_once,
                    &mut pending_toggle_after_connect,
                    &mut pending_obs_restart,
                    &mut last_obs_launch_at,
                    &mut warning_deduper,
                )
                .await,
                ReconnectWaitOutcome::Shutdown
            )
        {
            return;
        }
    }
}

fn spawn_startup_cleanup_old_task(app: AppHandle, app_root: PathBuf, old_exe_arg: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let Ok(current_exe) = std::env::current_exe() else {
            warn!("Cannot resolve current_exe for --cleanup-old");
            return;
        };

        for attempt in 1..=CLEANUP_OLD_MAX_ATTEMPTS {
            let root = app_root.clone();
            let cur = current_exe.clone();
            let old = old_exe_arg.clone();
            let res = tokio::task::spawn_blocking(move || {
                updater::cleanup_old_executable_on_startup(&root, &cur, &old)
            })
            .await;

            match res {
                Ok(Ok(true)) => {
                    info!(
                        "Cleaned up previous executable '{}' on attempt {attempt}",
                        old_exe_arg.display()
                    );
                    // Wait briefly so the webview finishes mounting event listeners on cold start.
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    let _ = app.emit(
                        EVENT_APP_WARNING,
                        format!("已成功更新至 {APP_DISPLAY_VERSION}"),
                    );
                    return;
                }
                Ok(Ok(false)) => {
                    debug!(
                        "Previous executable '{}' was already absent",
                        old_exe_arg.display()
                    );
                    return;
                }
                Ok(Err(AppError::InvalidInput(reason))) => {
                    warn!("Refused unsafe --cleanup-old target: {reason}");
                    return;
                }
                Ok(Err(err)) => {
                    if attempt == CLEANUP_OLD_MAX_ATTEMPTS {
                        warn!(
                            "Failed to clean up old executable '{}' after {attempt} attempts: {err}",
                            old_exe_arg.display()
                        );
                        return;
                    }
                    tokio::time::sleep(CLEANUP_OLD_RETRY_DELAY).await;
                }
                Err(join_err) => {
                    warn!("Startup cleanup task panicked/cancelled: {join_err}");
                    return;
                }
            }
        }
    });
}

fn spawn_silent_startup_update_check(
    app: AppHandle,
    http_client: updater::reqwest::Client,
    updater_cfg: config::UpdaterConfig,
) {
    tauri::async_runtime::spawn(async move {
        match updater::check_for_updates(&http_client, &updater_cfg, APP_SEMVER, None, None).await {
            Ok(result) => {
                if let Some(state) = app.try_state::<AppState>() {
                    if let Ok(mut guard) = state.available_update.lock() {
                        *guard = Some(result.clone());
                    }
                }
                if result.has_update {
                    info!(
                        "Background startup update check found new version: {:?}",
                        result.latest_tag
                    );
                    let _ = app.emit(EVENT_UPDATE_AVAILABLE, &result);
                }
            }
            Err(err) => {
                // Offline/netcafe environments MUST swallow startup update-check errors silently.
                debug!("Silent startup update check skipped (offline/network error): {err}");
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cleanup_old_arg = parse_cleanup_old_arg(std::env::args_os());
    let app_root = commands::resolve_app_root();
    let (tracing_ring, logs_dir) = init_tracing(&app_root);

    let loaded = load_startup_config(&app_root);
    let initial_config = loaded.config.clone();
    let initial_paths = loaded.paths.clone();
    let initial_hotkey = initial_config.manual_hotkey.clone();

    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&app_root);
    let initial_pubg_running =
        RealSystemEnv::new(ffmpeg_bin.clone(), initial_paths.demos_dir.clone()).is_pubg_running();
    let initial_ini_path =
        pubg_settings::resolve_default_pubg_settings_path(initial_paths.demos_dir.as_deref());
    let initial_replay_check = pubg_settings::check_and_fix_pubg_replay_on_startup(
        initial_ini_path.as_deref(),
        initial_pubg_running,
        initial_config.auto_enable_pubg_replay,
        false,
    );
    let rough_cut_queue = Arc::new(Mutex::new(RoughCutQueueStore::load_and_recover(
        &initial_paths.cache_dir,
        commands::current_utc_ms(),
    )));

    let session_journal = Arc::new(Mutex::new({
        let mut journal = SessionJournal::default();
        journal.environment.populate_host_environment();
        journal.environment.display_version = APP_DISPLAY_VERSION.to_string();
        journal.environment.semver = APP_SEMVER.to_string();
        journal.environment.resolved_cache_dir =
            initial_paths.cache_dir.to_string_lossy().into_owned();
        journal.environment.resolved_clips_dir =
            initial_paths.clips_dir.to_string_lossy().into_owned();
        journal.environment.resolved_export_dir =
            initial_paths.export_dir.to_string_lossy().into_owned();
        journal.environment.resolved_demos_dir = initial_paths
            .demos_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        journal.environment.ffmpeg_bin = ffmpeg_bin.to_string_lossy().into_owned();
        journal.environment.pubg_replay_check = Some(initial_replay_check.clone());
        journal
    }));

    let (recorder_tx, recorder_rx) = mpsc::channel::<RecorderCmd>(64);
    let app_state = AppState::new(
        app_root.clone(),
        loaded,
        recorder_tx,
        initial_pubg_running,
        initial_replay_check,
        Arc::clone(&rough_cut_queue),
        tracing_ring,
        logs_dir,
        Arc::clone(&session_journal),
    );
    let managed_obs_pid = Arc::clone(&app_state.managed_obs_pid);
    let managed_obs_launched_at_ms = Arc::clone(&app_state.managed_obs_launched_at_ms);
    let connected_obs_collection = Arc::clone(&app_state.connected_obs_collection);
    let gpu_diagnostics = Arc::clone(&app_state.gpu_diagnostics);
    let startup_http_client = app_state.http_client.clone();

    SecretDirManager::sweep_stale_sessions(
        &std::env::temp_dir(),
        &initial_paths.plugins_dir,
        initial_config.plugins.ephemeral_auth_on_exit,
        Some(app_state.plugin_host.secrets().session_name()),
    );

    let app = tauri::Builder::default()
        .manage(app_state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if let Some(state) = app.try_state::<AppState>() {
                    let close_to_tray = state
                        .snapshot_loaded()
                        .map(|loaded| loaded.config.close_to_tray)
                        .unwrap_or(true);
                    let force_exiting = state.force_exiting.load(Ordering::SeqCst);
                    let any_active = state.active_workloads_snapshot().any_active();
                    match decide_window_close_action(close_to_tray, force_exiting, any_active) {
                        WindowCloseAction::AllowClose => {}
                        WindowCloseAction::HideToTray => {
                            api.prevent_close();
                            if let Err(err) = window.hide() {
                                warn!("Failed to hide main window to system tray: {err}");
                            }
                        }
                        WindowCloseAction::PromptActiveWorkloads
                        | WindowCloseAction::ExitImmediately => {
                            api.prevent_close();
                            commands::request_true_exit(app, "exit");
                        }
                    }
                }
            }
        })
        .setup(move |app| {
            let app_handle = app.handle().clone();

            commands::sync_asset_scope(&app_handle, &initial_paths);

            match tray::setup_system_tray(&app_handle) {
                Ok(handles) => {
                    if let Some(state) = app_handle.try_state::<AppState>() {
                        if let Ok(mut guard) = state.tray_menu.lock() {
                            *guard = Some(handles);
                        }
                    }
                    tray::sync_tray_state(&app_handle);
                }
                Err(err) => {
                    warn!(
                        "System tray unavailable in this environment (continuing without tray): {err}"
                    );
                }
            }

            // Register global-shortcut plugin dynamically inside setup so headless / Wayland
            // Linux environments never abort app startup if GlobalHotKeyManager cannot initialize.
            match app_handle.plugin(tauri_plugin_global_shortcut::Builder::new().build()) {
                Ok(()) => {
                    let shortcut_handle = app_handle.clone();
                    let hotkey = initial_hotkey.clone();
                    // Register on async worker thread after setup completes so `run_on_main_thread`
                    // inside `tauri-plugin-global-shortcut` never deadlocks the setup main thread.
                    tauri::async_runtime::spawn(async move {
                        if let Err(err) = commands::register_manual_hotkey(&shortcut_handle, &hotkey)
                        {
                            warn!("Startup global hotkey registration skipped: {err}");
                        }
                    });
                }
                Err(err) => {
                    warn!(
                        "Global shortcut plugin unavailable in this environment (continuing without global hotkeys): {err}"
                    );
                }
            }

            if let Some(old_exe_path) = cleanup_old_arg {
                spawn_startup_cleanup_old_task(
                    app_handle.clone(),
                    app_root.clone(),
                    old_exe_path,
                );
            }

            if initial_config.updater.auto_check_on_startup {
                spawn_silent_startup_update_check(
                    app_handle.clone(),
                    startup_http_client,
                    initial_config.updater.clone(),
                );
            }

            let display_size = detect_primary_display_size(&app_handle);
            if let Ok(mut journal) = session_journal.lock() {
                journal.environment.display_width = display_size.width;
                journal.environment.display_height = display_size.height;
            }
            let recorder_handle = app_handle.clone();
            tauri::async_runtime::spawn(run_recorder_background_loop(
                recorder_handle,
                app_root.clone(),
                display_size,
                initial_config.clone(),
                initial_paths.clone(),
                rough_cut_queue,
                session_journal,
                gpu_diagnostics,
                managed_obs_pid,
                managed_obs_launched_at_ms,
                connected_obs_collection,
                recorder_rx,
            ));

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::save_app_config,
            commands::copy_watermark_to_portable,
            commands::list_matches,
            commands::update_clip,
            commands::apply_retain_window,
            commands::delete_clip,
            commands::delete_match,
            commands::get_montage_draft,
            commands::save_montage_draft,
            commands::start_export,
            commands::cancel_export,
            commands::list_exported_videos,
            commands::get_storage_stats,
            commands::open_folder,
            commands::toggle_manual_recording,
            commands::trigger_manual_mark,
            commands::list_plugins,
            commands::plugin_auth_status,
            commands::plugin_auth_login,
            commands::cancel_plugin_auth,
            commands::plugin_auth_logout,
            commands::start_upload,
            commands::cancel_upload,
            commands::get_export_meta,
            commands::confirm_exit_cancel_uploads,
            commands::check_pubg_status,
            commands::check_pubg_replay_setting,
            commands::list_obs_audio_devices,
            commands::retry_rough_cut,
            commands::dismiss_rough_cut_job,
            commands::check_for_updates,
            commands::download_and_apply_update,
            commands::cancel_update_download,
            commands::confirm_app_exit,
            commands::get_gpu_diagnostics,
            commands::set_obs_gpu_preference,
            commands::get_diagnostic_summary,
            commands::export_diagnostic_zip,
        ])
        .build(tauri::generate_context!())
        .expect("error while building PUBGAutoRec Tauri application");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                commands::shutdown_plugins_and_cleanup_secrets(
                    &state.upload_jobs,
                    &state.auth_sessions,
                    &state.plugin_host,
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obs_warning_deduper_suppresses_repeats_and_resets_after_success() {
        let mut deduper = ObsWarningDeduper::default();
        assert!(deduper.should_emit("OBS 连接异常: StartRecord failed"));
        assert!(!deduper.should_emit("OBS 连接异常: StartRecord failed"));
        assert!(deduper.should_emit("OBS 连接异常: Disk full"));
        assert!(!deduper.should_emit("OBS 连接异常: Disk full"));

        deduper.reset();
        assert!(deduper.should_emit("OBS 连接异常: Disk full"));
    }

    #[test]
    fn should_launch_obs_respects_reachable_port_and_cooldown() {
        let t0 = tokio::time::Instant::now();
        let cooldown = Duration::from_secs(15);

        // Already listening -> never spawn duplicate obs64.exe
        assert!(!should_launch_obs(true, None, t0, cooldown));

        // Not listening and never launched -> allowed
        assert!(should_launch_obs(false, None, t0, cooldown));

        // Recently launched within cooldown -> blocked
        assert!(!should_launch_obs(
            false,
            Some(t0),
            t0 + Duration::from_secs(5),
            cooldown
        ));

        // Cooldown elapsed -> allowed again
        assert!(should_launch_obs(
            false,
            Some(t0),
            t0 + Duration::from_secs(15),
            cooldown
        ));

        // Cooldown elapsed, but OBS port came online -> blocked
        assert!(!should_launch_obs(
            true,
            Some(t0),
            t0 + Duration::from_secs(20),
            cooldown
        ));
    }

    #[tokio::test]
    async fn is_obs_ws_port_reachable_detects_listening_and_closed_ports() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();

        assert!(is_obs_ws_port_reachable(port).await);

        drop(listener);
        assert!(!is_obs_ws_port_reachable(port).await);
    }

    #[test]
    fn parse_cleanup_old_arg_handles_split_and_equals_forms() {
        let old_path = std::env::temp_dir()
            .join("PUBGAutoRec")
            .join("PUBGAutoRec_alpha0.2.exe");
        let old_str = old_path.to_string_lossy().into_owned();

        assert_eq!(
            parse_cleanup_old_arg(["PUBGAutoRec.exe", "--cleanup-old", &old_str]),
            Some(old_path.clone())
        );
        assert_eq!(
            parse_cleanup_old_arg(["PUBGAutoRec.exe", &format!("--cleanup-old={old_str}")]),
            Some(old_path)
        );
        assert_eq!(parse_cleanup_old_arg(["PUBGAutoRec.exe"]), None);
        assert_eq!(
            parse_cleanup_old_arg(["PUBGAutoRec.exe", "--cleanup-old"]),
            None
        );
        assert_eq!(
            parse_cleanup_old_arg(["PUBGAutoRec.exe", "--cleanup-old="]),
            None
        );
    }
}
