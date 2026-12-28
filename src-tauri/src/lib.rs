pub mod commands;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use pubgautorec_core::config::{self, AppConfig, LoadedConfig, ResolvedPaths};
use pubgautorec_core::ffmpeg;
use pubgautorec_core::obs_controller::{
    self, DisplaySize, ObsClient, ObsConnectionState, ObsWsClient,
};
use pubgautorec_core::plugins::SecretDirManager;
use pubgautorec_core::recorder_loop::{RealSystemEnv, RecorderCoordinator, RecorderEvent};
use pubgautorec_core::AppError;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{broadcast, mpsc};
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};
use tracing_subscriber::EnvFilter;

use crate::commands::{
    should_intercept_close, AppState, CloseConfirmNeededPayload, ManualMarkPayload, RecorderCmd,
    EVENT_APP_WARNING, EVENT_CLOSE_CONFIRM_NEEDED, EVENT_MANUAL_MARK, EVENT_MATCH_PROCESSED,
    EVENT_OBS_STATUS,
};

const RECORDER_TICK_INTERVAL: Duration = Duration::from_secs(2);
const OBS_RECONNECT_INTERVAL: Duration = Duration::from_secs(5);
const OBS_LAUNCH_SETTLE_DELAY: Duration = Duration::from_millis(1500);
const OBS_PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const OBS_LAUNCH_COOLDOWN: Duration = Duration::from_secs(15);
const OBS_HEALTH_CHECK_EVERY_TICKS: u32 = 5;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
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

fn detect_available_ffmpeg_encoders(ffmpeg_bin: &Path) -> Vec<String> {
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.args(["-hide_banner", "-encoders"]);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut found = Vec::new();
    for candidate in ["h264_nvenc", "h264_amf", "h264_qsv", "libx264"] {
        if stdout.contains(candidate) {
            found.push(candidate.to_string());
        }
    }
    found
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
}

fn forward_recorder_event(app: &AppHandle, event: RecorderEvent) {
    match event {
        RecorderEvent::ObsStateChanged(state) => {
            publish_obs_state(app, state);
        }
        RecorderEvent::MatchProcessed(manifest) => {
            let _ = app.emit(EVENT_MATCH_PROCESSED, &manifest);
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

fn drain_recorder_events(app: &AppHandle, event_rx: &mut broadcast::Receiver<RecorderEvent>) {
    loop {
        match event_rx.try_recv() {
            Ok(ev) => forward_recorder_event(app, ev),
            Err(broadcast::error::TryRecvError::Lagged(skipped)) => {
                warn!("Recorder event receiver lagged by {skipped} events");
            }
            Err(
                broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed,
            ) => break,
        }
    }
}

fn sync_portable_obs_if_present(
    obs_root: &Path,
    display_size: DisplaySize,
    config: &AppConfig,
    encoder: obs_controller::ObsEncoder,
    cache_dir: &Path,
) {
    if !obs_root.exists() {
        return;
    }
    if let Err(err) =
        obs_controller::sync_obs_portable_config(obs_root, display_size, config, encoder, cache_dir)
    {
        warn!(
            "Failed to sync portable OBS config at '{}': {err}",
            obs_root.display()
        );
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

async fn maybe_launch_portable_obs(
    obs_root: &Path,
    ws_port: u16,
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

    match obs_controller::ensure_obs_running(obs_root) {
        Ok(true) => {
            *last_launch_at = Some(tokio::time::Instant::now());
            info!("Launched portable OBS; waiting for WebSocket server startup");
            true
        }
        Ok(false) => {
            debug!("Portable OBS binary not launched automatically on this host");
            false
        }
        Err(err) => {
            warn!("Failed to launch portable OBS: {err}");
            false
        }
    }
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
    obs_encoder: obs_controller::ObsEncoder,
    cmd_rx: &mut mpsc::Receiver<RecorderCmd>,
    current_config: &mut AppConfig,
    current_paths: &mut ResolvedPaths,
    logged_disconnect_once: &mut bool,
    pending_toggle_after_connect: &mut bool,
    last_obs_launch_at: &mut Option<tokio::time::Instant>,
    warning_deduper: &mut ObsWarningDeduper,
) -> ReconnectWaitOutcome {
    let sleep = tokio::time::sleep(OBS_RECONNECT_INTERVAL);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => {
                return ReconnectWaitOutcome::RetryNow;
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    None => {
                        info!("Recorder command channel closed; stopping recorder task");
                        return ReconnectWaitOutcome::Shutdown;
                    }
                    Some(RecorderCmd::UpdateConfig { config, paths }) => {
                        *current_config = *config;
                        *current_paths = *paths;
                        *logged_disconnect_once = false;
                        warning_deduper.reset();
                        sync_portable_obs_if_present(
                            obs_root,
                            display_size,
                            current_config,
                            obs_encoder,
                            &current_paths.cache_dir,
                        );
                        return ReconnectWaitOutcome::RetryNow;
                    }
                    Some(RecorderCmd::ToggleManualRecording) => {
                        *logged_disconnect_once = false;
                        if maybe_launch_portable_obs(
                            obs_root,
                            current_config.obs_ws_port,
                            last_obs_launch_at,
                        )
                        .await
                        {
                            tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
                        }
                        *pending_toggle_after_connect = true;
                        return ReconnectWaitOutcome::RetryNow;
                    }
                    Some(RecorderCmd::TriggerManualMark) => {
                        let _ = app.emit(
                            EVENT_APP_WARNING,
                            "OBS 未连接，无法记录手动标记",
                        );
                    }
                }
            }
        }
    }
}

async fn run_recorder_background_loop(
    app: AppHandle,
    app_root: PathBuf,
    display_size: DisplaySize,
    initial_config: AppConfig,
    initial_paths: ResolvedPaths,
    mut cmd_rx: mpsc::Receiver<RecorderCmd>,
) {
    let ffmpeg_bin = ffmpeg::resolve_ffmpeg_binary(&app_root);
    let env = Arc::new(RealSystemEnv::new(ffmpeg_bin.clone()));
    let obs_root = app_root.join("obs-portable");

    let available_encoders = tokio::task::spawn_blocking({
        let bin = ffmpeg_bin.clone();
        move || detect_available_ffmpeg_encoders(&bin)
    })
    .await
    .unwrap_or_default();
    let obs_encoder = obs_controller::select_obs_encoder(&available_encoders);
    info!(
        "Recorder task initialized (display={}x{}, obs_encoder={}, ffmpeg={})",
        display_size.width,
        display_size.height,
        obs_encoder.as_obs_id(),
        ffmpeg_bin.display()
    );

    let mut current_config = initial_config;
    let mut current_paths = initial_paths;
    let mut last_obs_launch_at: Option<tokio::time::Instant> = None;

    sync_portable_obs_if_present(
        &obs_root,
        display_size,
        &current_config,
        obs_encoder,
        &current_paths.cache_dir,
    );

    if maybe_launch_portable_obs(
        &obs_root,
        current_config.obs_ws_port,
        &mut last_obs_launch_at,
    )
    .await
    {
        tokio::time::sleep(OBS_LAUNCH_SETTLE_DELAY).await;
    }

    let mut logged_disconnect_once = false;
    let mut pending_toggle_after_connect = false;
    let mut warning_deduper = ObsWarningDeduper::default();

    loop {
        if !logged_disconnect_once {
            publish_obs_state(&app, ObsConnectionState::Connecting);
        }

        let ws_client = match ObsWsClient::connect(
            current_config.obs_ws_port,
            &current_config.obs_ws_password,
        )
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
                        &mut cmd_rx,
                        &mut current_config,
                        &mut current_paths,
                        &mut logged_disconnect_once,
                        &mut pending_toggle_after_connect,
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

        info!(
            "Connected to OBS WebSocket on 127.0.0.1:{}",
            current_config.obs_ws_port
        );

        if let Err(err) = ws_client
            .set_record_directory(&current_paths.cache_dir)
            .await
        {
            warn!("Failed to sync OBS record directory after connect: {err}");
        }
        if let Err(err) = ws_client.set_mic_muted(!current_config.record_mic).await {
            warn!("Failed to sync OBS mic mute state after connect: {err}");
        }

        let (event_tx, mut event_rx) = broadcast::channel::<RecorderEvent>(128);
        let mut coordinator = RecorderCoordinator::new(
            Arc::clone(&ws_client),
            Arc::clone(&env),
            current_config.clone(),
            current_paths.clone(),
            event_tx,
        );

        publish_obs_state(&app, coordinator.current_obs_state());

        let mut reconnect_needed = false;
        let mut reconnect_immediate = false;
        if pending_toggle_after_connect {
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
            drain_recorder_events(&app, &mut event_rx);
        }

        let mut tick_interval = tokio::time::interval(RECORDER_TICK_INTERVAL);
        tick_interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut ticks_since_health_check: u32 = 0;

        while !reconnect_needed {
            tokio::select! {
                _ = tick_interval.tick() => {
                    match coordinator.tick().await {
                        Ok(()) => {
                            warning_deduper.reset();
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
                    drain_recorder_events(&app, &mut event_rx);
                }
                recv_res = event_rx.recv() => {
                    match recv_res {
                        Ok(ev) => forward_recorder_event(&app, ev),
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!("Recorder event receiver lagged by {skipped} events");
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            reconnect_needed = true;
                        }
                    }
                }
                cmd = cmd_rx.recv() => {
                    match cmd {
                        None => {
                            info!("Recorder command channel closed; stopping recorder task");
                            return;
                        }
                        Some(RecorderCmd::UpdateConfig { config, paths }) => {
                            let config = *config;
                            let paths = *paths;
                            let ws_changed = config.obs_ws_port != current_config.obs_ws_port
                                || config.obs_ws_password != current_config.obs_ws_password;
                            let cache_changed = paths.cache_dir != current_paths.cache_dir;
                            let mic_changed = config.record_mic != current_config.record_mic;

                            current_config = config;
                            current_paths = paths;
                            warning_deduper.reset();

                            sync_portable_obs_if_present(
                                &obs_root,
                                display_size,
                                &current_config,
                                obs_encoder,
                                &current_paths.cache_dir,
                            );

                            if ws_changed {
                                info!("OBS WebSocket endpoint config changed; reconnecting");
                                reconnect_needed = true;
                                reconnect_immediate = true;
                                logged_disconnect_once = false;
                            } else {
                                if cache_changed {
                                    if let Err(err) = ws_client
                                        .set_record_directory(&current_paths.cache_dir)
                                        .await
                                    {
                                        warn!("Failed to update OBS record directory: {err}");
                                    }
                                }
                                if mic_changed {
                                    if let Err(err) = ws_client
                                        .set_mic_muted(!current_config.record_mic)
                                        .await
                                    {
                                        warn!("Failed to update OBS mic mute: {err}");
                                    }
                                }
                                coordinator.update_config(
                                    current_config.clone(),
                                    current_paths.clone(),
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
                            drain_recorder_events(&app, &mut event_rx);
                        }
                        Some(RecorderCmd::TriggerManualMark) => {
                            if matches!(
                                coordinator.current_obs_state(),
                                ObsConnectionState::Recording { .. }
                            ) {
                                coordinator.register_manual_mark();
                                drain_recorder_events(&app, &mut event_rx);
                            } else {
                                let _ = app.emit(
                                    EVENT_APP_WARNING,
                                    "当前未在录制中，请先开始录制后再打手动标记",
                                );
                            }
                        }
                    }
                }
            }
        }

        drain_recorder_events(&app, &mut event_rx);
        publish_obs_state(&app, ObsConnectionState::Disconnected);

        if !reconnect_immediate
            && matches!(
                wait_before_obs_reconnect(
                    &app,
                    &obs_root,
                    display_size,
                    obs_encoder,
                    &mut cmd_rx,
                    &mut current_config,
                    &mut current_paths,
                    &mut logged_disconnect_once,
                    &mut pending_toggle_after_connect,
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();

    let app_root = commands::resolve_app_root();
    let loaded = load_startup_config(&app_root);
    let initial_config = loaded.config.clone();
    let initial_paths = loaded.paths.clone();
    let initial_hotkey = initial_config.manual_hotkey.clone();

    let (recorder_tx, recorder_rx) = mpsc::channel::<RecorderCmd>(64);
    let app_state = AppState::new(app_root.clone(), loaded, recorder_tx);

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
                    let active_count = state.upload_jobs.active_count();
                    let force_exiting = state.force_exiting.load(Ordering::SeqCst);
                    if should_intercept_close(active_count, force_exiting) {
                        api.prevent_close();
                        let payload = CloseConfirmNeededPayload { active_count };
                        if let Err(err) = app.emit(EVENT_CLOSE_CONFIRM_NEEDED, &payload) {
                            warn!("Failed to emit close-confirm-needed event: {err}");
                        }
                    }
                }
            }
        })
        .setup(move |app| {
            let app_handle = app.handle().clone();

            commands::sync_asset_scope(&app_handle, &initial_paths);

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

            let display_size = detect_primary_display_size(&app_handle);
            let recorder_handle = app_handle.clone();
            tauri::async_runtime::spawn(run_recorder_background_loop(
                recorder_handle,
                app_root.clone(),
                display_size,
                initial_config.clone(),
                initial_paths.clone(),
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
}
