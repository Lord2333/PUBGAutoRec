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
/// OBS `encode_dstr`-escaped window identifier (`#` -> `#22`, `:` -> `#3A`)
/// matching `"PUBG: BATTLEGROUNDS "` (trailing space) / `UnrealWindow` / `TslGame.exe`.
pub const PUBG_OBS_WINDOW: &str = "PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe";
pub const OBS_GAME_CAPTURE_NAME: &str = "PUBG Game Capture";
pub const OBS_WINDOW_CAPTURE_NAME: &str = "PUBG Window Capture";
pub const OBS_DISPLAY_CAPTURE_NAME: &str = "PUBG Display Capture";
pub const OBS_FALLBACK_MONITOR_ID: &str = r"\\.\DISPLAY1";
pub const MISSING_WINDOW_CAPTURE_ERR_PREFIX: &str = "MISSING_WINDOW_CAPTURE_SOURCE:";
pub const OBS_DESKTOP_AUDIO_NAME: &str = "Desktop Audio";
pub const OBS_MIC_INPUT_NAME: &str = "Mic/Aux";
pub const OBS_PUBG_AUDIO_NAME: &str = "PUBG Game Audio";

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
            ObsEncoder::AmdAmfH264 => "h264_texture_amf",
            ObsEncoder::ObsQsv11 => "obs_qsv11_v2",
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsAudioDevice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsAudioDevices {
    pub desktop: Vec<ObsAudioDevice>,
    pub mic: Vec<ObsAudioDevice>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsStats {
    pub active_fps: f64,
    pub avg_frame_render_ms: f64,
    pub render_skipped_frames: u64,
    pub render_total_frames: u64,
    pub output_skipped_frames: u64,
    pub output_total_frames: u64,
    pub cpu_usage: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SegmentLagDelta {
    pub render_skipped_delta: u64,
    pub render_total_delta: u64,
    pub render_lag_pct: f64,
    pub output_skipped_delta: u64,
    pub output_total_delta: u64,
    pub encode_lag_pct: f64,
}

/// Computes per-segment render and encode dropped-frame deltas and percentages
/// from two cumulative OBS `GetStats` snapshots.
///
/// When OBS restarts mid-session and cumulative counters reset (`end < start`),
/// falls back to a zero baseline (`end` values directly) without underflow or NaN.
pub fn compute_segment_lag_delta(start: &ObsStats, end: &ObsStats) -> SegmentLagDelta {
    let (render_skipped_delta, render_total_delta) = if end.render_total_frames
        < start.render_total_frames
        || end.render_skipped_frames < start.render_skipped_frames
    {
        (end.render_skipped_frames, end.render_total_frames)
    } else {
        (
            end.render_skipped_frames - start.render_skipped_frames,
            end.render_total_frames - start.render_total_frames,
        )
    };

    let (output_skipped_delta, output_total_delta) = if end.output_total_frames
        < start.output_total_frames
        || end.output_skipped_frames < start.output_skipped_frames
    {
        (end.output_skipped_frames, end.output_total_frames)
    } else {
        (
            end.output_skipped_frames - start.output_skipped_frames,
            end.output_total_frames - start.output_total_frames,
        )
    };

    let render_lag_pct = ((render_skipped_delta as f64) * 100.0
        / (render_total_delta.max(1) as f64))
        .clamp(0.0, 100.0);
    let encode_lag_pct = ((output_skipped_delta as f64) * 100.0
        / (output_total_delta.max(1) as f64))
        .clamp(0.0, 100.0);

    SegmentLagDelta {
        render_skipped_delta,
        render_total_delta,
        render_lag_pct,
        output_skipped_delta,
        output_total_delta,
        encode_lag_pct,
    }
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
/// `jim_nvenc -> h264_texture_amf -> obs_qsv11_v2 -> obs_x264`.
/// Accepts both FFmpeg encoder identifiers (e.g. `h264_nvenc`, `h264_amf`, `h264_qsv`)
/// and OBS encoder IDs (e.g. `jim_nvenc`, `h264_texture_amf`, `amd_amf_h264`, `obs_qsv11_v2`).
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
/// FPS, selected hardware encoder, MP4 format, cache output path, `keyint_sec=2`,
/// and multi-track AAC audio (`RecTracks=7` by default, or `15` when Track 4
/// PUBG-only audio capture is enabled).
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
    let rec_tracks: u8 = if config.capture_pubg_audio_track {
        15
    } else {
        7
    };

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
RecTracks={rec_tracks}\n\
Track1Bitrate=192\n\
Track2Bitrate=192\n\
Track3Bitrate=192\n\
Track4Bitrate=192\n\
Track1Name=FullMix\n\
Track2Name=DesktopOnly\n\
Track3Name=MicOnly\n\
Track4Name=GameOnly\n\
RecSplitFile=false\n\
keyint_sec=2\n"
    )
}

pub fn render_record_encoder_json(encoder: ObsEncoder) -> String {
    let payload = match encoder {
        ObsEncoder::JimNvenc => json!({
            "rate_control": "CQP",
            "cqp": 22,
            "keyint_sec": 2,
            "preset2": "p3",
            "tune": "hq",
            "multipass": "disabled",
            "psycho_aq": false,
            "lookahead": false,
            "bf": 0,
            "profile": "high"
        }),
        ObsEncoder::AmdAmfH264 => json!({
            "rate_control": "CQP",
            "cqp": 22,
            "keyint_sec": 2,
            "preset": "speed",
            "bf": 0,
            "profile": "high"
        }),
        ObsEncoder::ObsQsv11 => json!({
            "rate_control": "ICQ",
            "icq_quality": 22,
            "keyint_sec": 2,
            "target_usage": "TU6",
            "latency": "normal",
            "bframes": 0,
            "profile": "high"
        }),
        ObsEncoder::ObsX264 => json!({
            "rate_control": "CRF",
            "crf": 23,
            "keyint_sec": 2,
            "preset": "superfast",
            "profile": "high"
        }),
    };
    serde_json::to_string_pretty(&payload).expect("static encoder JSON serialization cannot fail")
}

/// Renders a valid OBS Studio 30.2.3 scene collection JSON pre-populating all
/// three video capture sources with canvas-fitted `bounds_type: 2`
/// (`OBS_BOUNDS_SCALE_INNER`) and ONLY the active mode visible:
/// - `PUBG Game Capture` (`game_capture`, `priority: 0`, `limit_framerate: true`)
/// - `PUBG Window Capture` (`window_capture`, WGC `method: 2`, `priority: 0`, `cursor: true`)
/// - `PUBG Display Capture` (`monitor_capture`, `method: 2` on hybrid laptops else `0`,
///   `monitor_id: "\\\\.\\DISPLAY1"`)
///
/// Plus multi-track audio sources:
/// - `Desktop Audio` (`mixers: 3`, Track 1 + Track 2)
/// - `Mic/Aux` (`mixers: 5`, Track 1 + Track 3)
/// - Optional `PUBG Game Audio` (`wasapi_process_output_capture`, `mixers: 8`,
///   Track 4 ONLY, `priority: 0`) when `config.capture_pubg_audio_track` is enabled.
pub fn render_scene_json(
    display: DisplaySize,
    config: &AppConfig,
    is_hybrid_laptop: bool,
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

    let game_capture_mode = match config.capture_mode {
        CaptureMode::GameFullscreen => "any_fullscreen",
        CaptureMode::Game | CaptureMode::WindowWgc | CaptureMode::Display => "window",
    };
    let game_visible = matches!(
        config.capture_mode,
        CaptureMode::Game | CaptureMode::GameFullscreen
    );
    let window_visible = matches!(config.capture_mode, CaptureMode::WindowWgc);
    let display_visible = matches!(config.capture_mode, CaptureMode::Display);
    let display_method: u32 = if is_hybrid_laptop { 2 } else { 0 };

    let desktop_device_id = if config.desktop_audio_device_id.trim().is_empty() {
        "default"
    } else {
        config.desktop_audio_device_id.as_str()
    };
    let mic_device_id = if config.mic_audio_device_id.trim().is_empty() {
        "default"
    } else {
        config.mic_audio_device_id.as_str()
    };

    let mut sources = vec![
        json!({
            "name": OBS_GAME_CAPTURE_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000001",
            "id": "game_capture",
            "versioned_id": "game_capture",
            "enabled": true,
            "muted": false,
            "mixers": 0,
            "settings": {
                "capture_mode": game_capture_mode,
                "window": PUBG_OBS_WINDOW,
                "priority": 0,
                "limit_framerate": true,
                "capture_cursor": true,
                "anti_cheat_hook": true,
                "hook_rate": 2
            }
        }),
        json!({
            "name": OBS_WINDOW_CAPTURE_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000006",
            "id": "window_capture",
            "versioned_id": "window_capture",
            "enabled": true,
            "muted": false,
            "mixers": 0,
            "settings": {
                "window": PUBG_OBS_WINDOW,
                "method": 2,
                "priority": 0,
                "cursor": true,
                "client_area": true,
                "force_sdr": false
            }
        }),
        json!({
            "name": OBS_DISPLAY_CAPTURE_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000004",
            "id": "monitor_capture",
            "versioned_id": "monitor_capture",
            "enabled": true,
            "muted": false,
            "mixers": 0,
            "settings": {
                "method": display_method,
                "monitor_id": OBS_FALLBACK_MONITOR_ID,
                "capture_cursor": true
            }
        }),
        json!({
            "name": OBS_DESKTOP_AUDIO_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000002",
            "id": "wasapi_output_capture",
            "versioned_id": "wasapi_output_capture",
            "enabled": true,
            "muted": false,
            "mixers": 3,
            "volume": 1.0,
            "settings": {
                "device_id": desktop_device_id,
                "use_device_timing": false
            }
        }),
        json!({
            "name": OBS_MIC_INPUT_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000003",
            "id": "wasapi_input_capture",
            "versioned_id": "wasapi_input_capture",
            "enabled": true,
            "muted": !config.record_mic,
            "mixers": 5,
            "volume": 1.0,
            "settings": {
                "device_id": mic_device_id,
                "use_device_timing": false
            }
        }),
    ];

    let mut items = vec![
        json!({
            "id": 1,
            "name": OBS_GAME_CAPTURE_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000001",
            "visible": game_visible,
            "locked": false,
            "rot": 0.0,
            "pos": { "x": 0.0, "y": 0.0 },
            "scale": { "x": 1.0, "y": 1.0 },
            "align": 5,
            "bounds_type": 2,
            "bounds_align": 0,
            "bounds": { "x": base_cx as f64, "y": base_cy as f64 },
            "crop_left": 0,
            "crop_top": 0,
            "crop_right": 0,
            "crop_bottom": 0
        }),
        json!({
            "id": 2,
            "name": OBS_DISPLAY_CAPTURE_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000004",
            "visible": display_visible,
            "locked": false,
            "rot": 0.0,
            "pos": { "x": 0.0, "y": 0.0 },
            "scale": { "x": 1.0, "y": 1.0 },
            "align": 5,
            "bounds_type": 2,
            "bounds_align": 0,
            "bounds": { "x": base_cx as f64, "y": base_cy as f64 },
            "crop_left": 0,
            "crop_top": 0,
            "crop_right": 0,
            "crop_bottom": 0
        }),
        json!({
            "id": 3,
            "name": OBS_DESKTOP_AUDIO_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000002",
            "visible": true,
            "locked": false
        }),
        json!({
            "id": 4,
            "name": OBS_MIC_INPUT_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000003",
            "visible": true,
            "locked": false
        }),
        json!({
            "id": 5,
            "name": OBS_WINDOW_CAPTURE_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000006",
            "visible": window_visible,
            "locked": false,
            "rot": 0.0,
            "pos": { "x": 0.0, "y": 0.0 },
            "scale": { "x": 1.0, "y": 1.0 },
            "align": 5,
            "bounds_type": 2,
            "bounds_align": 0,
            "bounds": { "x": base_cx as f64, "y": base_cy as f64 },
            "crop_left": 0,
            "crop_top": 0,
            "crop_right": 0,
            "crop_bottom": 0
        }),
    ];

    if config.capture_pubg_audio_track {
        sources.push(json!({
            "name": OBS_PUBG_AUDIO_NAME,
            "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000005",
            "id": "wasapi_process_output_capture",
            "versioned_id": "wasapi_process_output_capture",
            "enabled": true,
            "muted": false,
            "mixers": 8,
            "volume": 1.0,
            "settings": {
                "window": PUBG_OBS_WINDOW,
                "priority": 0
            }
        }));
        items.push(json!({
            "id": 6,
            "name": OBS_PUBG_AUDIO_NAME,
            "source_uuid": "7b2e1b30-4f10-4c9a-9a11-000000000005",
            "visible": true,
            "locked": false
        }));
    }

    let id_counter = items.len() as u32;
    sources.push(json!({
        "name": OBS_SCENE_NAME,
        "uuid": "7b2e1b30-4f10-4c9a-9a11-000000000000",
        "id": "scene",
        "versioned_id": "scene",
        "enabled": true,
        "settings": {
            "id_counter": id_counter,
            "custom_size": false,
            "items": items
        }
    }));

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
        "sources": sources
    });

    serde_json::to_string_pretty(&scene).expect("static OBS scene JSON serialization cannot fail")
}

/// Returns `true` only when structural OBS parameters changed that require
/// rewriting `basic.ini` / `PUBGAutoRec.json` / `obs-websocket/config.json`
/// and restarting a managed portable OBS instance.
///
/// Hot WebSocket settings (`capture_mode`, `desktop_audio_device_id`,
/// `mic_audio_device_id`, `record_mic`, `cache_dir`) apply live without
/// restarting OBS.
pub fn obs_config_requires_restart(prev: &AppConfig, next: &AppConfig) -> bool {
    prev.record_resolution != next.record_resolution
        || prev.record_fps != next.record_fps
        || prev.capture_pubg_audio_track != next.capture_pubg_audio_track
        || prev.obs_ws_port != next.obs_ws_port
        || prev.obs_ws_password != next.obs_ws_password
}

/// Parses an obs-websocket v5 `GetInputPropertiesListPropertyItems` response
/// payload into a deduplicated list of enabled [`ObsAudioDevice`] entries.
pub fn parse_obs_property_items(payload: &Value) -> Vec<ObsAudioDevice> {
    let Some(items) = payload.get("propertyItems").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut devices = Vec::new();
    for item in items {
        if item.get("itemEnabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(id) = item
            .get("itemValue")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        if devices
            .iter()
            .any(|existing: &ObsAudioDevice| existing.id == id)
        {
            continue;
        }
        let name = item
            .get("itemName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        devices.push(ObsAudioDevice {
            id: id.to_string(),
            name: name.to_string(),
        });
    }
    devices
}

/// Validates a persisted WASAPI device ID against the devices currently
/// enumerated by OBS.
///
/// Returns `(resolved_id, fell_back)`:
/// - `"default"` or empty IDs resolve to `("default", false)`.
/// - When `available` is non-empty and does not contain `saved_id` (e.g., after
///   switching netcafe PCs), falls back to `("default", true)`.
/// - Otherwise preserves `saved_id` with `fell_back = false`.
pub fn resolve_fallback_device_id(saved_id: &str, available: &[ObsAudioDevice]) -> (String, bool) {
    if saved_id.trim().is_empty() || saved_id == "default" {
        return ("default".to_string(), false);
    }
    if available.is_empty() || available.iter().any(|dev| dev.id == saved_id) {
        return (saved_id.to_string(), false);
    }
    ("default".to_string(), true)
}

/// Selects the live PUBG rendering window identifier from an obs-websocket v5
/// `GetInputPropertiesListPropertyItems(..., "window")` payload.
///
/// Splits each enabled `itemValue` on the rightmost two `:` delimiters into
/// `(title_escaped, class, exe)` (OBS escapes title colons as `#3A`):
/// 1. Prefer `class == "UnrealWindow"` and `exe == "TslGame.exe"` (non-empty title first).
/// 2. Fall back to `exe == "TslGame.exe"` whose title contains `PUBG`,
///    `BATTLEGROUNDS`, or `绝地求生`.
pub fn pick_pubg_obs_window(payload: &Value) -> Option<String> {
    let items = payload.get("propertyItems").and_then(Value::as_array)?;
    let mut unreal_non_empty: Option<String> = None;
    let mut unreal_any: Option<String> = None;
    let mut title_fallback: Option<String> = None;

    for item in items {
        if item.get("itemEnabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(raw) = item
            .get("itemValue")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some((title_and_class, exe)) = raw.rsplit_once(':') else {
            continue;
        };
        let Some((title, class)) = title_and_class.rsplit_once(':') else {
            continue;
        };

        if !exe.eq_ignore_ascii_case("TslGame.exe") {
            continue;
        }

        if class.eq_ignore_ascii_case("UnrealWindow") {
            if !title.trim().is_empty() && unreal_non_empty.is_none() {
                unreal_non_empty = Some(raw.to_string());
            }
            if unreal_any.is_none() {
                unreal_any = Some(raw.to_string());
            }
            continue;
        }

        if title_fallback.is_none() {
            let title_upper = title.to_ascii_uppercase();
            if title_upper.contains("PUBG")
                || title_upper.contains("BATTLEGROUNDS")
                || title.contains("绝地求生")
            {
                title_fallback = Some(raw.to_string());
            }
        }
    }

    unreal_non_empty.or(unreal_any).or(title_fallback)
}

fn is_primary_monitor_label(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("(primary monitor)") || name.contains("主显示器") {
        return true;
    }
    if let Some(idx) = name.find("@ 0,0") {
        let after = &name[idx + "@ 0,0".len()..];
        return after.chars().next().is_none_or(|ch| !ch.is_ascii_digit());
    }
    false
}

/// Selects the primary display's `monitor_id` from an obs-websocket v5
/// `GetInputPropertiesListPropertyItems("PUBG Display Capture", "monitor_id")`
/// payload:
/// 1. Prefer an enabled item whose `itemName` contains `@ 0,0`,
///    `(Primary Monitor)`, or `主显示器`.
/// 2. Fall back to the first non-empty enabled item.
pub fn pick_primary_monitor_id(payload: &Value) -> Option<String> {
    let items = payload.get("propertyItems").and_then(Value::as_array)?;
    let mut first_valid: Option<String> = None;

    for item in items {
        if item.get("itemEnabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(val) = item
            .get("itemValue")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("DUMMY"))
        else {
            continue;
        };
        if first_valid.is_none() {
            first_valid = Some(val.to_string());
        }
        let label = item
            .get("itemName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if is_primary_monitor_label(label) {
            return Some(val.to_string());
        }
    }

    first_valid
}

pub fn render_global_ini() -> String {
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
PreviewEnabled=false\n\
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
///
/// Callers must only invoke this when managed portable OBS is NOT running so
/// OBS does not overwrite disk files on exit.
pub fn sync_obs_portable_config(
    obs_root: &Path,
    display: DisplaySize,
    config: &AppConfig,
    encoder: ObsEncoder,
    cache_dir: &Path,
    is_hybrid_laptop: bool,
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
    write_file_atomic(
        &scene_path,
        &render_scene_json(display, config, is_hybrid_laptop),
    )?;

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
/// Returns `Ok(Some(pid))` if spawned so callers can track managed ownership,
/// or `Ok(None)` gracefully on non-Windows or when the binary is absent.
pub fn ensure_obs_running(obs_root: &Path) -> Result<Option<u32>, AppError> {
    #[cfg(not(windows))]
    {
        let _ = obs_root;
        Ok(None)
    }

    #[cfg(windows)]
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
            return Ok(None);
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

        let child = cmd.spawn().map_err(|e| {
            AppError::Obs(format!(
                "Failed to spawn portable OBS at {}: {e}",
                exe_path.display()
            ))
        })?;

        Ok(Some(child.id()))
    }
}

/// Requests a graceful exit of a managed portable OBS process by posting
/// `WM_CLOSE` to all top-level windows belonging to `pid` and waiting up to
/// `wait_timeout` for process termination on Windows.
///
/// Returns `true` if the managed process exited within `wait_timeout`, or
/// `false` on non-Windows, invalid PID, or timeout. Callers must ONLY invoke
/// this for PIDs spawned by [`ensure_obs_running`] (never external user OBS).
pub fn terminate_managed_obs(pid: u32, wait_timeout: Duration) -> bool {
    #[cfg(not(windows))]
    {
        let _ = (pid, wait_timeout);
        false
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            CloseHandle, BOOL, FALSE, HWND, LPARAM, TRUE, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
        };

        if pid == 0 {
            return false;
        }

        struct EnumContext {
            target_pid: u32,
            posted_count: u32,
        }

        unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if lparam == 0 {
                return TRUE;
            }
            let ctx = &mut *(lparam as *mut EnumContext);
            let mut window_pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut window_pid);
            if window_pid == ctx.target_pid && PostMessageW(hwnd, WM_CLOSE, 0, 0) != FALSE {
                ctx.posted_count += 1;
            }
            TRUE
        }

        // SAFETY: OpenProcess with PROCESS_SYNCHRONIZE acquires a waitable handle before
        // posting WM_CLOSE, avoiding PID-reuse races and observing fast exits cleanly.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, FALSE, pid) };
        if handle.is_null() {
            return false;
        }

        let mut ctx = EnumContext {
            target_pid: pid,
            posted_count: 0,
        };
        // SAFETY: `ctx` remains valid on the stack for the full synchronous EnumWindows call.
        unsafe {
            EnumWindows(
                Some(enum_windows_proc),
                std::ptr::from_mut(&mut ctx) as LPARAM,
            );
        }

        let timeout_ms = u32::try_from(wait_timeout.as_millis())
            .unwrap_or(u32::MAX - 1)
            .min(u32::MAX - 1);
        // SAFETY: `handle` is a valid non-null process handle with PROCESS_SYNCHRONIZE access.
        let wait_result = if ctx.posted_count > 0 {
            unsafe { WaitForSingleObject(handle, timeout_ms) }
        } else {
            unsafe { WaitForSingleObject(handle, 0) }
        };

        // SAFETY: `handle` was opened above and is closed exactly once here.
        unsafe {
            CloseHandle(handle);
        }

        wait_result == WAIT_OBJECT_0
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
    async fn current_scene_collection(&self) -> Result<String, AppError>;
    async fn list_audio_devices(&self) -> Result<ObsAudioDevices, AppError>;
    async fn set_audio_device(&self, input_name: &str, device_id: &str) -> Result<(), AppError>;
    async fn apply_capture_mode(
        &self,
        mode: CaptureMode,
        is_hybrid_laptop: bool,
    ) -> Result<(), AppError>;
    async fn discover_pubg_window(&self, input_name: &str) -> Result<Option<String>, AppError>;
    async fn sync_pubg_window_target(
        &self,
        window_id: &str,
        has_pubg_audio_track: bool,
    ) -> Result<(), AppError>;
    async fn discover_primary_monitor_id(&self) -> Result<Option<String>, AppError>;
    async fn sync_display_capture_monitor(
        &self,
        monitor_id: &str,
        is_hybrid_laptop: bool,
    ) -> Result<(), AppError>;
    async fn get_stats(&self) -> Result<ObsStats, AppError>;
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
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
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

    async fn get_scene_item_id(
        &self,
        scene_name: &str,
        source_name: &str,
    ) -> Result<i64, AppError> {
        let data = self
            .send_request(
                "GetSceneItemId",
                Some(json!({
                    "sceneName": scene_name,
                    "sourceName": source_name
                })),
            )
            .await?;
        data.get("sceneItemId")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                AppError::Obs(format!(
                    "OBS GetSceneItemId response missing sceneItemId for '{source_name}' in '{scene_name}'"
                ))
            })
    }

    async fn set_scene_item_enabled(
        &self,
        scene_name: &str,
        scene_item_id: i64,
        enabled: bool,
    ) -> Result<(), AppError> {
        self.send_request(
            "SetSceneItemEnabled",
            Some(json!({
                "sceneName": scene_name,
                "sceneItemId": scene_item_id,
                "sceneItemEnabled": enabled
            })),
        )
        .await?;
        Ok(())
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

    async fn current_scene_collection(&self) -> Result<String, AppError> {
        let data = self.send_request("GetSceneCollectionList", None).await?;
        data.get("currentSceneCollectionName")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                AppError::Obs(
                    "OBS GetSceneCollectionList response missing currentSceneCollectionName"
                        .to_string(),
                )
            })
    }

    async fn list_audio_devices(&self) -> Result<ObsAudioDevices, AppError> {
        let desktop_res = self
            .send_request(
                "GetInputPropertiesListPropertyItems",
                Some(json!({
                    "inputName": OBS_DESKTOP_AUDIO_NAME,
                    "propertyName": "device_id"
                })),
            )
            .await;
        let mic_res = self
            .send_request(
                "GetInputPropertiesListPropertyItems",
                Some(json!({
                    "inputName": OBS_MIC_INPUT_NAME,
                    "propertyName": "device_id"
                })),
            )
            .await;

        match (desktop_res, mic_res) {
            (Ok(desktop_val), Ok(mic_val)) => Ok(ObsAudioDevices {
                desktop: parse_obs_property_items(&desktop_val),
                mic: parse_obs_property_items(&mic_val),
            }),
            (Ok(desktop_val), Err(err)) => {
                tracing::warn!(
                    "Failed to enumerate OBS audio devices for '{}': {err}",
                    OBS_MIC_INPUT_NAME
                );
                Ok(ObsAudioDevices {
                    desktop: parse_obs_property_items(&desktop_val),
                    mic: Vec::new(),
                })
            }
            (Err(err), Ok(mic_val)) => {
                tracing::warn!(
                    "Failed to enumerate OBS audio devices for '{}': {err}",
                    OBS_DESKTOP_AUDIO_NAME
                );
                Ok(ObsAudioDevices {
                    desktop: Vec::new(),
                    mic: parse_obs_property_items(&mic_val),
                })
            }
            (Err(desktop_err), Err(_)) => Err(desktop_err),
        }
    }

    async fn set_audio_device(&self, input_name: &str, device_id: &str) -> Result<(), AppError> {
        let effective_device_id = if device_id.trim().is_empty() {
            "default"
        } else {
            device_id
        };
        self.send_request(
            "SetInputSettings",
            Some(json!({
                "inputName": input_name,
                "inputSettings": {
                    "device_id": effective_device_id
                },
                "overlay": true
            })),
        )
        .await?;
        Ok(())
    }

    async fn apply_capture_mode(
        &self,
        mode: CaptureMode,
        is_hybrid_laptop: bool,
    ) -> Result<(), AppError> {
        let game_item_id = self
            .get_scene_item_id(OBS_SCENE_NAME, OBS_GAME_CAPTURE_NAME)
            .await?;
        let display_item_id = self
            .get_scene_item_id(OBS_SCENE_NAME, OBS_DISPLAY_CAPTURE_NAME)
            .await?;
        let window_item_res = self
            .get_scene_item_id(OBS_SCENE_NAME, OBS_WINDOW_CAPTURE_NAME)
            .await;

        match mode {
            CaptureMode::Game | CaptureMode::GameFullscreen => {
                let (capture_mode_str, target_window) = match mode {
                    CaptureMode::Game => {
                        let discovered = self
                            .discover_pubg_window(OBS_GAME_CAPTURE_NAME)
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| PUBG_OBS_WINDOW.to_string());
                        ("window", discovered)
                    }
                    CaptureMode::GameFullscreen => ("any_fullscreen", PUBG_OBS_WINDOW.to_string()),
                    CaptureMode::WindowWgc | CaptureMode::Display => unreachable!(),
                };
                self.send_request(
                    "SetInputSettings",
                    Some(json!({
                        "inputName": OBS_GAME_CAPTURE_NAME,
                        "inputSettings": {
                            "capture_mode": capture_mode_str,
                            "window": target_window,
                            "priority": 0,
                            "limit_framerate": true,
                            "capture_cursor": true,
                            "anti_cheat_hook": true
                        },
                        "overlay": true
                    })),
                )
                .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, game_item_id, true)
                    .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, display_item_id, false)
                    .await?;
                if let Ok(window_item_id) = window_item_res {
                    self.set_scene_item_enabled(OBS_SCENE_NAME, window_item_id, false)
                        .await?;
                }
            }
            CaptureMode::WindowWgc => {
                let window_item_id = match window_item_res {
                    Ok(id) => id,
                    Err(err) => {
                        let msg = err.to_string();
                        if msg.contains("OBS WebSocket closed")
                            || msg.contains("Timed out waiting for OBS response")
                            || msg.contains("writer channel closed")
                        {
                            return Err(err);
                        }
                        return Err(AppError::Obs(format!(
                            "{MISSING_WINDOW_CAPTURE_ERR_PREFIX} scene '{}' does not contain '{}': {msg}",
                            OBS_SCENE_NAME, OBS_WINDOW_CAPTURE_NAME
                        )));
                    }
                };
                let target_window = self
                    .discover_pubg_window(OBS_WINDOW_CAPTURE_NAME)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| PUBG_OBS_WINDOW.to_string());
                self.send_request(
                    "SetInputSettings",
                    Some(json!({
                        "inputName": OBS_WINDOW_CAPTURE_NAME,
                        "inputSettings": {
                            "window": target_window,
                            "method": 2,
                            "priority": 0,
                            "cursor": true,
                            "client_area": true,
                            "force_sdr": false
                        },
                        "overlay": true
                    })),
                )
                .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, game_item_id, false)
                    .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, display_item_id, false)
                    .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, window_item_id, true)
                    .await?;
            }
            CaptureMode::Display => {
                let monitor_id = self
                    .discover_primary_monitor_id()
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| OBS_FALLBACK_MONITOR_ID.to_string());
                self.sync_display_capture_monitor(&monitor_id, is_hybrid_laptop)
                    .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, game_item_id, false)
                    .await?;
                self.set_scene_item_enabled(OBS_SCENE_NAME, display_item_id, true)
                    .await?;
                if let Ok(window_item_id) = window_item_res {
                    self.set_scene_item_enabled(OBS_SCENE_NAME, window_item_id, false)
                        .await?;
                }
            }
        }
        Ok(())
    }

    async fn discover_pubg_window(&self, input_name: &str) -> Result<Option<String>, AppError> {
        let data = self
            .send_request(
                "GetInputPropertiesListPropertyItems",
                Some(json!({
                    "inputName": input_name,
                    "propertyName": "window"
                })),
            )
            .await?;
        Ok(pick_pubg_obs_window(&data))
    }

    async fn sync_pubg_window_target(
        &self,
        window_id: &str,
        has_pubg_audio_track: bool,
    ) -> Result<(), AppError> {
        let effective_window = if window_id.trim().is_empty() {
            PUBG_OBS_WINDOW
        } else {
            window_id
        };

        let game_res = self
            .send_request(
                "SetInputSettings",
                Some(json!({
                    "inputName": OBS_GAME_CAPTURE_NAME,
                    "inputSettings": {
                        "window": effective_window,
                        "priority": 0,
                        "limit_framerate": true
                    },
                    "overlay": true
                })),
            )
            .await;
        if let Err(ref err) = game_res {
            tracing::debug!(
                "Failed to sync target window on '{}': {err}",
                OBS_GAME_CAPTURE_NAME
            );
        }

        let window_res = self
            .send_request(
                "SetInputSettings",
                Some(json!({
                    "inputName": OBS_WINDOW_CAPTURE_NAME,
                    "inputSettings": {
                        "window": effective_window,
                        "priority": 0,
                        "method": 2,
                        "cursor": true,
                        "client_area": true
                    },
                    "overlay": true
                })),
            )
            .await;
        if let Err(ref err) = window_res {
            tracing::debug!(
                "Skipping optional target window sync on '{}': {err}",
                OBS_WINDOW_CAPTURE_NAME
            );
        }

        if has_pubg_audio_track {
            if let Err(err) = self
                .send_request(
                    "SetInputSettings",
                    Some(json!({
                        "inputName": OBS_PUBG_AUDIO_NAME,
                        "inputSettings": {
                            "window": effective_window,
                            "priority": 0
                        },
                        "overlay": true
                    })),
                )
                .await
            {
                tracing::debug!(
                    "Skipping optional target window sync on '{}': {err}",
                    OBS_PUBG_AUDIO_NAME
                );
            }
        }

        if let Err(game_err) = game_res {
            if window_res.is_err() {
                return Err(game_err);
            }
        }

        Ok(())
    }

    async fn discover_primary_monitor_id(&self) -> Result<Option<String>, AppError> {
        let data = self
            .send_request(
                "GetInputPropertiesListPropertyItems",
                Some(json!({
                    "inputName": OBS_DISPLAY_CAPTURE_NAME,
                    "propertyName": "monitor_id"
                })),
            )
            .await?;
        Ok(pick_primary_monitor_id(&data))
    }

    async fn sync_display_capture_monitor(
        &self,
        monitor_id: &str,
        is_hybrid_laptop: bool,
    ) -> Result<(), AppError> {
        let effective_monitor_id = if monitor_id.trim().is_empty() {
            OBS_FALLBACK_MONITOR_ID
        } else {
            monitor_id
        };
        let method: u32 = if is_hybrid_laptop { 2 } else { 0 };
        self.send_request(
            "SetInputSettings",
            Some(json!({
                "inputName": OBS_DISPLAY_CAPTURE_NAME,
                "inputSettings": {
                    "monitor_id": effective_monitor_id,
                    "method": method,
                    "capture_cursor": true
                },
                "overlay": true
            })),
        )
        .await?;
        Ok(())
    }

    async fn get_stats(&self) -> Result<ObsStats, AppError> {
        let data = self.send_request("GetStats", None).await?;
        if !data.is_object() {
            return Err(AppError::Obs(
                "OBS GetStats response missing object payload".to_string(),
            ));
        }
        Ok(ObsStats {
            active_fps: json_as_f64(data.get("activeFps")),
            avg_frame_render_ms: json_as_f64(data.get("averageFrameRenderTime")),
            render_skipped_frames: json_as_u64(data.get("renderSkippedFrames")),
            render_total_frames: json_as_u64(data.get("renderTotalFrames")),
            output_skipped_frames: json_as_u64(data.get("outputSkippedFrames")),
            output_total_frames: json_as_u64(data.get("outputTotalFrames")),
            cpu_usage: json_as_f64(data.get("cpuUsage")),
        })
    }
}

fn json_as_u64(val: Option<&Value>) -> u64 {
    val.and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| {
                v.as_f64()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f.round() as u64)
            })
    })
    .unwrap_or(0)
}

fn json_as_f64(val: Option<&Value>) -> f64 {
    val.and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .unwrap_or(0.0)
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
            select_obs_encoder(&["obs_x264".into(), "H264_TEXTURE_AMF".into()]),
            ObsEncoder::AmdAmfH264
        );
        assert_eq!(
            select_obs_encoder(&["obs_x264".into(), "obs_qsv11_v2".into()]),
            ObsEncoder::ObsQsv11
        );
        assert_eq!(ObsEncoder::JimNvenc.as_obs_id(), "jim_nvenc");
        assert_eq!(ObsEncoder::AmdAmfH264.as_obs_id(), "h264_texture_amf");
        assert_eq!(ObsEncoder::ObsQsv11.as_obs_id(), "obs_qsv11_v2");
        assert_eq!(ObsEncoder::ObsX264.as_obs_id(), "obs_x264");
    }

    #[test]
    fn renders_basic_ini_with_1s_keyint_and_scene_json_for_game_vs_display() {
        let mut cfg = AppConfig::default();
        let display = DisplaySize {
            width: 2560,
            height: 1440,
        };
        let ini = render_basic_ini(display, &cfg, ObsEncoder::JimNvenc, Path::new("D:/cache"));
        assert!(ini.contains("BaseCX=2560"));
        assert!(ini.contains("BaseCY=1440"));
        assert!(ini.contains("OutputCX=1920"));
        assert!(ini.contains("OutputCY=1080"));
        assert!(ini.contains("FPSInt=60"));
        assert!(ini.contains("RecEncoder=jim_nvenc"));
        assert!(ini.contains("RecFormat2=mp4"));
        assert!(ini.contains("FilePath=D:/cache"));
        assert!(ini.contains("keyint_sec=2"));
        assert!(ini.contains("RecTracks=7") && ini.contains("TrackIndex=1"));
        assert!(!ini.contains("faststart"));

        let game_scene = render_scene_json(display, &cfg, false);
        assert!(game_scene.contains("\"game_capture\"") && game_scene.contains(PUBG_OBS_WINDOW));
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
        assert_eq!(desktop["mixers"], 3);
        assert_eq!(mic["mixers"], 5);
        assert_eq!(mic["name"], OBS_MIC_INPUT_NAME);
        assert!(
            !sources.iter().any(|s| s["name"] == OBS_PUBG_AUDIO_NAME),
            "Track 4 PUBG Game Audio must be omitted when capture_pubg_audio_track is false"
        );
        let scene = sources
            .iter()
            .find(|s| s["name"] == OBS_SCENE_NAME)
            .expect("scene");
        let items = scene["settings"]["items"].as_array().expect("scene items");
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
                .unwrap()["visible"],
            true
        );
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );

        cfg.capture_mode = CaptureMode::Display;
        let disp_scene = render_scene_json(display, &cfg, false);
        let disp_val: Value = serde_json::from_str(&disp_scene).expect("valid display scene JSON");
        assert_eq!(disp_val["current_transition"], "Cut");
        assert_eq!(disp_val["transition_duration"], 0);
        assert_eq!(disp_val["transitions"], json!([]));
        let disp_sources = disp_val["sources"].as_array().unwrap();
        assert!(disp_sources
            .iter()
            .any(|s| s["id"] == "monitor_capture" && s["name"] == OBS_DISPLAY_CAPTURE_NAME));
        assert!(disp_sources
            .iter()
            .any(|s| s["id"] == "game_capture" && s["name"] == OBS_GAME_CAPTURE_NAME));
        assert!(disp_sources
            .iter()
            .any(|s| s["id"] == "window_capture" && s["name"] == OBS_WINDOW_CAPTURE_NAME));
        assert!(disp_sources
            .iter()
            .any(|s| s["id"] == "wasapi_output_capture" && s["mixers"] == 3));
        let disp_items = disp_sources
            .iter()
            .find(|s| s["name"] == OBS_SCENE_NAME)
            .unwrap()["settings"]["items"]
            .as_array()
            .unwrap();
        assert_eq!(
            disp_items
                .iter()
                .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
        assert_eq!(
            disp_items
                .iter()
                .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
        assert_eq!(
            disp_items
                .iter()
                .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
                .unwrap()["visible"],
            true
        );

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
            true,
        )
        .unwrap();

        assert!(obs_root.join("portable_mode.txt").is_file());
        let global_ini = fs::read_to_string(
            obs_root
                .join("config")
                .join("obs-studio")
                .join("global.ini"),
        )
        .unwrap();
        assert!(global_ini.contains("Profile=PUBGAutoRec"));
        assert!(global_ini.contains("SceneCollection=PUBGAutoRec"));
        assert!(global_ini.contains("Pre19Defaults=false"));
        assert!(global_ini.contains("LastVersion=503447555"));
        assert!(global_ini.contains("PreviewEnabled=false"));
        assert!(global_ini.contains("SysTrayMinimizeToTray=true"));
        assert!(global_ini.contains("WarnBeforeStartingStream=false"));
        assert!(global_ini.contains("WarnBeforeStoppingStream=false"));
        assert!(global_ini.contains("WarnBeforeStoppingRecord=false"));

        let basic_ini = fs::read_to_string(
            obs_root
                .join("config")
                .join("obs-studio")
                .join("basic")
                .join("profiles")
                .join("PUBGAutoRec")
                .join("basic.ini"),
        )
        .unwrap();
        assert!(basic_ini.contains("OutputCX=2560"));
        assert!(basic_ini.contains("OutputCY=1440"));
        assert!(basic_ini.contains("RecEncoder=h264_texture_amf"));
        assert!(basic_ini.contains("keyint_sec=2"));

        let rec_enc: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root
                    .join("config")
                    .join("obs-studio")
                    .join("basic")
                    .join("profiles")
                    .join("PUBGAutoRec")
                    .join("recordEncoder.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(rec_enc["keyint_sec"], 2);
        assert_eq!(rec_enc["preset"], "speed");
        assert_eq!(rec_enc["bf"], 0);

        let scene_val: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root
                    .join("config")
                    .join("obs-studio")
                    .join("basic")
                    .join("scenes")
                    .join("PUBGAutoRec.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(scene_val["name"], "PUBGAutoRec");
        let sources = scene_val["sources"].as_array().unwrap();
        let display_src = sources
            .iter()
            .find(|s| s["id"] == "monitor_capture")
            .unwrap();
        assert_eq!(display_src["settings"]["method"], 2);
        assert_eq!(
            display_src["settings"]["monitor_id"],
            OBS_FALLBACK_MONITOR_ID
        );
        assert!(sources.iter().any(|s| s["id"] == "window_capture"));

        let ws_cfg: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root
                    .join("config")
                    .join("obs-studio")
                    .join("plugin_config")
                    .join("obs-websocket")
                    .join("config.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ws_cfg["server_enabled"], true);
        assert_eq!(ws_cfg["server_port"], 44559);
        assert_eq!(ws_cfg["auth_required"], true);
        assert_eq!(ws_cfg["server_password"], "netcafe_pass");

        // Re-sync with empty password disables auth_required and non-hybrid laptop uses method 0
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
            false,
        )
        .unwrap();
        let ws_cfg_no_auth: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root
                    .join("config")
                    .join("obs-studio")
                    .join("plugin_config")
                    .join("obs-websocket")
                    .join("config.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ws_cfg_no_auth["auth_required"], false);
        assert_eq!(ws_cfg_no_auth["server_password"], "");

        let non_hybrid_scene: Value = serde_json::from_str(
            &fs::read_to_string(
                obs_root
                    .join("config")
                    .join("obs-studio")
                    .join("basic")
                    .join("scenes")
                    .join("PUBGAutoRec.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let non_hybrid_display = non_hybrid_scene["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "monitor_capture")
            .unwrap();
        assert_eq!(non_hybrid_display["settings"]["method"], 0);

        // Non-Windows or missing obs64.exe returns Ok(None) gracefully
        assert_eq!(ensure_obs_running(&obs_root).unwrap(), None);
        assert!(!terminate_managed_obs(0, Duration::from_millis(10)));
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

    #[test]
    fn render_scene_json_escapes_pubg_colon_sets_bounds_and_multi_track_mixers() {
        let mut cfg = AppConfig {
            desktop_audio_device_id: "{0.0.0.00000000}.{desktop-guid}".into(),
            mic_audio_device_id: "{0.0.1.00000000}.{mic-guid}".into(),
            capture_pubg_audio_track: true,
            ..AppConfig::default()
        };
        let display = DisplaySize {
            width: 2560,
            height: 1440,
        };

        let raw = render_scene_json(display, &cfg, false);
        let doc: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(doc["current_transition"], "Cut");
        assert_eq!(doc["transition_duration"], 0);
        assert_eq!(doc["transitions"], json!([]));
        let sources = doc["sources"].as_array().unwrap();

        let gc = sources
            .iter()
            .find(|s| s["name"] == OBS_GAME_CAPTURE_NAME)
            .unwrap();
        assert_eq!(gc["id"], "game_capture");
        assert_eq!(gc["settings"]["window"], PUBG_OBS_WINDOW);
        assert_eq!(gc["settings"]["capture_mode"], "window");
        assert_eq!(gc["settings"]["priority"], 0);
        assert_eq!(gc["settings"]["limit_framerate"], true);
        assert_eq!(gc["settings"]["anti_cheat_hook"], true);

        let wc = sources
            .iter()
            .find(|s| s["name"] == OBS_WINDOW_CAPTURE_NAME)
            .unwrap();
        assert_eq!(wc["id"], "window_capture");
        assert_eq!(wc["settings"]["window"], PUBG_OBS_WINDOW);
        assert_eq!(wc["settings"]["method"], 2);
        assert_eq!(wc["settings"]["priority"], 0);
        assert_eq!(wc["settings"]["cursor"], true);
        assert_eq!(wc["settings"]["client_area"], true);
        assert_eq!(wc["settings"]["force_sdr"], false);
        assert!(wc["settings"].get("capture_cursor").is_none());

        let dc = sources
            .iter()
            .find(|s| s["name"] == OBS_DISPLAY_CAPTURE_NAME)
            .unwrap();
        assert_eq!(dc["id"], "monitor_capture");
        assert_eq!(dc["settings"]["method"], 0);
        assert_eq!(dc["settings"]["monitor_id"], OBS_FALLBACK_MONITOR_ID);
        assert_eq!(dc["settings"]["capture_cursor"], true);

        let desktop = sources
            .iter()
            .find(|s| s["name"] == OBS_DESKTOP_AUDIO_NAME)
            .unwrap();
        assert_eq!(desktop["mixers"], 3); // Track 1 + Track 2
        assert_eq!(
            desktop["settings"]["device_id"],
            cfg.desktop_audio_device_id
        );

        let mic = sources
            .iter()
            .find(|s| s["name"] == OBS_MIC_INPUT_NAME)
            .unwrap();
        assert_eq!(mic["mixers"], 5); // Track 1 + Track 3
        assert_eq!(mic["settings"]["device_id"], cfg.mic_audio_device_id);

        let game_audio = sources
            .iter()
            .find(|s| s["name"] == OBS_PUBG_AUDIO_NAME)
            .unwrap();
        assert_eq!(game_audio["id"], "wasapi_process_output_capture");
        assert_eq!(game_audio["settings"]["window"], PUBG_OBS_WINDOW);
        assert_eq!(game_audio["settings"]["priority"], 0);
        assert_eq!(game_audio["mixers"], 8); // Track 4 ONLY (never Track 1!)

        let scene = sources
            .iter()
            .find(|s| s["name"] == OBS_SCENE_NAME)
            .unwrap();
        let items = scene["settings"]["items"].as_array().unwrap();
        let gc_item = items
            .iter()
            .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
            .unwrap();
        assert_eq!(gc_item["visible"], true);
        assert_eq!(gc_item["align"], 5);
        assert_eq!(gc_item["bounds_type"], 2);
        assert_eq!(gc_item["bounds_align"], 0);
        assert_eq!(gc_item["bounds"]["x"], 2560.0);
        assert_eq!(gc_item["bounds"]["y"], 1440.0);

        let wc_item = items
            .iter()
            .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
            .unwrap();
        assert_eq!(wc_item["visible"], false);
        assert_eq!(wc_item["align"], 5);
        assert_eq!(wc_item["bounds_type"], 2);
        assert_eq!(wc_item["bounds_align"], 0);
        assert_eq!(wc_item["bounds"]["x"], 2560.0);
        assert_eq!(wc_item["bounds"]["y"], 1440.0);

        let dc_item = items
            .iter()
            .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
            .unwrap();
        assert_eq!(dc_item["visible"], false);
        assert_eq!(dc_item["align"], 5);
        assert_eq!(dc_item["bounds_type"], 2);
        assert_eq!(dc_item["bounds_align"], 0);
        assert_eq!(dc_item["bounds"]["x"], 2560.0);
        assert_eq!(dc_item["bounds"]["y"], 1440.0);

        assert!(items.iter().any(|i| i["name"] == OBS_PUBG_AUDIO_NAME));

        // GameFullscreen sets game_capture capture_mode to "any_fullscreen" and keeps it visible
        cfg.capture_mode = CaptureMode::GameFullscreen;
        let fs_doc: Value = serde_json::from_str(&render_scene_json(display, &cfg, false)).unwrap();
        let fs_sources = fs_doc["sources"].as_array().unwrap();
        let fs_gc = fs_sources
            .iter()
            .find(|s| s["name"] == OBS_GAME_CAPTURE_NAME)
            .unwrap();
        assert_eq!(fs_gc["settings"]["capture_mode"], "any_fullscreen");
        let fs_scene = fs_sources
            .iter()
            .find(|s| s["name"] == OBS_SCENE_NAME)
            .unwrap();
        let fs_items = fs_scene["settings"]["items"].as_array().unwrap();
        assert_eq!(
            fs_items
                .iter()
                .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
                .unwrap()["visible"],
            true
        );
        assert_eq!(
            fs_items
                .iter()
                .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
        assert_eq!(
            fs_items
                .iter()
                .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
    }

    #[test]
    fn render_basic_ini_sets_rec_tracks_7_or_15_and_tracks_bitrates() {
        let mut cfg = AppConfig::default();
        let ini_3 = render_basic_ini(
            DisplaySize::default(),
            &cfg,
            ObsEncoder::JimNvenc,
            Path::new("./cache"),
        );
        assert!(ini_3.contains("RecTracks=7"));
        assert!(ini_3.contains("Track1Bitrate=192"));
        assert!(ini_3.contains("Track2Bitrate=192"));
        assert!(ini_3.contains("Track3Bitrate=192"));
        assert!(ini_3.contains("Track1Name=FullMix"));
        assert!(ini_3.contains("Track2Name=DesktopOnly"));
        assert!(ini_3.contains("Track3Name=MicOnly"));
        assert!(ini_3.contains("keyint_sec=2"));
        assert!(!ini_3.contains("faststart"));

        cfg.capture_pubg_audio_track = true;
        let ini_4 = render_basic_ini(
            DisplaySize::default(),
            &cfg,
            ObsEncoder::JimNvenc,
            Path::new("./cache"),
        );
        assert!(ini_4.contains("RecTracks=15"));
        assert!(ini_4.contains("Track4Bitrate=192"));
        assert!(ini_4.contains("Track4Name=GameOnly"));
        assert!(ini_4.contains("keyint_sec=2"));
        assert!(!ini_4.contains("faststart"));
    }

    #[test]
    fn restart_detection_distinguishes_hot_ws_settings_from_structural_settings() {
        let a = AppConfig::default();

        // Hot WebSocket parameters must NOT trigger OBS restart
        let mut hot = a.clone();
        hot.capture_mode = CaptureMode::WindowWgc;
        hot.desktop_audio_device_id = "dev2".into();
        hot.mic_audio_device_id = "mic2".into();
        hot.record_mic = false;
        hot.cache_dir = "D:/other_cache".into();
        assert!(!obs_config_requires_restart(&a, &hot));

        // Structural parameters MUST trigger managed OBS restart
        let mut track4 = a.clone();
        track4.capture_pubg_audio_track = true;
        assert!(obs_config_requires_restart(&a, &track4));

        let mut fps_change = a.clone();
        fps_change.record_fps = 30;
        assert!(obs_config_requires_restart(&a, &fps_change));

        let mut res_change = a.clone();
        res_change.record_resolution = RecordResolution::Native;
        assert!(obs_config_requires_restart(&a, &res_change));

        let mut port_change = a.clone();
        port_change.obs_ws_port = 44552;
        assert!(obs_config_requires_restart(&a, &port_change));

        let mut pw_change = a.clone();
        pw_change.obs_ws_password = "new_secret".into();
        assert!(obs_config_requires_restart(&a, &pw_change));
    }

    #[test]
    fn parse_obs_audio_property_items_and_fallback_missing_device_id() {
        let payload = json!({
            "propertyItems": [
                { "itemName": "Default", "itemValue": "default" },
                { "itemName": "Voicemeeter Input (VB-Audio)", "itemValue": "{guid-vm}", "itemEnabled": true },
                { "itemName": "Voicemeeter Input Duplicate", "itemValue": "{guid-vm}" },
                { "itemName": "Disconnected Headset", "itemValue": "{guid-off}", "itemEnabled": false },
                { "itemName": "Empty Value", "itemValue": "" }
            ]
        });
        let devices = parse_obs_property_items(&payload);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "default");
        assert_eq!(devices[0].name, "Default");
        assert_eq!(devices[1].id, "{guid-vm}");
        assert_eq!(devices[1].name, "Voicemeeter Input (VB-Audio)");

        assert_eq!(
            resolve_fallback_device_id("default", &devices),
            ("default".into(), false)
        );
        assert_eq!(
            resolve_fallback_device_id("", &devices),
            ("default".into(), false)
        );
        assert_eq!(
            resolve_fallback_device_id("{guid-vm}", &devices),
            ("{guid-vm}".into(), false)
        );
        assert_eq!(
            resolve_fallback_device_id("{gone-netcafe-id}", &devices),
            ("default".into(), true)
        );
        assert_eq!(
            resolve_fallback_device_id("{guid-vm}", &[]),
            ("{guid-vm}".into(), false)
        );
    }

    #[test]
    fn scene_template_json_matches_alpha03_obs_contract() {
        let template_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("obs-templates")
            .join("scene-template.json");
        let raw =
            fs::read_to_string(&template_path).expect("read obs-templates/scene-template.json");
        let doc: Value = serde_json::from_str(&raw).expect("valid JSON");

        assert_eq!(doc["name"], OBS_SCENE_COLLECTION_NAME);
        assert_eq!(doc["current_transition"], "Cut");
        let sources = doc["sources"].as_array().unwrap();

        let gc = sources
            .iter()
            .find(|s| s["name"] == OBS_GAME_CAPTURE_NAME)
            .expect("PUBG Game Capture source");
        assert_eq!(gc["settings"]["window"], PUBG_OBS_WINDOW);
        assert_eq!(gc["settings"]["capture_mode"], "window");
        assert_eq!(gc["settings"]["priority"], 0);
        assert_eq!(gc["settings"]["limit_framerate"], true);

        let wc = sources
            .iter()
            .find(|s| s["name"] == OBS_WINDOW_CAPTURE_NAME)
            .expect("PUBG Window Capture source");
        assert_eq!(wc["uuid"], "7b2e1b30-4f10-4c9a-9a11-000000000006");
        assert_eq!(wc["id"], "window_capture");
        assert_eq!(wc["settings"]["window"], PUBG_OBS_WINDOW);
        assert_eq!(wc["settings"]["method"], 2);
        assert_eq!(wc["settings"]["priority"], 0);
        assert_eq!(wc["settings"]["cursor"], true);
        assert_eq!(wc["settings"]["client_area"], true);
        assert_eq!(wc["settings"]["force_sdr"], false);
        assert!(wc["settings"].get("capture_cursor").is_none());

        let dc = sources
            .iter()
            .find(|s| s["name"] == OBS_DISPLAY_CAPTURE_NAME)
            .expect("PUBG Display Capture source");
        assert_eq!(dc["id"], "monitor_capture");
        assert_eq!(dc["settings"]["method"], 0);
        assert_eq!(dc["settings"]["monitor_id"], OBS_FALLBACK_MONITOR_ID);
        assert_eq!(dc["settings"]["capture_cursor"], true);

        let desktop = sources
            .iter()
            .find(|s| s["name"] == OBS_DESKTOP_AUDIO_NAME)
            .expect("Desktop Audio source");
        assert_eq!(desktop["mixers"], 3);

        let mic = sources
            .iter()
            .find(|s| s["name"] == OBS_MIC_INPUT_NAME)
            .expect("Mic/Aux source");
        assert_eq!(mic["mixers"], 5);

        let scene = sources
            .iter()
            .find(|s| s["name"] == OBS_SCENE_NAME)
            .expect("PUBGAutoRec scene");
        assert_eq!(scene["settings"]["id_counter"], 5);
        let items = scene["settings"]["items"].as_array().unwrap();
        let gc_item = items
            .iter()
            .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
            .unwrap();
        assert_eq!(gc_item["visible"], true);
        assert_eq!(gc_item["align"], 5);
        assert_eq!(gc_item["bounds_type"], 2);
        assert_eq!(gc_item["bounds"]["x"], 1920.0);
        assert_eq!(gc_item["bounds"]["y"], 1080.0);

        let wc_item = items
            .iter()
            .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
            .unwrap();
        assert_eq!(wc_item["id"], 5);
        assert_eq!(wc_item["visible"], false);
        assert_eq!(wc_item["align"], 5);
        assert_eq!(wc_item["bounds_type"], 2);
        assert_eq!(wc_item["bounds"]["x"], 1920.0);
        assert_eq!(wc_item["bounds"]["y"], 1080.0);

        let dc_item = items
            .iter()
            .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
            .unwrap();
        assert_eq!(dc_item["visible"], false);
        assert_eq!(dc_item["align"], 5);
        assert_eq!(dc_item["bounds_type"], 2);
        assert_eq!(dc_item["bounds"]["x"], 1920.0);
        assert_eq!(dc_item["bounds"]["y"], 1080.0);
    }

    #[tokio::test]
    async fn obs_ws_client_queries_scene_collection_audio_devices_and_applies_hot_settings() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let recorded_requests = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recorded_for_server = Arc::clone(&recorded_requests);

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

            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                let req_type = req["d"]["requestType"].as_str().unwrap().to_string();
                let req_id = req["d"]["requestId"].as_str().unwrap().to_string();
                let req_data = req["d"]["requestData"].clone();
                recorded_for_server
                    .lock()
                    .unwrap()
                    .push((req_type.clone(), req_data.clone()));

                let response_data = match req_type.as_str() {
                    "GetSceneCollectionList" => json!({
                        "currentSceneCollectionName": OBS_SCENE_COLLECTION_NAME,
                        "sceneCollections": [OBS_SCENE_COLLECTION_NAME, "ExternalStream"]
                    }),
                    "GetInputPropertiesListPropertyItems" => {
                        match req_data["propertyName"].as_str().unwrap() {
                            "device_id" => match req_data["inputName"].as_str().unwrap() {
                                OBS_DESKTOP_AUDIO_NAME => json!({
                                    "propertyItems": [
                                        { "itemName": "Default", "itemValue": "default", "itemEnabled": true },
                                        { "itemName": "Voicemeeter Input", "itemValue": "{desktop-vm}", "itemEnabled": true }
                                    ]
                                }),
                                OBS_MIC_INPUT_NAME => json!({
                                    "propertyItems": [
                                        { "itemName": "Default", "itemValue": "default", "itemEnabled": true },
                                        { "itemName": "USB Condenser Mic", "itemValue": "{mic-usb}", "itemEnabled": true }
                                    ]
                                }),
                                other => panic!("unexpected audio inputName: {other}"),
                            },
                            "window" => json!({
                                "propertyItems": [
                                    { "itemName": "[TslGame.exe]: ", "itemValue": ":AuxiliaryWnd:TslGame.exe", "itemEnabled": true },
                                    { "itemName": "[TslGame.exe]: PUBG: BATTLEGROUNDS ", "itemValue": PUBG_OBS_WINDOW, "itemEnabled": true }
                                ]
                            }),
                            "monitor_id" => json!({
                                "propertyItems": [
                                    { "itemName": "DELL U2720Q: 2560x1440 @ 2560,0", "itemValue": r"\\?\DISPLAY#DEL#2", "itemEnabled": true },
                                    { "itemName": "BOE0A1F: 2560x1440 @ 0,0 (Primary Monitor)", "itemValue": r"\\?\DISPLAY#BOE#1", "itemEnabled": true }
                                ]
                            }),
                            other => panic!("unexpected propertyName: {other}"),
                        }
                    }
                    "SetInputSettings" => {
                        assert_eq!(req_data["overlay"], true);
                        Value::Null
                    }
                    "GetSceneItemId" => {
                        assert_eq!(req_data["sceneName"], OBS_SCENE_NAME);
                        match req_data["sourceName"].as_str().unwrap() {
                            OBS_GAME_CAPTURE_NAME => json!({ "sceneItemId": 11 }),
                            OBS_DISPLAY_CAPTURE_NAME => json!({ "sceneItemId": 22 }),
                            OBS_WINDOW_CAPTURE_NAME => json!({ "sceneItemId": 33 }),
                            other => panic!("unexpected sourceName: {other}"),
                        }
                    }
                    "SetSceneItemEnabled" => {
                        assert_eq!(req_data["sceneName"], OBS_SCENE_NAME);
                        Value::Null
                    }
                    other => panic!("unexpected requestType: {other}"),
                };

                let mut d = serde_json::Map::new();
                d.insert("requestType".into(), json!(req_type));
                d.insert("requestId".into(), json!(req_id));
                d.insert(
                    "requestStatus".into(),
                    json!({ "result": true, "code": 100 }),
                );
                if !response_data.is_null() {
                    d.insert("responseData".into(), response_data);
                }
                let resp = json!({ "op": 7, "d": Value::Object(d) });
                ws.send(Message::Text(resp.to_string().into()))
                    .await
                    .unwrap();
            }
        });

        let client = ObsWsClient::connect(port, "").await.unwrap();

        assert_eq!(
            client.current_scene_collection().await.unwrap(),
            OBS_SCENE_COLLECTION_NAME
        );

        let devices = client.list_audio_devices().await.unwrap();
        assert_eq!(
            devices.desktop,
            vec![
                ObsAudioDevice {
                    id: "default".into(),
                    name: "Default".into(),
                },
                ObsAudioDevice {
                    id: "{desktop-vm}".into(),
                    name: "Voicemeeter Input".into(),
                },
            ]
        );
        assert_eq!(
            devices.mic,
            vec![
                ObsAudioDevice {
                    id: "default".into(),
                    name: "Default".into(),
                },
                ObsAudioDevice {
                    id: "{mic-usb}".into(),
                    name: "USB Condenser Mic".into(),
                },
            ]
        );

        client
            .set_audio_device(OBS_DESKTOP_AUDIO_NAME, "{desktop-vm}")
            .await
            .unwrap();
        client
            .set_audio_device(OBS_MIC_INPUT_NAME, "")
            .await
            .unwrap();

        client
            .apply_capture_mode(CaptureMode::Game, false)
            .await
            .unwrap();
        client
            .apply_capture_mode(CaptureMode::GameFullscreen, false)
            .await
            .unwrap();
        client
            .apply_capture_mode(CaptureMode::WindowWgc, true)
            .await
            .unwrap();
        client
            .apply_capture_mode(CaptureMode::Display, true)
            .await
            .unwrap();
        client
            .sync_pubg_window_target("PUBG：绝地求生 :UnrealWindow:TslGame.exe", true)
            .await
            .unwrap();

        drop(client);
        server_task.await.unwrap();

        let log = recorded_requests.lock().unwrap();
        // Verify set_audio_device payloads
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_DESKTOP_AUDIO_NAME
                && d["inputSettings"]["device_id"] == "{desktop-vm}"
                && d["overlay"] == true
        }));
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_MIC_INPUT_NAME
                && d["inputSettings"]["device_id"] == "default"
                && d["overlay"] == true
        }));
        // Verify Game & GameFullscreen update PUBG Game Capture with priority 0 and limit_framerate
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_GAME_CAPTURE_NAME
                && d["inputSettings"]["capture_mode"] == "window"
                && d["inputSettings"]["window"] == PUBG_OBS_WINDOW
                && d["inputSettings"]["priority"] == 0
                && d["inputSettings"]["limit_framerate"] == true
        }));
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_GAME_CAPTURE_NAME
                && d["inputSettings"]["capture_mode"] == "any_fullscreen"
                && d["inputSettings"]["window"] == PUBG_OBS_WINDOW
                && d["inputSettings"]["priority"] == 0
                && d["inputSettings"]["limit_framerate"] == true
        }));
        // Verify WindowWgc uses cursor: true (never capture_cursor) and method: 2
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_WINDOW_CAPTURE_NAME
                && d["inputSettings"]["method"] == 2
                && d["inputSettings"]["priority"] == 0
                && d["inputSettings"]["cursor"] == true
                && d["inputSettings"]["client_area"] == true
                && d["inputSettings"].get("capture_cursor").is_none()
        }));
        // Verify Display applies discovered primary monitor_id + WGC method 2 on hybrid laptop
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_DISPLAY_CAPTURE_NAME
                && d["inputSettings"]["monitor_id"] == r"\\?\DISPLAY#BOE#1"
                && d["inputSettings"]["method"] == 2
                && d["inputSettings"]["capture_cursor"] == true
        }));
        // Verify sync_pubg_window_target synced Track 4 PUBG Game Audio with priority 0
        assert!(log.iter().any(|(t, d)| {
            t == "SetInputSettings"
                && d["inputName"] == OBS_PUBG_AUDIO_NAME
                && d["inputSettings"]["window"] == "PUBG：绝地求生 :UnrealWindow:TslGame.exe"
                && d["inputSettings"]["priority"] == 0
        }));

        // Verify scene item toggles across all 4 modes
        let tail_enabled: Vec<(i64, bool)> = log
            .iter()
            .filter(|(t, _)| t == "SetSceneItemEnabled")
            .map(|(_, d)| {
                (
                    d["sceneItemId"].as_i64().unwrap(),
                    d["sceneItemEnabled"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            tail_enabled,
            vec![
                (11, true),
                (22, false),
                (33, false), // Game
                (11, true),
                (22, false),
                (33, false), // GameFullscreen
                (11, false),
                (22, false),
                (33, true), // WindowWgc
                (11, false),
                (22, true),
                (33, false), // Display
            ]
        );
    }

    #[tokio::test]
    async fn obs_ws_client_list_audio_devices_tolerates_missing_input_on_external_obs() {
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

            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                let req_type = req["d"]["requestType"].as_str().unwrap();
                let req_id = req["d"]["requestId"].as_str().unwrap();
                let req_data = &req["d"]["requestData"];

                let resp = match req_type {
                    "GetSceneCollectionList" => json!({
                        "op": 7,
                        "d": {
                            "requestType": req_type,
                            "requestId": req_id,
                            "requestStatus": { "result": true, "code": 100 },
                            "responseData": { "currentSceneCollectionName": "UserPersonalStream" }
                        }
                    }),
                    "GetInputPropertiesListPropertyItems" => {
                        if req_data["inputName"] == OBS_DESKTOP_AUDIO_NAME {
                            json!({
                                "op": 7,
                                "d": {
                                    "requestType": req_type,
                                    "requestId": req_id,
                                    "requestStatus": { "result": true, "code": 100 },
                                    "responseData": {
                                        "propertyItems": [
                                            { "itemName": "Default", "itemValue": "default" }
                                        ]
                                    }
                                }
                            })
                        } else {
                            // External OBS deleted Mic/Aux
                            json!({
                                "op": 7,
                                "d": {
                                    "requestType": req_type,
                                    "requestId": req_id,
                                    "requestStatus": {
                                        "result": false,
                                        "code": 600,
                                        "comment": "No source was found by the name of Mic/Aux"
                                    }
                                }
                            })
                        }
                    }
                    other => panic!("unexpected requestType: {other}"),
                };
                ws.send(Message::Text(resp.to_string().into()))
                    .await
                    .unwrap();
            }
        });

        let client = ObsWsClient::connect(port, "").await.unwrap();
        assert_eq!(
            client.current_scene_collection().await.unwrap(),
            "UserPersonalStream"
        );
        let devices = client.list_audio_devices().await.unwrap();
        assert_eq!(devices.desktop.len(), 1);
        assert!(devices.mic.is_empty());

        drop(client);
        server_task.await.unwrap();
    }

    #[test]
    fn alpha04_obs3023_encoder_ids_zero_3d_presets_and_preview_disabled_ini() {
        assert_eq!(ObsEncoder::JimNvenc.as_obs_id(), "jim_nvenc");
        assert_eq!(ObsEncoder::AmdAmfH264.as_obs_id(), "h264_texture_amf");
        assert_eq!(ObsEncoder::ObsQsv11.as_obs_id(), "obs_qsv11_v2");
        assert_eq!(ObsEncoder::ObsX264.as_obs_id(), "obs_x264");

        let nvenc: Value =
            serde_json::from_str(&render_record_encoder_json(ObsEncoder::JimNvenc)).unwrap();
        assert_eq!(
            (
                &nvenc["rate_control"],
                &nvenc["cqp"],
                &nvenc["keyint_sec"],
                &nvenc["preset2"],
                &nvenc["tune"]
            ),
            (
                &json!("CQP"),
                &json!(22),
                &json!(2),
                &json!("p3"),
                &json!("hq")
            )
        );
        assert_eq!(
            (
                &nvenc["multipass"],
                &nvenc["psycho_aq"],
                &nvenc["lookahead"],
                &nvenc["bf"],
                &nvenc["profile"]
            ),
            (
                &json!("disabled"),
                &json!(false),
                &json!(false),
                &json!(0),
                &json!("high")
            )
        );

        let amf: Value =
            serde_json::from_str(&render_record_encoder_json(ObsEncoder::AmdAmfH264)).unwrap();
        assert_eq!(
            (
                &amf["rate_control"],
                &amf["cqp"],
                &amf["preset"],
                &amf["bf"],
                &amf["keyint_sec"],
                &amf["profile"]
            ),
            (
                &json!("CQP"),
                &json!(22),
                &json!("speed"),
                &json!(0),
                &json!(2),
                &json!("high")
            )
        );

        let qsv: Value =
            serde_json::from_str(&render_record_encoder_json(ObsEncoder::ObsQsv11)).unwrap();
        assert_eq!(
            (
                &qsv["rate_control"],
                &qsv["icq_quality"],
                &qsv["keyint_sec"],
                &qsv["target_usage"],
                &qsv["latency"],
                &qsv["bframes"],
                &qsv["profile"]
            ),
            (
                &json!("ICQ"),
                &json!(22),
                &json!(2),
                &json!("TU6"),
                &json!("normal"),
                &json!(0),
                &json!("high")
            )
        );

        let x264: Value =
            serde_json::from_str(&render_record_encoder_json(ObsEncoder::ObsX264)).unwrap();
        assert_eq!(
            (
                &x264["rate_control"],
                &x264["crf"],
                &x264["keyint_sec"],
                &x264["preset"],
                &x264["profile"]
            ),
            (
                &json!("CRF"),
                &json!(23),
                &json!(2),
                &json!("superfast"),
                &json!("high")
            )
        );

        assert!(render_global_ini().contains("PreviewEnabled=false"));
        let global_tpl_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("obs-templates")
            .join("global.ini");
        assert!(fs::read_to_string(global_tpl_path)
            .unwrap()
            .contains("PreviewEnabled=false"));
    }

    #[test]
    fn scene_json_and_template_contain_all_three_video_sources_priority_zero_and_wgc_cursor_key() {
        let cfg = AppConfig {
            capture_mode: CaptureMode::WindowWgc,
            capture_pubg_audio_track: true,
            ..AppConfig::default()
        };
        let doc: Value = serde_json::from_str(&render_scene_json(
            DisplaySize {
                width: 2560,
                height: 1440,
            },
            &cfg,
            true,
        ))
        .unwrap();
        let sources = doc["sources"].as_array().unwrap();
        let find = |n: &str| sources.iter().find(|s| s["name"] == n).unwrap();
        assert_eq!(
            (
                &find(OBS_GAME_CAPTURE_NAME)["settings"]["window"],
                &find(OBS_GAME_CAPTURE_NAME)["settings"]["priority"],
                &find(OBS_GAME_CAPTURE_NAME)["settings"]["limit_framerate"]
            ),
            (
                &json!("PUBG#3A BATTLEGROUNDS :UnrealWindow:TslGame.exe"),
                &json!(0),
                &json!(true)
            )
        );
        let wc = find(OBS_WINDOW_CAPTURE_NAME);
        assert_eq!(
            (
                &wc["id"],
                &wc["settings"]["method"],
                &wc["settings"]["priority"],
                &wc["settings"]["cursor"],
                &wc["settings"]["client_area"],
                &wc["settings"]["force_sdr"]
            ),
            (
                &json!("window_capture"),
                &json!(2),
                &json!(0),
                &json!(true),
                &json!(true),
                &json!(false)
            )
        );
        assert!(wc["settings"].get("capture_cursor").is_none());
        assert_eq!(
            (
                &find(OBS_DISPLAY_CAPTURE_NAME)["settings"]["method"],
                &find(OBS_DISPLAY_CAPTURE_NAME)["settings"]["monitor_id"]
            ),
            (&json!(2), &json!(r"\\.\DISPLAY1"))
        );
        assert_eq!(find(OBS_PUBG_AUDIO_NAME)["settings"]["priority"], 0);

        let items = find(OBS_SCENE_NAME)["settings"]["items"]
            .as_array()
            .unwrap();
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_GAME_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_WINDOW_CAPTURE_NAME)
                .unwrap()["visible"],
            true
        );
        assert_eq!(
            items
                .iter()
                .find(|i| i["name"] == OBS_DISPLAY_CAPTURE_NAME)
                .unwrap()["visible"],
            false
        );
    }

    #[test]
    fn picks_pubg_unreal_window_primary_monitor_and_computes_reset_safe_lag_delta() {
        let win_payload = json!({ "propertyItems": [
            { "itemName": "[TslGame.exe]: ", "itemValue": ":AuxiliaryWnd:TslGame.exe", "itemEnabled": true },
            { "itemName": "[TslGame.exe]: PUBG：绝地求生 ", "itemValue": "PUBG：绝地求生 :UnrealWindow:TslGame.exe", "itemEnabled": true }
        ]});
        assert_eq!(
            pick_pubg_obs_window(&win_payload).as_deref(),
            Some("PUBG：绝地求生 :UnrealWindow:TslGame.exe")
        );

        let fallback_win_payload = json!({ "propertyItems": [
            { "itemName": "[TslGame.exe]: ", "itemValue": ":AuxiliaryWnd:TslGame.exe", "itemEnabled": true },
            { "itemName": "[TslGame.exe]: PUBG", "itemValue": "PUBG#3A BATTLEGROUNDS :OtherClass:TslGame.exe", "itemEnabled": true }
        ]});
        assert_eq!(
            pick_pubg_obs_window(&fallback_win_payload).as_deref(),
            Some("PUBG#3A BATTLEGROUNDS :OtherClass:TslGame.exe")
        );

        let mon_payload = json!({ "propertyItems": [
            { "itemName": "DELL U2720Q: 2560x1440 @ 2560,0", "itemValue": r"\\?\DISPLAY#DEL#2", "itemEnabled": true },
            { "itemName": "BOE0A1F: 2560x1440 @ 0,0 (主显示器)", "itemValue": r"\\?\DISPLAY#BOE#1", "itemEnabled": true }
        ]});
        assert_eq!(
            pick_primary_monitor_id(&mon_payload).as_deref(),
            Some(r"\\?\DISPLAY#BOE#1")
        );

        let fallback_mon_payload = json!({ "propertyItems": [
            { "itemName": "Disabled", "itemValue": r"\\?\DISPLAY#OFF#0", "itemEnabled": false },
            { "itemName": "Secondary: 1920x1080 @ 0,1080", "itemValue": r"\\?\DISPLAY#SEC#2", "itemEnabled": true }
        ]});
        assert_eq!(
            pick_primary_monitor_id(&fallback_mon_payload).as_deref(),
            Some(r"\\?\DISPLAY#SEC#2")
        );

        let s = ObsStats {
            active_fps: 60.0,
            avg_frame_render_ms: 1.2,
            render_skipped_frames: 10,
            render_total_frames: 1000,
            output_skipped_frames: 5,
            output_total_frames: 1000,
            cpu_usage: 2.0,
        };
        let e = ObsStats {
            active_fps: 60.0,
            avg_frame_render_ms: 1.5,
            render_skipped_frames: 15,
            render_total_frames: 1500,
            output_skipped_frames: 7,
            output_total_frames: 1500,
            cpu_usage: 2.5,
        };
        let delta = compute_segment_lag_delta(&s, &e);
        assert_eq!(
            (delta.render_skipped_delta, delta.render_total_delta),
            (5, 500)
        );
        assert!((delta.render_lag_pct - 1.0).abs() < 1e-6);
        assert_eq!(
            (delta.output_skipped_delta, delta.output_total_delta),
            (2, 500)
        );
        assert!((delta.encode_lag_pct - 0.4).abs() < 1e-6);

        // OBS counter reset (end < start) falls back to 0-baseline without underflow or NaN
        let reset = ObsStats {
            active_fps: 60.0,
            avg_frame_render_ms: 1.0,
            render_skipped_frames: 2,
            render_total_frames: 200,
            output_skipped_frames: 1,
            output_total_frames: 200,
            cpu_usage: 1.5,
        };
        let rdelta = compute_segment_lag_delta(&e, &reset);
        assert_eq!(
            (rdelta.render_skipped_delta, rdelta.render_total_delta),
            (2, 200)
        );
        assert!((rdelta.render_lag_pct - 1.0).abs() < 1e-6);
        assert_eq!(
            (rdelta.output_skipped_delta, rdelta.output_total_delta),
            (1, 200)
        );
        assert!((rdelta.encode_lag_pct - 0.5).abs() < 1e-6);

        // Zero frames produces 0.0% without NaN
        let zero = ObsStats::default();
        let zdelta = compute_segment_lag_delta(&zero, &zero);
        assert!(!zdelta.render_lag_pct.is_nan() && !zdelta.encode_lag_pct.is_nan());
        assert_eq!(zdelta.render_lag_pct, 0.0);
        assert_eq!(zdelta.encode_lag_pct, 0.0);
    }

    #[tokio::test]
    async fn obs_ws_client_reads_7_field_get_stats_and_handles_missing_window_capture_source() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let toggled_items = Arc::new(Mutex::new(Vec::<(i64, bool)>::new()));
        let toggled_for_server = Arc::clone(&toggled_items);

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

            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                let req_type = req["d"]["requestType"].as_str().unwrap();
                let req_id = req["d"]["requestId"].as_str().unwrap();
                let req_data = &req["d"]["requestData"];

                let resp = match req_type {
                    "GetStats" => json!({
                        "op": 7,
                        "d": {
                            "requestType": req_type,
                            "requestId": req_id,
                            "requestStatus": { "result": true, "code": 100 },
                            "responseData": {
                                "activeFps": 59.94,
                                "averageFrameRenderTime": 1.45,
                                "renderSkippedFrames": 12,
                                "renderTotalFrames": 3600,
                                "outputSkippedFrames": 4,
                                "outputTotalFrames": 3600,
                                "cpuUsage": 3.25
                            }
                        }
                    }),
                    "GetSceneItemId" => match req_data["sourceName"].as_str().unwrap() {
                        OBS_GAME_CAPTURE_NAME => json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 },
                                "responseData": { "sceneItemId": 11 }
                            }
                        }),
                        OBS_DISPLAY_CAPTURE_NAME => json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 },
                                "responseData": { "sceneItemId": 22 }
                            }
                        }),
                        OBS_WINDOW_CAPTURE_NAME => json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": {
                                    "result": false,
                                    "code": 600,
                                    "comment": "No scene items were found in the specified scene by the name of PUBG Window Capture"
                                }
                            }
                        }),
                        other => panic!("unexpected sourceName: {other}"),
                    },
                    "GetInputPropertiesListPropertyItems" => json!({
                        "op": 7,
                        "d": {
                            "requestType": req_type,
                            "requestId": req_id,
                            "requestStatus": { "result": true, "code": 100 },
                            "responseData": {
                                "propertyItems": [
                                    { "itemName": "Primary: 2560x1440 @ 0,0", "itemValue": r"\\?\DISPLAY#PRI#1", "itemEnabled": true }
                                ]
                            }
                        }
                    }),
                    "SetInputSettings" => json!({
                        "op": 7,
                        "d": {
                            "requestType": req_type,
                            "requestId": req_id,
                            "requestStatus": { "result": true, "code": 100 }
                        }
                    }),
                    "SetSceneItemEnabled" => {
                        toggled_for_server.lock().unwrap().push((
                            req_data["sceneItemId"].as_i64().unwrap(),
                            req_data["sceneItemEnabled"].as_bool().unwrap(),
                        ));
                        json!({
                            "op": 7,
                            "d": {
                                "requestType": req_type,
                                "requestId": req_id,
                                "requestStatus": { "result": true, "code": 100 }
                            }
                        })
                    }
                    other => panic!("unexpected requestType: {other}"),
                };

                ws.send(Message::Text(resp.to_string().into()))
                    .await
                    .unwrap();
            }
        });

        let client = ObsWsClient::connect(port, "").await.unwrap();
        let stats = client.get_stats().await.unwrap();
        assert!((stats.active_fps - 59.94).abs() < 1e-6);
        assert!((stats.avg_frame_render_ms - 1.45).abs() < 1e-6);
        assert_eq!(stats.render_skipped_frames, 12);
        assert_eq!(stats.render_total_frames, 3600);
        assert_eq!(stats.output_skipped_frames, 4);
        assert_eq!(stats.output_total_frames, 3600);
        assert!((stats.cpu_usage - 3.25).abs() < 1e-6);

        // Non-WindowWgc modes tolerate missing PUBG Window Capture without erroring
        client
            .apply_capture_mode(CaptureMode::Display, true)
            .await
            .unwrap();
        client
            .apply_capture_mode(CaptureMode::Game, true)
            .await
            .unwrap();
        let toggles_before_wgc = toggled_items.lock().unwrap().len();

        // WindowWgc returns MISSING_WINDOW_CAPTURE_ERR_PREFIX without disabling existing sources
        let err = client
            .apply_capture_mode(CaptureMode::WindowWgc, true)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(MISSING_WINDOW_CAPTURE_ERR_PREFIX),
            "expected missing WGC source prefix, got: {err}"
        );
        assert_eq!(
            toggled_items.lock().unwrap().len(),
            toggles_before_wgc,
            "failed WindowWgc switch must not mutate existing scene item visibility"
        );

        drop(client);
        server_task.await.unwrap();
    }
}
