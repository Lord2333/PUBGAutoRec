use std::sync::atomic::Ordering;

use pubgautorec_core::obs_controller::ObsConnectionState;
use pubgautorec_core::APP_DISPLAY_VERSION;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::error::TrySendError;
use tracing::warn;

use crate::commands::{self, AppState, RecorderCmd};

pub const TRAY_ICON_ID: &str = "pubgautorec-main-tray";
pub const MENU_ID_OPEN_MAIN: &str = "tray-open-main";
pub const MENU_ID_PUBG_STATUS: &str = "tray-pubg-status";
pub const MENU_ID_RECORD_STATUS: &str = "tray-record-status";
pub const MENU_ID_TOGGLE_RECORD: &str = "tray-toggle-record";
pub const MENU_ID_OPEN_CLIPS: &str = "tray-open-clips";
pub const MENU_ID_EXIT: &str = "tray-exit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuLabels {
    pub open_main: String,
    pub pubg_status: String,
    pub record_status: String,
    pub toggle_record: String,
    pub open_clips: String,
    pub exit: String,
}

/// Formats the exact 6 system tray context-menu item labels for the current
/// PUBG process state and OBS connection/recording state.
pub fn format_tray_menu_labels(
    pubg_running: bool,
    obs_state: &ObsConnectionState,
) -> TrayMenuLabels {
    let pubg_status = if pubg_running {
        "PUBG 进程：运行中"
    } else {
        "PUBG 进程：未运行"
    };

    let (record_status, toggle_record) = match obs_state {
        ObsConnectionState::Recording { .. } => ("录制状态：录制中", "停止录制"),
        ObsConnectionState::Idle => ("录制状态：待命", "开始录制"),
        ObsConnectionState::Disconnected | ObsConnectionState::Connecting => {
            ("录制状态：未连接", "开始录制")
        }
    };

    TrayMenuLabels {
        open_main: "打开主页面".to_string(),
        pubg_status: pubg_status.to_string(),
        record_status: record_status.to_string(),
        toggle_record: toggle_record.to_string(),
        open_clips: "打开素材文件夹".to_string(),
        exit: "退出".to_string(),
    }
}

/// Formats the dynamic system tray hover tooltip (`PUBGAutoRec alpha0.4 - <状态>`).
pub fn format_tray_tooltip(obs_state: &ObsConnectionState) -> String {
    let suffix = match obs_state {
        ObsConnectionState::Recording { .. } => "录制中",
        ObsConnectionState::Idle => "待命",
        ObsConnectionState::Connecting => "连接中",
        ObsConnectionState::Disconnected => "未连接",
    };
    format!("PUBGAutoRec {APP_DISPLAY_VERSION} - {suffix}")
}

#[derive(Clone)]
pub struct TrayMenuHandles {
    pub tray_icon: TrayIcon<tauri::Wry>,
    pub open_main: MenuItem<tauri::Wry>,
    pub pubg_status: MenuItem<tauri::Wry>,
    pub record_status: MenuItem<tauri::Wry>,
    pub toggle_record: MenuItem<tauri::Wry>,
    pub open_clips: MenuItem<tauri::Wry>,
    pub exit: MenuItem<tauri::Wry>,
}

/// Restores, unminimizes, and focuses the main application window.
pub fn restore_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }

    if let Some((_, window)) = app.webview_windows().into_iter().next() {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Initializes the system tray icon with the exact 6 required menu items.
/// Returns `Err` gracefully on headless Linux environments where tray integration is unavailable.
pub fn setup_system_tray(app: &AppHandle) -> Result<TrayMenuHandles, String> {
    let (pubg_running, obs_state) = app
        .try_state::<AppState>()
        .map(|state| {
            (
                state.pubg_running.load(Ordering::SeqCst),
                state.snapshot_obs_state(),
            )
        })
        .unwrap_or((false, ObsConnectionState::Disconnected));

    let labels = format_tray_menu_labels(pubg_running, &obs_state);

    let open_main = MenuItem::with_id(
        app,
        MENU_ID_OPEN_MAIN,
        &labels.open_main,
        true,
        None::<&str>,
    )
    .map_err(|err| format!("Failed to create tray open_main menu item: {err}"))?;
    let pubg_status = MenuItem::with_id(
        app,
        MENU_ID_PUBG_STATUS,
        &labels.pubg_status,
        false,
        None::<&str>,
    )
    .map_err(|err| format!("Failed to create tray pubg_status menu item: {err}"))?;
    let record_status = MenuItem::with_id(
        app,
        MENU_ID_RECORD_STATUS,
        &labels.record_status,
        false,
        None::<&str>,
    )
    .map_err(|err| format!("Failed to create tray record_status menu item: {err}"))?;
    let toggle_record = MenuItem::with_id(
        app,
        MENU_ID_TOGGLE_RECORD,
        &labels.toggle_record,
        true,
        None::<&str>,
    )
    .map_err(|err| format!("Failed to create tray toggle_record menu item: {err}"))?;
    let open_clips = MenuItem::with_id(
        app,
        MENU_ID_OPEN_CLIPS,
        &labels.open_clips,
        true,
        None::<&str>,
    )
    .map_err(|err| format!("Failed to create tray open_clips menu item: {err}"))?;
    let exit = MenuItem::with_id(app, MENU_ID_EXIT, &labels.exit, true, None::<&str>)
        .map_err(|err| format!("Failed to create tray exit menu item: {err}"))?;

    let menu = Menu::with_items(
        app,
        &[
            &open_main,
            &pubg_status,
            &record_status,
            &toggle_record,
            &open_clips,
            &exit,
        ],
    )
    .map_err(|err| format!("Failed to build system tray menu: {err}"))?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ICON_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(format_tray_tooltip(&obs_state))
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            MENU_ID_OPEN_MAIN => {
                restore_main_window(app_handle);
            }
            MENU_ID_TOGGLE_RECORD => {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    match state
                        .recorder_tx
                        .try_send(RecorderCmd::ToggleManualRecording)
                    {
                        Ok(()) => {}
                        Err(TrySendError::Full(cmd)) => {
                            let tx = state.recorder_tx.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) = tx.send(cmd).await {
                                    warn!("Failed to send ToggleManualRecording from tray: {err}");
                                }
                            });
                        }
                        Err(TrySendError::Closed(_)) => {
                            warn!("Recorder command channel closed while toggling from tray");
                        }
                    }
                }
            }
            MENU_ID_OPEN_CLIPS => {
                if let Err(err) = commands::open_managed_folder_now(app_handle, "clips", None) {
                    warn!("Failed to open clips folder from tray: {err}");
                }
            }
            MENU_ID_EXIT => {
                commands::request_true_exit(app_handle, "exit");
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                restore_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    let tray_icon = builder
        .build(app)
        .map_err(|err| format!("Failed to create system tray icon: {err}"))?;

    Ok(TrayMenuHandles {
        tray_icon,
        open_main,
        pubg_status,
        record_status,
        toggle_record,
        open_clips,
        exit,
    })
}

/// Refreshes the dynamic tray menu item labels and tooltip from current `AppState`.
pub fn sync_tray_state(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };

    let handles = state.tray_menu.lock().ok().and_then(|guard| guard.clone());
    let Some(handles) = handles else {
        return;
    };

    let pubg_running = state.pubg_running.load(Ordering::SeqCst);
    let obs_state = state.snapshot_obs_state();
    let labels = format_tray_menu_labels(pubg_running, &obs_state);
    let tooltip = format_tray_tooltip(&obs_state);

    if let Err(err) = handles.pubg_status.set_text(&labels.pubg_status) {
        warn!("Failed to update tray pubg_status label: {err}");
    }
    if let Err(err) = handles.record_status.set_text(&labels.record_status) {
        warn!("Failed to update tray record_status label: {err}");
    }
    if let Err(err) = handles.toggle_record.set_text(&labels.toggle_record) {
        warn!("Failed to update tray toggle_record label: {err}");
    }
    if let Err(err) = handles.tray_icon.set_tooltip(Some(tooltip)) {
        warn!("Failed to update tray tooltip: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_labels_match_six_required_items_and_dynamic_states() {
        let labels = format_tray_menu_labels(
            true,
            &ObsConnectionState::Recording {
                started_at_utc_ms: 1,
            },
        );
        assert_eq!(labels.open_main, "打开主页面");
        assert_eq!(labels.pubg_status, "PUBG 进程：运行中");
        assert_eq!(labels.record_status, "录制状态：录制中");
        assert_eq!(labels.toggle_record, "停止录制");
        assert_eq!(labels.open_clips, "打开素材文件夹");
        assert_eq!(labels.exit, "退出");

        let idle = format_tray_menu_labels(false, &ObsConnectionState::Idle);
        assert_eq!(idle.open_main, "打开主页面");
        assert_eq!(idle.pubg_status, "PUBG 进程：未运行");
        assert_eq!(idle.record_status, "录制状态：待命");
        assert_eq!(idle.toggle_record, "开始录制");
        assert_eq!(idle.open_clips, "打开素材文件夹");
        assert_eq!(idle.exit, "退出");

        let disconnected = format_tray_menu_labels(false, &ObsConnectionState::Disconnected);
        assert_eq!(disconnected.record_status, "录制状态：未连接");
        assert_eq!(disconnected.toggle_record, "开始录制");

        let connecting = format_tray_menu_labels(true, &ObsConnectionState::Connecting);
        assert_eq!(connecting.pubg_status, "PUBG 进程：运行中");
        assert_eq!(connecting.record_status, "录制状态：未连接");
        assert_eq!(connecting.toggle_record, "开始录制");

        assert!(format_tray_tooltip(&ObsConnectionState::Recording {
            started_at_utc_ms: 1
        })
        .contains("录制中"));
        assert!(format_tray_tooltip(&ObsConnectionState::Idle).contains("待命"));
        assert!(format_tray_tooltip(&ObsConnectionState::Disconnected).contains("未连接"));
    }
}
