use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::config::{AppConfig, CaptureMode, RecordResolution};
use crate::AppError;

pub const OBS_PROFILE_NAME: &str = "PUBGAutoRec";
pub const OBS_SCENE_COLLECTION_NAME: &str = "PUBGAutoRec";
pub const OBS_SCENE_NAME: &str = "PUBGAutoRec";
pub const OBS_DESKTOP_AUDIO_NAME: &str = "Desktop Audio";
pub const OBS_MIC_INPUT_NAME: &str = "Mic/Aux";

const OBS_WS_RPC_VERSION: u32 = 1;
const OBS_WS_OP_HELLO: u64 = 0;
const OBS_WS_OP_IDENTIFY: u64 = 1;
const OBS_WS_OP_IDENTIFIED: u64 = 2;
const OBS_WS_OP_EVENT: u64 = 5;
const OBS_WS_OP_REQUEST: u64 = 6;
const OBS_WS_OP_REQUEST_RESPONSE: u64 = 7;

/// Event subscription bitmask covering `Outputs` (`1 << 6 = 64`), which includes
/// `RecordStateChanged` (`OBS_WEBSOCKET_OUTPUT_STARTED`).
const OBS_WS_EVENT_SUBSCRIPTION_OUTPUTS: u32 = 1 << 6;
const OBS_OUTPUT_STATE_STARTED: &str = "OBS_WEBSOCKET_OUTPUT_STARTED";

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WS_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WS_STOP_RECORD_TIMEOUT: Duration = Duration::from_secs(30);
const RECORD_STARTED_EVENT_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsEncoder {
    JimNvenc,
    AmdAmfH264,
    ObsQsv11,
    ObsX264,
}

impl ObsEncoder {
    pub fn as_obs_id(&self) -> &'static str {
        match self {
            ObsEncoder::JimNvenc => "jim_nvenc",
            ObsEncoder::AmdAmfH264 => "amd_amf_h264",
            ObsEncoder::ObsQsv11 => "obs_qsv11",
            ObsEncoder::ObsX264 => "obs_x264",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ObsConnectionState {
    Disconnected,
    Connecting,
    Idle,
    Recording { started_at_utc_ms: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySize {
    pub width: u32,
    pub height: u32,
}

impl Default for DisplaySize {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
        }
    }
}

fn round_to_even(value: f64) -> u32 {
    let even = ((value / 2.0).round() as i64) * 2;
    even.max(2) as u32
}

/// Computes the OBS recording output resolution by capping height at `1080`
/// (`RecordResolution::NativeCap1080p`) or `1440` (`RecordResolution::Native`),
/// preserving display aspect ratio without upscaling, and rounding both
/// dimensions to even integers `>= 2`.
pub fn compute_recording_resolution(display: DisplaySize, mode: RecordResolution) -> (u32, u32) {
    if display.width == 0 || display.height == 0 {
        return (1920, 1080);
    }

    let max_height = match mode {
        RecordResolution::NativeCap1080p => 1080u32,
        RecordResolution::Native => 1440u32,
    };

    if display.height > max_height {
        let scale = max_height as f64 / display.height as f64;
        let out_w = round_to_even(display.width as f64 * scale);
        let out_h = round_to_even(max_height as f64);
        (out_w, out_h)
    } else {
        let out_w = round_to_even(display.width as f64);
        let out_h = round_to_even(display.height as f64).min(max_height);
        (out_w, out_h)
    }
}

/// Selects the highest-priority H.264 encoder supported by the host:
/// `jim_nvenc -> amd_amf_h264 -> obs_qsv11 -> obs_x264`.
/// Accepts both FFmpeg encoder identifiers (e.g. `h264_nvenc`, `h264_amf`, `h264_qsv`)
/// and OBS encoder IDs (e.g. `jim_nvenc`, `amd_amf_h264`, `obs_qsv11`).
pub fn select_obs_encoder(available_encoders: &[String]) -> ObsEncoder {
    let lowered: Vec<String> = available_encoders
        .iter()
        .map(|enc| enc.to_ascii_lowercase())
        .collect();

    if lowered.iter().any(|e| e.contains("nvenc")) {
        ObsEncoder::JimNvenc
    } else if lowered.iter().any(|e| e.contains("amf")) {
        ObsEncoder::AmdAmfH264
    } else if lowered.iter().any(|e| e.contains("qsv")) {
        ObsEncoder::ObsQsv11
    } else {
        ObsEncoder::ObsX264
    }
}

/// Returns the fixed launch flags for portable OBS Studio 30.2.3.
pub fn obs_launch_args() -> &'static [&'static str] {
    &[
        "--portable",
        "--minimize-to-tray",
        "--disable-updater",
        "--multi",
    ]
}

/// Renders the OBS profile `basic.ini` with dynamic display/output resolution,
/// FPS, selected hardware encoder, MP4 format, cache output path, `keyint_sec=1`,
/// and Track 1 audio mixing.
pub fn render_basic_ini(
    display: DisplaySize,
    config: &AppConfig,
    encoder: ObsEncoder,
    cache_dir: &Path,
) -> String {
    let base_cx = if display.width == 0 {
        1920
    } else {
        round_to_even(display.width as f64)
    };
    let base_cy = if display.height == 0 {
        1080
    } else {
        round_to_even(display.height as f64)
    };
    let (out_cx, out_cy) = compute_recording_resolution(display, config.record_resolution);
    let fps = config.record_fps.max(1);
    let encoder_id = encoder.as_obs_id();
    let normalized_cache = cache_dir.to_string_lossy().replace('\\', "/");

    format!(
        "[General]\n\
Name={OBS_PROFILE_NAME}\n\
\n\
[Video]\n\
BaseCX={base_cx}\n\
BaseCY={base_cy}\n\
OutputCX={out_cx}\n\
OutputCY={out_cy}\n\
FPSType=1\n\
FPSInt={fps}\n\
ScaleType=bicubic\n\
ColorFormat=NV12\n\
ColorSpace=709\n\
ColorRange=Partial\n\
\n\
[Audio]\n\
SampleRate=48000\n\
ChannelSetup=Stereo\n\
\n\
[Output]\n\
Mode=Advanced\n\
\n\
[SimpleOutput]\n\
FilePath={normalized_cache}\n\
RecFormat2=mp4\n\
RecEncoder={encoder_id}\n\
\n\
[AdvOut]\n\
TrackIndex=1\n\
RecType=Standard\n\
RecFilePath={normalized_cache}\n\
FilePath={normalized_cache}\n\
RecFormat2=mp4\n\
RecEncoder={encoder_id}\n\
RecTracks=1\n\
Track1Bitrate=192\n\
Track1Name=PUBGAutoRec Track 1\n\
RecSplitFile=false\n\
keyint_sec=1\n"
    )
}

fn render_record_encoder_json(encoder: ObsEncoder) -> String {
    let payload = match encoder {
        ObsEncoder::JimNvenc => json!({
            "rate_control": "CQP",
            "cqp": 21,
            "keyint_sec": 1,
            "preset2": "p4",
            "multipass": "qres",
            "profile": "high"
        }),
        ObsEncoder::AmdAmfH264 => json!({
            "rate_control": "CQP",
            "cqp": 21,
            "keyint_sec": 1,
            "preset": "balanced",
            "profile": "high"
        }),
        ObsEncoder::ObsQsv11 => json!({
            "rate_control": "ICQ",
            "icq_quality": 21,
            "keyint_sec": 1,
            "target_usage": "TU4",
            "profile": "high"
        }),
        ObsEncoder::ObsX264 => json!({
            "rate_control": "CRF",
            "crf": 21,
            "keyint_sec": 1,
            "preset": "veryfast",
            "profile": "high"
        }),
    };
    serde_json::to_string_pretty(&payload).expect("static encoder JSON serialization cannot fail")
}

/// Renders a valid OBS Studio 30.2.3 scene collection JSON containing either
/// `game_capture` targeting `TslGame.exe` (`CaptureMode::Game`) or
/// `monitor_capture` (`CaptureMode::Display`), along with `wasapi_output_capture`
/// (Desktop Audio) and `wasapi_input_capture` (Mic/Aux) both routed to Track 1.
pub fn render_scene_json(capture_mode: CaptureMode) -> String {
    let (video_source_name, video_source_id, video_settings) = match capture_mode {
        CaptureMode::Game => (
            "PUBG Game Capture",
            "game_capture",
            json!({
                "capture_mode": "window",
                "window": "PUBG: BATTLEGROUNDS:UnrealWindow:TslGame.exe",
                "priority": 2,
                "capture_cursor": true,
                "anti_cheat_hook": true,
                "hook_rate": 2
            }),
        ),
        CaptureMode::Display => (
            "PUBG Display Capture",
            "monitor_capture",
            json!({
                "method": 0,
                "capture_cursor": true
            }),
        ),
    };

    let scene = json!({
        "name": OBS_SCENE_COLLECTION_NAME,
        "current_scene": OBS_SCENE_NAME,
        "current_program_scene": OBS_SCENE_NAME,
        "scene_order": [
            { "name": OBS_SCENE_NAME }
        ],
        "current_transition": "Cut",
        "transition_duration": 0,
        "transitions": [],
        "sources": [
            {
                "name": video_source_name,
                "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000001",
                "id": video_source_id,
                "versioned_id": video_source_id,
                "enabled": true,
                "muted": false,
                "mixers": 0,
                "settings": video_settings
            },
            {
                "name": OBS_DESKTOP_AUDIO_NAME,
                "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000002",
                "id": "wasapi_output_capture",
                "versioned_id": "wasapi_output_capture",
                "enabled": true,
                "muted": false,
                "mixers": 1,
                "volume": 1.0,
                "settings": {
                    "device_id": "default",
                    "use_device_timing": false
                }
            },
            {
                "name": OBS_MIC_INPUT_NAME,
                "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000003",
                "id": "wasapi_input_capture",
                "versioned_id": "wasapi_input_capture",
                "enabled": true,
                "muted": false,
                "mixers": 1,
                "volume": 1.0,
                "settings": {
                    "device_id": "default",
                    "use_device_timing": false
                }
            },
            {
                "name": OBS_SCENE_NAME,
                "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000000",
                "id": "scene",
                "versioned_id": "scene",
                "enabled": true,
                "settings": {
                    "id_counter": 3,
                    "custom_size": false,
                    "items": [
                        {
                            "id": 1,
                            "name": video_source_name,
                            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000001",
                            "visible": true,
                            "locked": false,
                            "pos": { "x": 0.0, "y": 0.0 },
                            "scale": { "x": 1.0, "y": 1.0 }
                        },
                        {
                            "id": 2,
                            "name": OBS_DESKTOP_AUDIO_NAME,
                            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000002",
                            "visible": true,
                            "locked": false
                        },
                        {
                            "id": 3,
                            "name": OBS_MIC_INPUT_NAME,
                            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000003",
                            "visible": true,
                            "locked": false
                        }
                    ]
                }
            }
        ]
    });

    serde_json::to_string_pretty(&scene).expect("static OBS scene JSON serialization cannot fail")
}

fn render_global_ini() -> String {
    format!(
        "[General]\n\
FirstRun=true\n\
Pre19Defaults=false\n\
LastVersion=503447555\n\
EnableAutoUpdates=false\n\
MinimizeToTray=true\n\
ConfirmOnExit=false\n\
\n\
[Basic]\n\
Profile={OBS_PROFILE_NAME}\n\
ProfileDir={OBS_PROFILE_NAME}\n\
SceneCollection={OBS_SCENE_COLLECTION_NAME}\n\
SceneCollectionFile={OBS_SCENE_COLLECTION_NAME}\n\
\n\
[BasicWindow]\n\
SysTrayEnabled=true\n\
SysTrayWhenStarted=true\n\
SysTrayMinimizeToTray=true\n\
WarnBeforeStartingStream=false\n\
WarnBeforeStoppingStream=false\n\
WarnBeforeStoppingRecord=false\n"
    )
}

fn render_obs_websocket_config_json(port: u16, password: &str) -> String {
    let auth_required = !password.is_empty();
    let cfg = json!({
        "alerts_enabled": false,
        "auth_required": auth_required,
        "first_load": false,
        "server_enabled": true,
        "server_password": password,
        "server_port": port
    });
    serde_json::to_string_pretty(&cfg).expect("static obs-websocket JSON serialization cannot fail")
}

fn write_file_atomic(target: &Path, contents: &str) -> Result<(), AppError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        "{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("obs_cfg")
    );
    let tmp_path = target.with_file_name(tmp_name);
    fs::write(&tmp_path, contents)?;
    fs::rename(&tmp_path, target)?;
    Ok(())
}

/// Synchronizes portable OBS 30.2.3 configuration files under `obs_root`:
/// - `portable_mode.txt`
/// - `config/obs-studio/global.ini`
/// - `config/obs-studio/basic/profiles/PUBGAutoRec/basic.ini`
/// - `config/obs-studio/basic/profiles/PUBGAutoRec/recordEncoder.json`
/// - `config/obs-studio/basic/scenes/PUBGAutoRec.json`
/// - `config/obs-studio/plugin_config/obs-websocket/config.json`
pub fn sync_obs_portable_config(
    obs_root: &Path,
    display: DisplaySize,
    config: &AppConfig,
    encoder: ObsEncoder,
    cache_dir: &Path,
) -> Result<(), AppError> {
    fs::create_dir_all(obs_root)?;

    let portable_marker = obs_root.join("portable_mode.txt");
    write_file_atomic(&portable_marker, "# PUBGAutoRec portable OBS mode\n")?;

    let obs_cfg_root = obs_root.join("config").join("obs-studio");

    let global_ini_path = obs_cfg_root.join("global.ini");
    write_file_atomic(&global_ini_path, &render_global_ini())?;

    let profile_dir = obs_cfg_root
        .join("basic")
        .join("profiles")
        .join(OBS_PROFILE_NAME);
    let basic_ini_path = profile_dir.join("basic.ini");
    write_file_atomic(
        &basic_ini_path,
        &render_basic_ini(display, config, encoder, cache_dir),
    )?;

    let record_encoder_path = profile_dir.join("recordEncoder.json");
    write_file_atomic(&record_encoder_path, &render_record_encoder_json(encoder))?;

    let scene_path = obs_cfg_root
        .join("basic")
        .join("scenes")
        .join(format!("{OBS_SCENE_COLLECTION_NAME}.json"));
    write_file_atomic(&scene_path, &render_scene_json(config.capture_mode))?;

    let ws_cfg_path = obs_cfg_root
        .join("plugin_config")
        .join("obs-websocket")
        .join("config.json");
    write_file_atomic(
        &ws_cfg_path,
        &render_obs_websocket_config_json(config.obs_ws_port, &config.obs_ws_password),
    )?;

    Ok(())
}

/// Spawns portable `obs64.exe` with `obs_launch_args()` on Windows if the
/// binary is present under `<obs_root>/bin/64bit/obs64.exe` (or
/// `<obs_root>/obs-portable/bin/64bit/obs64.exe`).
/// Returns `Ok(true)` if spawned, or `Ok(false)` gracefully on non-Windows or
/// when the binary is absent.
pub fn ensure_obs_running(obs_root: &Path) -> Result<bool, AppError> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = obs_root;
        Ok(false)
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let direct = obs_root.join("bin").join("64bit").join("obs64.exe");
        let nested = obs_root
            .join("obs-portable")
            .join("bin")
            .join("64bit")
            .join("obs64.exe");

        let exe_path = if direct.is_file() {
            direct
        } else if nested.is_file() {
            nested
        } else {
            tracing::warn!(
                "Portable OBS executable not found under {}",
                obs_root.display()
            );
            return Ok(false);
        };

        let mut cmd = std::process::Command::new(&exe_path);
        cmd.args(obs_launch_args())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(parent) = exe_path.parent() {
            cmd.current_dir(parent);
        }

        cmd.spawn().map_err(|e| {
            AppError::Obs(format!(
                "Failed to spawn portable OBS at {}: {e}",
                exe_path.display()
            ))
        })?;

        Ok(true)
    }
}

/// Computes the obs-websocket v5 authentication response string:
/// `base64(sha256(base64(sha256(password + salt)) + challenge))`.
pub fn compute_obs_ws_auth(password: &str, salt: &str, challenge: &str) -> String {
    let mut secret_hasher = Sha256::new();
    secret_hasher.update(password.as_bytes());
    secret_hasher.update(salt.as_bytes());
    let base64_secret = BASE64_STANDARD.encode(secret_hasher.finalize());

    let mut auth_hasher = Sha256::new();
    auth_hasher.update(base64_secret.as_bytes());
    auth_hasher.update(challenge.as_bytes());
    BASE64_STANDARD.encode(auth_hasher.finalize())
}

#[async_trait]
pub trait ObsClient: Send + Sync {
    async fn set_record_directory(&self, dir: &Path) -> Result<(), AppError>;
    async fn set_mic_muted(&self, muted: bool) -> Result<(), AppError>;
    async fn start_record(&self) -> Result<i64, AppError>;
    async fn stop_record(&self) -> Result<PathBuf, AppError>;
    async fn is_recording(&self) -> Result<bool, AppError>;
}

#[derive(Default)]
struct SharedWaiters {
    pending_requests: HashMap<String, oneshot::Sender<Result<Value, AppError>>>,
    next_record_waiter_id: u64,
    record_started_waiter: Option<(u64, oneshot::Sender<i64>)>,
}

pub struct ObsWsClient {
    out_tx: mpsc::UnboundedSender<Message>,
    waiters: Arc<Mutex<SharedWaiters>>,
    reader_handle: JoinHandle<()>,
    writer_handle: JoinHandle<()>,
}

impl std::fmt::Debug for ObsWsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsWsClient").finish_non_exhaustive()
    }
}

impl Drop for ObsWsClient {
    fn drop(&mut self) {
        self.reader_handle.abort();
        self.writer_handle.abort();
    }
}

async fn read_handshake_json<S>(ws: &mut S) -> Result<Value, AppError>
where
    S: futures_util::Stream<
            Item = Result<Message, tokio_tungstenite::tungstenite::Error>,
        > + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    tokio::time::timeout(WS_CONNECT_TIMEOUT, async {
        while let Some(item) = ws.next().await {
            match item {
                Ok(Message::Text(text)) => {
                    let parsed: Value = serde_json::from_str(&text).map_err(|e| {
                        AppError::Obs(format!("Invalid JSON during OBS WS handshake: {e}"))
                    })?;
                    return Ok(parsed);
                }
                Ok(Message::Ping(payload)) => {
                    ws.send(Message::Pong(payload)).await.map_err(|e| {
                        AppError::Obs(format!("Failed to reply Pong during handshake: {e}"))
                    })?;
                }
                Ok(Message::Close(frame)) => {
                    return Err(AppError::Obs(format!(
                        "OBS WebSocket closed during handshake: {frame:?}"
                    )));
                }
                Ok(_) => {}
                Err(err) => {
                    return Err(AppError::Obs(format!(
                        "OBS WebSocket error during handshake: {err}"
                    )));
                }
            }
        }
        Err(AppError::Obs(
            "OBS WebSocket closed unexpectedly during handshake".to_string(),
        ))
    })
    .await
    .map_err(|_| AppError::Obs("Timed out during OBS WebSocket v5 handshake".to_string()))?
}

fn handle_ws_message(waiters: &Arc<Mutex<SharedWaiters>>, msg: Value) {
    let Some(op) = msg.get("op").and_then(Value::as_u64) else {
        return;
    };
    let Some(data) = msg.get("d") else {
        return;
    };

    match op {
        OBS_WS_OP_REQUEST_RESPONSE => {
            let Some(req_id) = data.get("requestId").and_then(Value::as_str) else {
                return;
            };
            let sender = waiters
                .lock()
                .ok()
                .and_then(|mut guard| guard.pending_requests.remove(req_id));
            let Some(tx) = sender else {
                return;
            };

            let status = data.get("requestStatus");
            let ok = status
                .and_then(|s| s.get("result"))
                .and_then(Value::as_bool)
                .unwrap_or(false);

            if ok {
                let response_data = data.get("responseData").cloned().unwrap_or(Value::Null);
                let _ = tx.send(Ok(response_data));
            } else {
                let req_type = data
                    .get("requestType")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let code = status
                    .and_then(|s| s.get("code"))
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                let comment = status
                    .and_then(|s| s.get("comment"))
                    .and_then(Value::as_str)
                    .unwrap_or("request rejected");
                let _ = tx.send(Err(AppError::Obs(format!(
                    "OBS request {req_type} failed (code {code}): {comment}"
                ))));
            }
        }
        OBS_WS_OP_EVENT => {
            let event_type = data.get("eventType").and_then(Value::as_str);
            if event_type == Some("RecordStateChanged") {
                let output_state = data
                    .get("eventData")
                    .and_then(|ed| ed.get("outputState"))
                    .and_then(Value::as_str);
                if output_state == Some(OBS_OUTPUT_STATE_STARTED) {
                    let now_ms = Utc::now().timestamp_millis();
                    if let Ok(mut guard) = waiters.lock() {
                        if let Some((_, tx)) = guard.record_started_waiter.take() {
                            let _ = tx.send(now_ms);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

impl ObsWsClient {
    /// Connects to `ws://127.0.0.1:<port>` and performs the obs-websocket v5
    /// handshake (`Op 0 Hello` -> optional SHA-256 auth -> `Op 1 Identify`
    /// subscribing to Outputs -> `Op 2 Identified`).
    pub async fn connect(port: u16, password: &str) -> Result<Self, AppError> {
        let url = format!("ws://127.0.0.1:{port}");
        let (mut ws_stream, _) =
            tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(url.as_str()))
                .await
                .map_err(|_| AppError::Obs(format!("Timed out connecting to OBS at {url}")))?
                .map_err(|e| AppError::Obs(format!("Failed to connect to OBS at {url}: {e}")))?;

        let hello = read_handshake_json(&mut ws_stream).await?;
        if hello.get("op").and_then(Value::as_u64) != Some(OBS_WS_OP_HELLO) {
            return Err(AppError::Obs(format!(
                "Expected OBS WS Op 0 Hello, got: {hello}"
            )));
        }

        let auth_string = hello
            .get("d")
            .and_then(|d| d.get("authentication"))
            .and_then(Value::as_object)
            .map(|auth_obj| -> Result<String, AppError> {
                let salt = auth_obj
                    .get("salt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::Obs("OBS Hello authentication missing salt".to_string())
                    })?;
                let challenge = auth_obj
                    .get("challenge")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::Obs("OBS Hello authentication missing challenge".to_string())
                    })?;
                Ok(compute_obs_ws_auth(password, salt, challenge))
            })
            .transpose()?;

        let mut identify_data = serde_json::Map::new();
        identify_data.insert("rpcVersion".to_string(), json!(OBS_WS_RPC_VERSION));
        identify_data.insert(
            "eventSubscriptions".to_string(),
            json!(OBS_WS_EVENT_SUBSCRIPTION_OUTPUTS),
        );
        if let Some(auth) = auth_string {
            identify_data.insert("authentication".to_string(), json!(auth));
        }

        let identify_frame = json!({
            "op": OBS_WS_OP_IDENTIFY,
            "d": Value::Object(identify_data),
        });

        ws_stream
            .send(Message::Text(identify_frame.to_string().into()))
            .await
            .map_err(|e| AppError::Obs(format!("Failed to send OBS Op 1 Identify: {e}")))?;

        let identified = read_handshake_json(&mut ws_stream).await?;
        if identified.get("op").and_then(Value::as_u64) != Some(OBS_WS_OP_IDENTIFIED) {
            return Err(AppError::Obs(format!(
                "Expected OBS WS Op 2 Identified, got: {identified}"
            )));
        }

        let (mut ws_write, mut ws_read) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let waiters = Arc::new(Mutex::new(SharedWaiters::default()));

        let writer_handle = tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if let Err(err) = ws_write.send(msg).await {
                    tracing::debug!("OBS WebSocket writer stopped: {err}");
                    break;
                }
            }
        });

        let reader_waiters = Arc::clone(&waiters);
        let reader_out_tx = out_tx.clone();
        let reader_handle = tokio::spawn(async move {
            while let Some(frame) = ws_read.next().await {
                match frame {
                    Ok(Message::Text(text)) => match serde_json::from_str::<Value>(&text) {
                        Ok(val) => handle_ws_message(&reader_waiters, val),
                        Err(err) => {
                            tracing::warn!("Ignoring malformed OBS WS JSON frame: {err}");
                        }
                    },
                    Ok(Message::Ping(payload)) => {
                        let _ = reader_out_tx.send(Message::Pong(payload));
                    }
                    Ok(Message::Close(reason)) => {
                        tracing::info!("OBS WebSocket closed by server: {reason:?}");
                        break;
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!("OBS WebSocket read error: {err}");
                        break;
                    }
                }
            }

            if let Ok(mut guard) = reader_waiters.lock() {
                for (_, tx) in guard.pending_requests.drain() {
                    let _ = tx.send(Err(AppError::Obs(
                        "OBS WebSocket connection closed".to_string(),
                    )));
                }
                guard.record_started_waiter = None;
            }
        });

        Ok(Self {
            out_tx,
            waiters,
            reader_handle,
            writer_handle,
        })
    }

    async fn send_request(
        &self,
        request_type: &str,
        request_data: Option<Value>,
    ) -> Result<Value, AppError> {
        self.send_request_with_timeout(request_type, request_data, WS_REQUEST_TIMEOUT)
            .await
    }

    async fn send_request_with_timeout(
        &self,
        request_type: &str,
        request_data: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, AppError> {
        let request_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();

        {
            let mut guard = self
                .waiters
                .lock()
                .map_err(|_| AppError::Obs("OBS waiter lock poisoned".to_string()))?;
            guard.pending_requests.insert(request_id.clone(), tx);
        }

        let mut d = serde_json::Map::new();
        d.insert("requestType".to_string(), json!(request_type));
        d.insert("requestId".to_string(), json!(request_id));
        if let Some(rd) = request_data {
            d.insert("requestData".to_string(), rd);
        }

        let payload = json!({
            "op": OBS_WS_OP_REQUEST,
            "d": Value::Object(d),
        });

        if self
            .out_tx
            .send(Message::Text(payload.to_string().into()))
            .is_err()
        {
            if let Ok(mut guard) = self.waiters.lock() {
                guard.pending_requests.remove(&request_id);
            }
            return Err(AppError::Obs(
                "OBS WebSocket writer channel closed".to_string(),
            ));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(AppError::Obs(format!(
                "OBS WebSocket closed while awaiting {request_type}"
            ))),
            Err(_) => {
                if let Ok(mut guard) = self.waiters.lock() {
                    guard.pending_requests.remove(&request_id);
                }
                Err(AppError::Obs(format!(
                    "Timed out waiting for OBS response to {request_type}"
                )))
            }
        }
    }
}

#[async_trait]
impl ObsClient for ObsWsClient {
    async fn set_record_directory(&self, dir: &Path) -> Result<(), AppError> {
        let record_dir = dir.to_string_lossy().to_string();
        self.send_request(
            "SetRecordDirectory",
            Some(json!({ "recordDirectory": record_dir })),
        )
        .await?;
        Ok(())
    }

    async fn set_mic_muted(&self, muted: bool) -> Result<(), AppError> {
        self.send_request(
            "SetInputMute",
            Some(json!({
                "inputName": OBS_MIC_INPUT_NAME,
                "inputMuted": muted
            })),
        )
        .await?;
        Ok(())
    }

    async fn start_record(&self) -> Result<i64, AppError> {
        let (started_tx, started_rx) = oneshot::channel();
        let waiter_id = {
            let mut guard = self
                .waiters
                .lock()
                .map_err(|_| AppError::Obs("OBS waiter lock poisoned".to_string()))?;
            guard.next_record_waiter_id = guard.next_record_waiter_id.wrapping_add(1);
            let id = guard.next_record_waiter_id;
            guard.record_started_waiter = Some((id, started_tx));
            id
        };

        let rpc_res = self.send_request("StartRecord", None).await;
        let ack_ts = Utc::now().timestamp_millis();

        if let Err(err) = rpc_res {
            if let Ok(mut guard) = self.waiters.lock() {
                if guard
                    .record_started_waiter
                    .as_ref()
                    .is_some_and(|(id, _)| *id == waiter_id)
                {
                    guard.record_started_waiter = None;
                }
            }
            return Err(err);
        }

        match tokio::time::timeout(RECORD_STARTED_EVENT_TIMEOUT, started_rx).await {
            Ok(Ok(event_ts)) => Ok(event_ts),
            _ => {
                if let Ok(mut guard) = self.waiters.lock() {
                    if guard
                        .record_started_waiter
                        .as_ref()
                        .is_some_and(|(id, _)| *id == waiter_id)
                    {
                        guard.record_started_waiter = None;
                    }
                }
                tracing::debug!(
                    "OBS RecordStateChanged(OBS_WEBSOCKET_OUTPUT_STARTED) not received within {}ms; using ACK timestamp {}",
                    RECORD_STARTED_EVENT_TIMEOUT.as_millis(),
                    ack_ts
                );
                Ok(ack_ts)
            }
        }
    }

    async fn stop_record(&self) -> Result<PathBuf, AppError> {
        let data = self
            .send_request_with_timeout("StopRecord", None, WS_STOP_RECORD_TIMEOUT)
            .await?;
        let output_path = data
            .get("outputPath")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Obs("OBS StopRecord response missing outputPath".to_string())
            })?;
        Ok(PathBuf::from(output_path))
    }

    async fn is_recording(&self) -> Result<bool, AppError> {
        let data = self.send_request("GetRecordStatus", None).await?;
        data.get("outputActive")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                AppError::Obs("OBS GetRecordStatus response missing outputActive".to_string())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[test]
    fn resolution_caps_at_1080p_or_1440p_preserving_aspect() {
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 2560,
                    height: 1440
                },
                RecordResolution::NativeCap1080p
            ),
            (1920, 1080)
        );
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 2560,
                    height: 1440
                },
                RecordResolution::Native
            ),
            (2560, 1440)
        );
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 3840,
                    height: 2160
                },
                RecordResolution::Native
            ),
            (2560, 1440)
        );
        // Ultrawide preserves aspect ratio and rounds to even dimensions
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 3440,
                    height: 1440
                },
                RecordResolution::NativeCap1080p
            ),
            (2580, 1080)
        );
        // Does not upscale displays below cap
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 1280,
                    height: 720
                },
                RecordResolution::NativeCap1080p
            ),
            (1280, 720)
        );
        // Odd and tiny dimensions round to even integers >= 2
        let (odd_w, odd_h) = compute_recording_resolution(
            DisplaySize {
                width: 1365,
                height: 767,
            },
            RecordResolution::NativeCap1080p,
        );
        assert_eq!(odd_w % 2, 0);
        assert_eq!(odd_h % 2, 0);
        assert!(odd_w >= 2 && odd_h >= 2);
        assert_eq!(
            compute_recording_resolution(
                DisplaySize {
                    width: 1,
                    height: 1
                },
                RecordResolution::Native
            ),
            (2, 2)
        );
    }

    #[test]
    fn selects_encoder_in_priority_order() {
        assert_eq!(
            select_obs_encoder(&["libx264".into(), "h264_nvenc".into()]),
            ObsEncoder::JimNvenc
        );
        assert_eq!(
            select_obs_encoder(&["h264_amf".into(), "h264_qsv".into()]),
            ObsEncoder::AmdAmfH264
        );
        assert_eq!(
            select_obs_encoder(&["h264_qsv".into()]),
            ObsEncoder::ObsQsv11
        );
        assert_eq!(select_obs_encoder(&[]), ObsEncoder::ObsX264);

        // Also supports native OBS encoder IDs case-insensitively
        assert_eq!(
            select_obs_encoder(&["obs_x264".into(), "AMD_AMF_H264".into()]),
            ObsEncoder::AmdAmfH264
        );
        assert_eq!(ObsEncoder::JimNvenc.as_obs_id(), "jim_nvenc");
        assert_eq!(ObsEncoder::AmdAmfH264.as_obs_id(), "amd_amf_h264");
        assert_eq!(ObsEncoder::ObsQsv11.as_obs_id(), "obs_qsv11");
        assert_eq!(ObsEncoder::ObsX264.as_obs_id(), "obs_x264");
    }

    #[test]
    fn renders_basic_ini_with_1s_keyint_and_scene_json_for_game_vs_display() {
        let cfg = AppConfig::default();
        let ini = render_basic_ini(
            DisplaySize {
                width: 2560,
                height: 1440,
            },
            &cfg,
            ObsEncoder::JimNvenc,
            Path::new("D:/cache"),
        );
        assert!(ini.contains("BaseCX=2560"));
        assert!(ini.contains("BaseCY=1440"));
        assert!(ini.contains("OutputCX=1920"));
        assert!(ini.contains("OutputCY=1080"));
        assert!(ini.contains("FPSInt=60"));
        assert!(ini.contains("RecEncoder=jim_nvenc"));
        assert!(ini.contains("RecFormat2=mp4"));
        assert!(ini.contains("FilePath=D:/cache"));
        assert!(ini.contains("keyint_sec=1"));
        assert!(ini.contains("RecTracks=1") && ini.contains("TrackIndex=1"));
        assert!(!ini.contains("faststart"));

        let game_scene = render_scene_json(CaptureMode::Game);
        assert!(game_scene.contains("\"game_capture\"") && game_scene.contains("TslGame.exe"));
        let game_val: Value = serde_json::from_str(&game_scene).expect("valid game scene JSON");
        assert_eq!(game_val["current_transition"], "Cut");
        assert_eq!(game_val["transition_duration"], 0);
        assert_eq!(game_val["transitions"], json!([]));
        let sources = game_val["sources"].as_array().expect("sources array");
        let desktop = sources
            .iter()
            .find(|s| s["id"] == "wasapi_output_capture")
            .expect("desktop audio source");
        let mic = sources
            .iter()
            .find(|s| s["id"] == "wasapi_input_capture")
            .expect("mic audio source");
        assert_eq!(desktop["mixers"], 1);
        assert_eq!(mic["mixers"], 1);
        assert_eq!(mic["name"], OBS_MIC_INPUT_NAME);

        let disp_scene = render_scene_json(CaptureMode::Display);
        assert!(disp_scene.contains("\"monitor_capture\""));
        assert!(!disp_scene.contains("\"game_capture\""));
        let disp_val: Value = serde_json::from_str(&disp_scene).expect("valid display scene JSON");
        assert_eq!(disp_val["current_transition"], "Cut");
        assert_eq!(disp_val["transition_duration"], 0);
        assert_eq!(disp_val["transitions"], json!([]));
        assert!(disp_val["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "wasapi_output_capture" && s["mixers"] == 1));

        assert_eq!(
            obs_launch_args(),
            &[
                "--portable",
                "--minimize-to-tray",
                "--disable-updater",
                "--multi"
            ]
        );
    }

    #[tokio::test]
    async fn obs_ws_client_completes_v5_handshake_and_captures_output_started_ts() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();

            // Op 0 Hello (no auth)
            let hello = json!({
                "op": 0,
                "d": {
                    "obsWebSocketVersion": "5.5.2",
                    "rpcVersion": 1
                }
            });
            ws.send(Message::Text(hello.to_string().into()))
                .await
                .unwrap();

            // Receive Op 1 Identify
            let identify_raw = match ws.next().await.unwrap().unwrap() {
                Message::Text(t) => t,
                other => panic!("expected text Identify, got {other:?}"),
            };
            let identify: Value = serde_json::from_str(&identify_raw).unwrap();
            assert_eq!(identify["op"], 1);
            assert_eq!(identify["d"]["rpcVersion"], 1);
            let subs = identify["d"]["eventSubscriptions"].as_u64().unwrap();
            assert_ne!(subs & 64, 0, "must subscribe to Outputs events");

            // Op 2 Identified
            let identified = json!({
                "op": 2,
                "d": { "negotiatedRpcVersion": 1 }
            });
            ws.send(Message::Text(identified.to_string().into()))
                .await
                .unwrap();

            // Serve requests until client closes
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(req["op"], 6);
                let req_type = req["d"]["requestType"].as_str().unwrap();
                let req_id = req["d"]["requestId"].as_str().unwrap();

                match req_type {
                    "SetRecordDirectory" => {
                        assert_eq!(req["d"]["requestData"]["recordDirectory"], "/tmp/obs_cache");
                        let resp = json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 }
                            }
                        });
                        ws.send(Message::Text(resp.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "SetInputMute" => {
                        assert_eq!(req["d"]["requestData"]["inputName"], OBS_MIC_INPUT_NAME);
                        assert_eq!(req["d"]["requestData"]["inputMuted"], true);
                        let resp = json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 }
                            }
                        });
                        ws.send(Message::Text(resp.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "StartRecord" => {
                        // Send Op 7 ACK first, then Op 5 RecordStateChanged after a brief delay
                        // to verify the client awaits OBS_WEBSOCKET_OUTPUT_STARTED rather than
                        // immediately returning the ACK timestamp.
                        let resp = json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 }
                            }
                        });
                        ws.send(Message::Text(resp.to_string().into()))
                            .await
                            .unwrap();

                        tokio::time::sleep(Duration::from_millis(40)).await;
                        let evt = json!({
                            "op": 5,
                            "d": {
                                "eventType": "RecordStateChanged",
                                "eventIntent": 64,
                                "eventData": {
                                    "outputActive": true,
                                    "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED",
                                    "outputPath": "/tmp/test_rec.mp4"
                                }
                            }
                        });
                        ws.send(Message::Text(evt.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "GetRecordStatus" => {
                        let resp = json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 },
                                "responseData": { "outputActive": true }
                            }
                        });
                        ws.send(Message::Text(resp.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "StopRecord" => {
                        let resp = json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 },
                                "responseData": { "outputPath": "/tmp/test_rec.mp4" }
                            }
                        });
                        ws.send(Message::Text(resp.to_string().into()))
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected requestType: {other}"),
                }
            }
        });

        let client = ObsWsClient::connect(port, "").await.unwrap();
        client
            .set_record_directory(Path::new("/tmp/obs_cache"))
            .await
            .unwrap();
        client.set_mic_muted(true).await.unwrap();

        let before_ms = Utc::now().timestamp_millis();
        let started_ms = client.start_record().await.unwrap();
        let after_ms = Utc::now().timestamp_millis();
        assert!(
            started_ms >= before_ms + 30 && started_ms <= after_ms,
            "expected started_ms ({started_ms}) to reflect OBS_WEBSOCKET_OUTPUT_STARTED (>= {}, <= {after_ms})",
            before_ms + 30
        );

        assert!(client.is_recording().await.unwrap());
        let recorded_path = client.stop_record().await.unwrap();
        assert_eq!(recorded_path, PathBuf::from("/tmp/test_rec.mp4"));

        drop(client);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn obs_ws_client_completes_sha256_auth_handshake_and_rejects_wrong_password() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let password = "supersecretpassword";
        let salt = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
        let challenge = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";
        let expected_auth = compute_obs_ws_auth(password, salt, challenge);

        let server_task = tokio::spawn({
            let expected_auth = expected_auth.clone();
            async move {
                // Handle 2 connections: first valid password, second wrong password
                for _ in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut ws = accept_async(stream).await.unwrap();

                    let hello = json!({
                        "op": 0,
                        "d": {
                            "obsWebSocketVersion": "5.5.2",
                            "rpcVersion": 1,
                            "authentication": {
                                "salt": salt,
                                "challenge": challenge
                            }
                        }
                    });
                    ws.send(Message::Text(hello.to_string().into()))
                        .await
                        .unwrap();

                    let identify_raw = match ws.next().await.unwrap().unwrap() {
                        Message::Text(t) => t,
                        other => panic!("expected text Identify, got {other:?}"),
                    };
                    let identify: Value = serde_json::from_str(&identify_raw).unwrap();
                    assert_eq!(identify["op"], 1);
                    let got_auth = identify["d"]["authentication"].as_str().unwrap_or("");

                    if got_auth == expected_auth {
                        let identified = json!({
                            "op": 2,
                            "d": { "negotiatedRpcVersion": 1 }
                        });
                        ws.send(Message::Text(identified.to_string().into()))
                            .await
                            .unwrap();

                        // Handle one GetRecordStatus call to prove authenticated session works
                        if let Some(Ok(Message::Text(text))) = ws.next().await {
                            let req: Value = serde_json::from_str(&text).unwrap();
                            let req_id = req["d"]["requestId"].as_str().unwrap();
                            let resp = json!({
                                "op": 7,
                                "d": {
                                    "requestType": "GetRecordStatus",
                                    "requestId": req_id,
                                    "requestStatus": { "result": true, "code": 100 },
                                    "responseData": { "outputActive": false }
                                }
                            });
                            ws.send(Message::Text(resp.to_string().into()))
                                .await
                                .unwrap();
                        }
                    } else {
                        let _ = ws.send(Message::Close(None)).await;
                    }
                }
            }
        });

        let ok_client = ObsWsClient::connect(port, password).await.unwrap();
        assert!(!ok_client.is_recording().await.unwrap());
        drop(ok_client);

        let err = ObsWsClient::connect(port, "wrong-password")
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Obs(_)));

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn obs_ws_client_start_record_falls_back_to_ack_timestamp_without_event() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();

            ws.send(Message::Text(
                json!({ "op": 0, "d": { "obsWebSocketVersion": "5.5.2", "rpcVersion": 1 } })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                json!({ "op": 2, "d": { "negotiatedRpcVersion": 1 } })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();

            if let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                let req_id = req["d"]["requestId"].as_str().unwrap();
                // Reply with ACK only; intentionally omit RecordStateChanged event
                let resp = json!({
                    "op": 7,
                    "d": {
                        "requestType": "StartRecord",
                        "requestId": req_id,
                        "requestStatus": { "result": true, "code": 100 }
                    }
                });
                ws.send(Message::Text(resp.to_string().into()))
                    .await
                    .unwrap();
                // Keep socket open beyond the 500ms fallback timeout
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
        });

        let client = ObsWsClient::connect(port, "").await.unwrap();
        let before_ms = Utc::now().timestamp_millis();
        let started_ms = client.start_record().await.unwrap();
        let after_ms = Utc::now().timestamp_millis();

        // Fallback should return the ACK timestamp captured before the 500ms wait
        assert!(started_ms >= before_ms);
        assert!(after_ms - started_ms >= 450);

        drop(client);
        server_task.await.unwrap();
    }

    #[test]
    fn sync_obs_portable_config_writes_all_files_and_ensure_obs_running_handles_missing_bin() {
        let tmp = tempfile::tempdir().unwrap();
        let obs_root = tmp.path().join("obs-portable");
        let cache_dir = tmp.path().join("cache");

        let mut cfg = AppConfig {
            obs_ws_port: 44559,
            obs_ws_password: "netcafe_pass".to_string(),
            capture_mode: CaptureMode::Display,
            record_resolution: RecordResolution::Native,
            record_fps: 60,
            ..Default::default()
        };

        sync_obs_portable_config(
            &obs_root,
            DisplaySize {
                width: 2560,
                height: 1440,
            },
            &cfg,
            ObsEncoder::AmdAmfH264,
            &cache_dir,
        )
        .unwrap();

        assert!(obs_root.join("portable_mode.txt").is_file());
        let global_ini = fs::read_to_string(obs_root.join("config/obs-studio/global.ini")).unwrap();
        assert!(global_ini.contains("Profile=PUBGAutoRec"));
        assert!(global_ini.contains("SceneCollection=PUBGAutoRec"));
        assert!(global_ini.contains("Pre19Defaults=false"));
        assert!(global_ini.contains("LastVersion=503447555"));
        assert!(global_ini.contains("SysTrayMinimizeToTray=true"));
        assert!(global_ini.contains("WarnBeforeStartingStream=false"));
        assert!(global_ini.contains("WarnBeforeStoppingStream=false"));
        assert!(global_ini.contains("WarnBeforeStoppingRecord=false"));

        let basic_ini = fs::read_to_string(
            obs_root.join("config/obs-studio/basic/profiles/PUBGAutoRec/basic.ini"),
        )
        .unwrap();
        assert!(basic_ini.contains("OutputCX=2560"));
        assert!(basic_ini.contains("OutputCY=1440"));
        assert!(basic_ini.contains("RecEncoder=amd_amf_h264"));
        assert!(basic_ini.contains("keyint_sec=1"));

        let rec_enc: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root.join("config/obs-studio/basic/profiles/PUBGAutoRec/recordEncoder.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(rec_enc["keyint_sec"], 1);

        let scene_val: Value = serde_json::from_str(
            &fs::read_to_string(obs_root.join("config/obs-studio/basic/scenes/PUBGAutoRec.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(scene_val["name"], "PUBGAutoRec");
        assert!(scene_val["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "monitor_capture"));

        let ws_cfg: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root.join("config/obs-studio/plugin_config/obs-websocket/config.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ws_cfg["server_enabled"], true);
        assert_eq!(ws_cfg["server_port"], 44559);
        assert_eq!(ws_cfg["auth_required"], true);
        assert_eq!(ws_cfg["server_password"], "netcafe_pass");

        // Re-sync with empty password disables auth_required
        cfg.obs_ws_password.clear();
        sync_obs_portable_config(
            &obs_root,
            DisplaySize {
                width: 1920,
                height: 1080,
            },
            &cfg,
            ObsEncoder::ObsX264,
            &cache_dir,
        )
        .unwrap();
        let ws_cfg_no_auth: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root.join("config/obs-studio/plugin_config/obs-websocket/config.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ws_cfg_no_auth["auth_required"], false);
        assert_eq!(ws_cfg_no_auth["server_password"], "");

        // Non-Windows or missing obs64.exe returns Ok(false) gracefully
        assert!(!ensure_obs_running(&obs_root).unwrap());
    }

    #[test]
    fn obs_connection_state_and_encoder_serde_contracts() {
        assert_eq!(
            serde_json::to_string(&ObsConnectionState::Disconnected).unwrap(),
            r#"{"state":"disconnected"}"#
        );
        assert_eq!(
            serde_json::to_string(&ObsConnectionState::Connecting).unwrap(),
            r#"{"state":"connecting"}"#
        );
        assert_eq!(
            serde_json::to_string(&ObsConnectionState::Idle).unwrap(),
            r#"{"state":"idle"}"#
        );
        assert_eq!(
            serde_json::to_string(&ObsConnectionState::Recording {
                started_at_utc_ms: 1798460130000
            })
            .unwrap(),
            r#"{"state":"recording","started_at_utc_ms":1798460130000}"#
        );

        assert_eq!(
            serde_json::to_string(&ObsEncoder::JimNvenc).unwrap(),
            r#""jim_nvenc""#
        );
        assert_eq!(
            serde_json::to_string(&ObsEncoder::AmdAmfH264).unwrap(),
            r#""amd_amf_h264""#
        );
        assert_eq!(
            serde_json::to_string(&ObsEncoder::ObsQsv11).unwrap(),
            r#""obs_qsv11""#
        );
        assert_eq!(
            serde_json::to_string(&ObsEncoder::ObsX264).unwrap(),
            r#""obs_x264""#
        );
    }
}
