//! Structured session telemetry, fault-tolerant Release logging, JSON-safe
//! redaction, `agent.md` rendering, and timestamped Diagnostic ZIP packaging.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use chrono::{Datelike, Local, Timelike};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, System};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime as ZipDateTime, ZipWriter};

use crate::config::{AppConfig, CaptureMode};
use crate::gpu_probe::{GpuDiagnostics, ObsGpuPreference};
use crate::obs_controller::{ObsEncoder, ObsStats};
use crate::pubg_settings::{PubgReplayCheckResult, PubgReplayCheckStatus};
use crate::rough_cut_queue::ROUGH_CUT_QUEUE_FILE;
use crate::{AppError, APP_DISPLAY_VERSION, APP_SEMVER};

pub const DIAG_RING_MAX_LINES: usize = 3000;
pub const DIAG_RING_MAX_BYTES: usize = 512 * 1024;
pub const LATEST_LOG_MAX_BYTES: usize = 5 * 1024 * 1024;
pub const OBS_LOG_MAX_BYTES: usize = 200 * 1024;
pub const OBS_LOG_HEAD_BYTES: usize = 60 * 1024;
pub const OBS_LOG_TAIL_BYTES: usize = 140 * 1024;
pub const JOURNAL_LEDGER_CAP: usize = 500;

const LATEST_LOG_FILE_NAME: &str = "latest.log";
const PREV_LOG_FILE_NAME: &str = "prev.log";
const MAX_PORTABLE_OBS_LOGS: usize = 2;
const PENDING_RING_FLUSH_BYTES: usize = 16 * 1024;
const LATEST_LOG_CAP_NOTICE: &[u8] =
    b"\n[PUBGAutoRec] latest.log reached 5 MB cap; further session logs remain in memory ring buffer.\n";

// ---------------------------------------------------------------------------
// Layer 1: Structured SessionJournal & Diagnostic Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvironmentSnapshot {
    pub session_started_at: String,
    pub display_version: String,
    pub semver: String,
    pub os_name: String,
    pub cpu_brand: String,
    pub total_memory_mb: u64,
    pub display_width: u32,
    pub display_height: u32,
    pub resolved_cache_dir: String,
    pub resolved_clips_dir: String,
    pub resolved_export_dir: String,
    pub resolved_demos_dir: Option<String>,
    pub ffmpeg_bin: String,
    pub gpu_diagnostics: Option<GpuDiagnostics>,
    pub pubg_replay_check: Option<PubgReplayCheckResult>,
}

impl EnvironmentSnapshot {
    /// Populates host OS, CPU brand, total RAM, version defaults, and session
    /// start timestamp using `sysinfo`.
    pub fn populate_host_environment(&mut self) {
        if self.session_started_at.is_empty() {
            self.session_started_at = Local::now().to_rfc3339();
        }
        if self.display_version.is_empty() {
            self.display_version = APP_DISPLAY_VERSION.to_string();
        }
        if self.semver.is_empty() {
            self.semver = APP_SEMVER.to_string();
        }

        let mut sys = System::new();
        sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        sys.refresh_cpu_list(CpuRefreshKind::everything());

        self.os_name = System::long_os_version()
            .or_else(|| match (System::name(), System::os_version()) {
                (Some(name), Some(ver)) => Some(format!("{name} {ver}")),
                (Some(name), None) => Some(name),
                _ => None,
            })
            .unwrap_or_else(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH));

        self.cpu_brand = sys
            .cpus()
            .iter()
            .map(|cpu| cpu.brand().trim())
            .find(|brand| !brand.is_empty())
            .unwrap_or("Unknown CPU")
            .to_string();

        self.total_memory_mb = sys.total_memory() / (1024 * 1024);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsLifecycleEvent {
    pub timestamp_ms: i64,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsStatsSample {
    pub timestamp_ms: i64,
    pub phase: String,
    pub stats: ObsStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingSegmentRecord {
    pub segment_id: String,
    pub trigger_source: String,
    pub started_at_ms: i64,
    pub stopped_at_ms: i64,
    pub wall_duration_sec: f64,
    pub stop_reason: String,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub probed_duration_sec: Option<f64>,
    pub audio_track_count: Option<u8>,
    pub manual_marks_count: usize,
    pub capture_mode: CaptureMode,
    pub encoder: ObsEncoder,
    pub render_skipped_delta: u64,
    pub render_total_delta: u64,
    pub render_lag_pct: f64,
    pub output_skipped_delta: u64,
    pub output_total_delta: u64,
    pub encode_lag_pct: f64,
    pub disposition: String,
}

impl Default for RecordingSegmentRecord {
    fn default() -> Self {
        Self {
            segment_id: String::new(),
            trigger_source: String::new(),
            started_at_ms: 0,
            stopped_at_ms: 0,
            wall_duration_sec: 0.0,
            stop_reason: String::new(),
            file_name: String::new(),
            file_size_bytes: 0,
            probed_duration_sec: None,
            audio_track_count: None,
            manual_marks_count: 0,
            capture_mode: CaptureMode::default(),
            encoder: ObsEncoder::ObsX264,
            render_skipped_delta: 0,
            render_total_delta: 0,
            render_lag_pct: 0.0,
            output_skipped_delta: 0,
            output_total_delta: 0,
            encode_lag_pct: 0.0,
            disposition: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DemoRoughCutRecord {
    pub timestamp_ms: i64,
    pub demo_dir_name: String,
    pub match_id: String,
    pub map_raw: String,
    pub map_name: String,
    pub mode: String,
    pub player_name: String,
    pub identity_tier: Option<String>,
    pub summary_kills: Option<u32>,
    pub knockout_count: usize,
    pub kill_count: usize,
    pub knocked_count: usize,
    pub death_count: usize,
    pub rank: Option<u32>,
    pub match_duration_sec: f64,
    pub parse_error: Option<String>,
    pub planned_clips: usize,
    pub out_of_range_events: usize,
    pub orphan_marks: usize,
    pub generated_clips: usize,
    pub output_dir: Option<String>,
    pub cache_action: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EditExportUploadRecord {
    pub timestamp_ms: i64,
    pub category: String,
    pub action: String,
    pub target: String,
    pub details: String,
    pub success: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticAnomaly {
    pub code: String,
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticSummaryPreview {
    pub segment_count: usize,
    pub total_recorded_sec: f64,
    pub rough_cut_matches: usize,
    pub rough_cut_clips: usize,
    pub export_count: usize,
    pub anomaly_count: usize,
    pub anomalies: Vec<DiagnosticAnomaly>,
    pub obs_logs_available: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticExportResult {
    pub zip_path: String,
    pub size_bytes: u64,
    pub included_files: Vec<String>,
    pub anomaly_count: usize,
}

#[derive(Debug)]
pub struct DiagnosticExportParams<'a> {
    pub app_root: &'a Path,
    pub cache_dir: &'a Path,
    pub logs_dir: &'a Path,
    pub target_path: Option<&'a Path>,
    pub include_obs_logs: bool,
    pub config: &'a AppConfig,
    pub journal: &'a SessionJournal,
    pub ring_buffer: &'a TracingRingBuffer,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionJournal {
    pub environment: EnvironmentSnapshot,
    pub obs_events: VecDeque<ObsLifecycleEvent>,
    pub obs_stats_samples: VecDeque<ObsStatsSample>,
    pub recording_segments: VecDeque<RecordingSegmentRecord>,
    pub demo_rough_cuts: VecDeque<DemoRoughCutRecord>,
    pub edit_export_upload: VecDeque<EditExportUploadRecord>,
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T, cap: usize) {
    while queue.len() >= cap {
        queue.pop_front();
    }
    queue.push_back(item);
}

impl SessionJournal {
    pub fn record_obs_event(&mut self, event: ObsLifecycleEvent) {
        push_bounded(&mut self.obs_events, event, JOURNAL_LEDGER_CAP);
    }

    pub fn record_obs_stats(&mut self, sample: ObsStatsSample) {
        push_bounded(&mut self.obs_stats_samples, sample, JOURNAL_LEDGER_CAP);
    }

    pub fn record_segment(&mut self, record: RecordingSegmentRecord) {
        push_bounded(&mut self.recording_segments, record, JOURNAL_LEDGER_CAP);
    }

    pub fn update_segment_by_id<F>(&mut self, segment_id: &str, updater: F) -> bool
    where
        F: FnOnce(&mut RecordingSegmentRecord),
    {
        if let Some(seg) = self
            .recording_segments
            .iter_mut()
            .rev()
            .find(|seg| seg.segment_id == segment_id)
        {
            updater(seg);
            true
        } else {
            false
        }
    }

    pub fn record_demo_rough_cut(&mut self, record: DemoRoughCutRecord) {
        push_bounded(&mut self.demo_rough_cuts, record, JOURNAL_LEDGER_CAP);
    }

    pub fn record_edit_export_upload(&mut self, record: EditExportUploadRecord) {
        push_bounded(&mut self.edit_export_upload, record, JOURNAL_LEDGER_CAP);
    }

    pub fn preview(&self, obs_logs_available: bool) -> DiagnosticSummaryPreview {
        let segment_count = self.recording_segments.len();
        let total_recorded_sec: f64 = self
            .recording_segments
            .iter()
            .map(|seg| {
                seg.probed_duration_sec
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .unwrap_or_else(|| {
                        if seg.wall_duration_sec.is_finite() && seg.wall_duration_sec > 0.0 {
                            seg.wall_duration_sec
                        } else {
                            0.0
                        }
                    })
            })
            .sum();

        let rough_cut_matches = self.demo_rough_cuts.len();
        let rough_cut_clips: usize = self
            .demo_rough_cuts
            .iter()
            .map(|rec| rec.generated_clips)
            .sum();

        let export_count = count_export_runs(&self.edit_export_upload);
        let anomalies = detect_diagnostic_anomalies(self);
        let anomaly_count = anomalies.len();

        DiagnosticSummaryPreview {
            segment_count,
            total_recorded_sec,
            rough_cut_matches,
            rough_cut_clips,
            export_count,
            anomaly_count,
            anomalies,
            obs_logs_available,
        }
    }
}

fn count_export_runs(records: &VecDeque<EditExportUploadRecord>) -> usize {
    let mut starts = 0usize;
    let mut terminals = 0usize;

    for rec in records {
        if !rec.category.eq_ignore_ascii_case("export") {
            continue;
        }
        let action = rec.action.to_ascii_lowercase();
        match action.as_str() {
            "start" | "started" => starts += 1,
            "warning" | "fallback_warning" => {}
            _ => terminals += 1,
        }
    }

    if starts > 0 && terminals > 0 {
        starts.max(terminals)
    } else if terminals > 0 {
        terminals
    } else {
        starts
    }
}

// ---------------------------------------------------------------------------
// Layer 2: In-Memory TracingRingBuffer, 5 MB RollingCrashLogFile & FaultTolerantLogWriter
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct RingBufferInner {
    lines: VecDeque<String>,
    total_bytes: usize,
}

/// Bounded in-memory tracing log ring buffer (3,000 lines / 512 KB cap).
#[derive(Debug, Default)]
pub struct TracingRingBuffer {
    inner: Mutex<RingBufferInner>,
}

impl TracingRingBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one or more lines to the ring buffer, evicting oldest lines
    /// whenever the line count (`DIAG_RING_MAX_LINES`) or total byte budget
    /// (`DIAG_RING_MAX_BYTES`) would be exceeded.
    pub fn push_line(&self, line: &str) {
        if line.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let normalized = line.strip_suffix('\n').unwrap_or(line);

        for raw_segment in normalized.split('\n') {
            let trimmed = raw_segment.strip_suffix('\r').unwrap_or(raw_segment);
            let max_content_bytes = DIAG_RING_MAX_BYTES.saturating_sub(1);
            let kept = if trimmed.len() > max_content_bytes {
                &trimmed[..floor_char_boundary(trimmed, max_content_bytes)]
            } else {
                trimmed
            };

            let entry_bytes = kept.len() + 1;
            while !guard.lines.is_empty()
                && (guard.lines.len() >= DIAG_RING_MAX_LINES
                    || guard.total_bytes + entry_bytes > DIAG_RING_MAX_BYTES)
            {
                if let Some(evicted) = guard.lines.pop_front() {
                    guard.total_bytes = guard.total_bytes.saturating_sub(evicted.len() + 1);
                }
            }

            guard.lines.push_back(kept.to_string());
            guard.total_bytes += entry_bytes;
        }
    }

    /// Returns a newline-delimited snapshot of all buffered lines.
    pub fn snapshot_text(&self) -> String {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.lines.is_empty() {
            return String::new();
        }
        let mut out = String::with_capacity(guard.total_bytes);
        for line in &guard.lines {
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lines
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Default)]
struct CrashLogInner {
    file: Option<File>,
    written_bytes: usize,
    capped: bool,
}

/// Startup-rotating single-session crash log (`latest.log` -> `prev.log` ONLY
/// at startup). Stops appending at `LATEST_LOG_MAX_BYTES` (5 MB) without ever
/// clobbering `prev.log`, and degrades silently to a no-op if `logs_dir` is
/// unwritable or read-only.
#[derive(Debug)]
pub struct RollingCrashLogFile {
    inner: Mutex<CrashLogInner>,
    capped_flag: AtomicBool,
}

impl RollingCrashLogFile {
    pub fn init_at(logs_dir: &Path) -> Self {
        if fs::create_dir_all(logs_dir).is_err() {
            return Self::noop();
        }

        let latest_path = logs_dir.join(LATEST_LOG_FILE_NAME);
        let prev_path = logs_dir.join(PREV_LOG_FILE_NAME);

        // Rotate non-empty previous `latest.log` -> `prev.log` ONLY at startup.
        if let Ok(meta) = fs::metadata(&latest_path) {
            if meta.is_file() && meta.len() > 0 {
                if prev_path.exists() {
                    let _ = fs::remove_file(&prev_path);
                }
                if fs::rename(&latest_path, &prev_path).is_err() {
                    let _ = fs::copy(&latest_path, &prev_path);
                }
            }
        }

        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&latest_path)
            .ok();

        Self {
            inner: Mutex::new(CrashLogInner {
                file,
                written_bytes: 0,
                capped: false,
            }),
            capped_flag: AtomicBool::new(false),
        }
    }

    fn noop() -> Self {
        Self {
            inner: Mutex::new(CrashLogInner::default()),
            capped_flag: AtomicBool::new(false),
        }
    }

    /// Appends bytes to `latest.log` up to `LATEST_LOG_MAX_BYTES`. Once capped,
    /// stops further disk writes while preserving `prev.log` untouched.
    pub fn write_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.capped_flag.load(Ordering::Relaxed) {
            return;
        }

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.capped || guard.file.is_none() {
            return;
        }

        if guard.written_bytes.saturating_add(bytes.len()) > LATEST_LOG_MAX_BYTES {
            guard.capped = true;
            self.capped_flag.store(true, Ordering::Relaxed);
            if let Some(ref mut file) = guard.file {
                let _ = file.write_all(LATEST_LOG_CAP_NOTICE);
                let _ = file.flush();
            }
            guard.written_bytes = guard
                .written_bytes
                .saturating_add(LATEST_LOG_CAP_NOTICE.len());
            return;
        }

        if let Some(ref mut file) = guard.file {
            if file.write_all(bytes).is_ok() {
                guard.written_bytes = guard.written_bytes.saturating_add(bytes.len());
            }
        }
    }

    pub fn flush(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut file) = guard.file {
            let _ = file.flush();
        }
    }

    pub fn is_capped(&self) -> bool {
        self.capped_flag.load(Ordering::Relaxed)
    }
}

/// Fault-tolerant composite `std::io::Write` sink for `tracing_subscriber`.
///
/// Strictly writes in order `ring -> crash_file -> stdout_sink` and swallows
/// individual disk/stdout I/O errors so a failing Windows GUI `stdout`
/// (`windows_subsystem = "windows"`) NEVER interrupts in-memory or disk logging.
pub struct FaultTolerantLogWriter {
    ring: Arc<TracingRingBuffer>,
    crash_file: Arc<RollingCrashLogFile>,
    stdout_sink: Option<Box<dyn Write + Send>>,
    pending_ring_buf: Vec<u8>,
}

impl FaultTolerantLogWriter {
    pub fn new(
        ring: Arc<TracingRingBuffer>,
        crash_file: Arc<RollingCrashLogFile>,
        stdout_sink: Option<Box<dyn Write + Send>>,
    ) -> Self {
        Self {
            ring,
            crash_file,
            stdout_sink,
            pending_ring_buf: Vec::new(),
        }
    }

    fn drain_complete_ring_lines(&mut self) {
        while let Some(pos) = self.pending_ring_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = self.pending_ring_buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line_bytes);
            self.ring.push_line(&text);
        }
        if self.pending_ring_buf.len() >= PENDING_RING_FLUSH_BYTES {
            let chunk = std::mem::take(&mut self.pending_ring_buf);
            let text = String::from_utf8_lossy(&chunk);
            self.ring.push_line(&text);
        }
    }

    fn flush_pending_ring(&mut self) {
        if !self.pending_ring_buf.is_empty() {
            let chunk = std::mem::take(&mut self.pending_ring_buf);
            let text = String::from_utf8_lossy(&chunk);
            self.ring.push_line(&text);
        }
    }
}

impl Write for FaultTolerantLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        // 1. In-memory ring buffer first (never fails).
        self.pending_ring_buf.extend_from_slice(buf);
        self.drain_complete_ring_lines();

        // 2. Rolling crash log file second (swallows disk errors).
        self.crash_file.write_bytes(buf);

        // 3. Stdout sink last (swallows broken-pipe / missing-console errors).
        if let Some(ref mut sink) = self.stdout_sink {
            let _ = sink.write_all(buf);
        }

        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_pending_ring();
        self.crash_file.flush();
        if let Some(ref mut sink) = self.stdout_sink {
            let _ = sink.flush();
        }
        Ok(())
    }
}

impl Drop for FaultTolerantLogWriter {
    fn drop(&mut self) {
        self.flush_pending_ring();
    }
}

// ---------------------------------------------------------------------------
// Automatic Diagnostic Anomaly Detection
// ---------------------------------------------------------------------------

fn is_unexpected_obs_disconnect(ev: &ObsLifecycleEvent) -> bool {
    let kind = ev.kind.to_ascii_lowercase();
    if kind == "obs_disconnected_during_session" {
        return true;
    }
    kind.contains("disconnect")
        && !kind.contains("planned")
        && !kind.contains("graceful")
        && !kind.contains("intentional")
        && !kind.contains("shutdown")
}

/// Computes high-signal diagnostic anomalies from the current `SessionJournal`.
pub fn detect_diagnostic_anomalies(journal: &SessionJournal) -> Vec<DiagnosticAnomaly> {
    let mut anomalies = Vec::new();

    if let Some(ref gpu) = journal.environment.gpu_diagnostics {
        if gpu.obs_running_on_igpu {
            let adapter_desc = gpu
                .obs_actual_d3d11_adapter
                .as_deref()
                .unwrap_or("核显/非目标显卡");
            anomalies.push(DiagnosticAnomaly {
                code: "OBS_RUNNING_ON_IGPU".to_string(),
                severity: "warning".to_string(),
                message: format!(
                    "双显卡环境下便携 OBS 实际运行在核显（{adapter_desc}）上，与目标硬件编码器独显不一致，可能导致画面捕获降级或卡顿"
                ),
            });
        }

        if gpu.nvenc_cuda_fallback {
            anomalies.push(DiagnosticAnomaly {
                code: "NVENC_CUDA_FALLBACK".to_string(),
                severity: "warning".to_string(),
                message: "OBS 日志检测到 NVENC 非纹理回退（NV_ENC_ERR_UNSUPPORTED_DEVICE / CUDA 读回），高分辨率录制将增加 PCIe/CPU 拷贝开销".to_string(),
            });
        }

        if gpu.selected_encoder == ObsEncoder::ObsX264 {
            anomalies.push(DiagnosticAnomaly {
                code: "SOFTWARE_X264_FALLBACK".to_string(),
                severity: "warning".to_string(),
                message: "未检测到可用硬件编码器，当前回退至 CPU 软件编码（obs_x264），高分辨率录制可能影响游戏帧率".to_string(),
            });
        }
    }

    let mut lagged_segments = 0usize;
    let mut max_render_lag = 0.0_f64;
    let mut max_encode_lag = 0.0_f64;
    for seg in &journal.recording_segments {
        let render_pct = if seg.render_lag_pct.is_finite() {
            seg.render_lag_pct
        } else {
            0.0
        };
        let encode_pct = if seg.encode_lag_pct.is_finite() {
            seg.encode_lag_pct
        } else {
            0.0
        };
        if render_pct >= 1.0 || encode_pct >= 1.0 {
            lagged_segments += 1;
            max_render_lag = max_render_lag.max(render_pct);
            max_encode_lag = max_encode_lag.max(encode_pct);
        }
    }
    if lagged_segments > 0 {
        anomalies.push(DiagnosticAnomaly {
            code: "HIGH_RENDER_OR_ENCODE_LAG".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "检测到 {lagged_segments} 个录屏片段存在 >=1% 渲染/编码丢帧（最高渲染丢帧 {max_render_lag:.2}%、编码丢帧 {max_encode_lag:.2}%）"
            ),
        });
    }

    let guard_triggered_count = journal
        .demo_rough_cuts
        .iter()
        .filter(|rec| rec.cache_action == "preserved_kills_zero_events")
        .count();
    if guard_triggered_count > 0 {
        anomalies.push(DiagnosticAnomaly {
            code: "DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED".to_string(),
            severity: "error".to_string(),
            message: format!(
                "检测到 {guard_triggered_count} 局回放摘要有击杀但未匹配到任何战斗事件，已触发防误删保护并保留缓存原片"
            ),
        });
    }

    if let Some(ref replay_check) = journal.environment.pubg_replay_check {
        if matches!(
            replay_check.status,
            PubgReplayCheckStatus::Disabled | PubgReplayCheckStatus::DisabledWhileRunning
        ) {
            anomalies.push(DiagnosticAnomaly {
                code: "PUBG_REPLAY_DISABLED".to_string(),
                severity: "warning".to_string(),
                message: "检测到 PUBG 客户端回放开关（bUseClientReplay）为关闭状态，对局结束后可能无法生成回放用于自动粗剪".to_string(),
            });
        }
    }

    let disconnect_count = journal
        .obs_events
        .iter()
        .filter(|ev| is_unexpected_obs_disconnect(ev))
        .count();
    if disconnect_count > 0 {
        anomalies.push(DiagnosticAnomaly {
            code: "OBS_DISCONNECTED_DURING_SESSION".to_string(),
            severity: "warning".to_string(),
            message: format!("会话期间检测到 {disconnect_count} 次 OBS WebSocket 意外断开连接"),
        });
    }

    // Order higher severity ("error") before "warning" while preserving relative order.
    anomalies.sort_by_key(|a| if a.severity == "error" { 0u8 } else { 1u8 });
    anomalies
}

// ---------------------------------------------------------------------------
// Strict Redaction Engine (Text + JSON-Leaf-Safe Recursive Redaction)
// ---------------------------------------------------------------------------

struct RedactionRegexes {
    url_creds: Regex,
    rtmp_url: Regex,
    webhook_url: Regex,
    jwt: Regex,
    auth_header: Regex,
    bearer_basic: Regex,
    cookie_header: Regex,
    long_secret_kv: Regex,
    short_id_kv: Regex,
    windows_users_path: Regex,
}

fn redaction_regexes() -> &'static RedactionRegexes {
    static REGEXES: OnceLock<RedactionRegexes> = OnceLock::new();
    REGEXES.get_or_init(|| RedactionRegexes {
        url_creds: Regex::new(r#"(?i)(https?://)[^/\s:@"'<>]+:[^/\s@"'<>]+@"#)
            .expect("valid url_creds regex"),
        rtmp_url: Regex::new(r#"(?i)\brtmps?://[^\s"'<>]+"#).expect("valid rtmp_url regex"),
        webhook_url: Regex::new(
            r#"(?i)https?://(?:open\.(?:feishu\.cn|larksuite\.com)/open-apis/bot/v2/hook/[^\s"'<>]+|(?:(?:ptb|canary)\.)?discord(?:app)?\.com/api/(?:v\d+/)?webhooks/[^\s"'<>]+|oapi\.dingtalk\.com/robot/send\?[^\s"'<>]+|qyapi\.weixin\.qq\.com/cgi-bin/webhook/send\?[^\s"'<>]+)"#,
        )
        .expect("valid webhook_url regex"),
        jwt: Regex::new(r"eyJ[A-Za-z0-9_-]+\.eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+")
            .expect("valid jwt regex"),
        auth_header: Regex::new(
            r#"(?i)(\bAuthorization\s*[:=]\s*)(?:(?:Bearer|Basic|Token)\s+)?[^\s,;"'<>]+"#,
        )
        .expect("valid auth_header regex"),
        bearer_basic: Regex::new(r#"(?i)(\b(?:Bearer|Basic)\s+)[^\s,;"'<>]+"#)
            .expect("valid bearer_basic regex"),
        cookie_header: Regex::new(
            r#"(?i)(\b(?:Set-Cookie|Cookie)\s*[:=]\s*)[^\s;,"'=<>]+=[^\s;,"'<>]+(?:\s*;\s*(?:[^\s;,"'=<>]+=[^\s;,"'<>]+|HttpOnly|Secure))*"#,
        )
        .expect("valid cookie_header regex"),
        long_secret_kv: Regex::new(
            r#"(?i)(\b(?:SESSDATA|bili_jct|DedeUserID|access_token|refresh_token|server_password|obs_ws_password|stream_key|api_key|ReportToken|password|secret|token)["']?\s*[:=]\s*)(?:"[^"\r\n]*"|'[^'\r\n]*'|[^\s;,&"'<>}\]]+)"#,
        )
        .expect("valid long_secret_kv regex"),
        // Strict word-boundary short keys so `luid_hex` and `uuid` are NEVER mangled.
        short_id_kv: Regex::new(r#"(?i)(\b(?:UID|CID|SEID|KID)\s*[:=]\s*)[^\s;,&"']+"#)
            .expect("valid short_id_kv regex"),
        // Matches CJK/space usernames and both single and JSON-escaped `\\` separators.
        windows_users_path: Regex::new(r#"(?i)([A-Za-z]:[/\\]{1,2}Users[/\\]{1,2})[^/\\"`\r\n]+"#)
            .expect("valid windows_users_path regex"),
    })
}

/// Redacts all sensitive credentials, tokens, webhooks, RTMP keys, JWTs, and
/// Windows `Users` usernames from arbitrary diagnostic text.
pub fn sanitize_diagnostic_text(input: &str, obs_ws_password: &str) -> String {
    let mut text = input.to_string();

    if !obs_ws_password.is_empty() {
        text = text.replace(obs_ws_password, "[REDACTED]");
        // Also catch JSON-escaped occurrences inside raw log lines (e.g., quotes/backslashes).
        if let Ok(json_escaped) = serde_json::to_string(obs_ws_password) {
            let trimmed = json_escaped
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(&json_escaped);
            if !trimmed.is_empty() && trimmed != obs_ws_password {
                text = text.replace(trimmed, "[REDACTED]");
            }
        }
    }

    let rx = redaction_regexes();
    text = rx
        .webhook_url
        .replace_all(&text, "[REDACTED_WEBHOOK_URL]")
        .into_owned();
    text = rx
        .url_creds
        .replace_all(&text, "${1}[REDACTED]@")
        .into_owned();
    text = rx
        .rtmp_url
        .replace_all(&text, "[REDACTED_RTMP_URL]")
        .into_owned();
    text = rx.jwt.replace_all(&text, "[REDACTED_JWT]").into_owned();
    text = rx
        .auth_header
        .replace_all(&text, "${1}[REDACTED]")
        .into_owned();
    text = rx
        .bearer_basic
        .replace_all(&text, "${1}[REDACTED]")
        .into_owned();
    text = rx
        .cookie_header
        .replace_all(&text, "${1}[REDACTED]")
        .into_owned();
    text = rx
        .long_secret_kv
        .replace_all(&text, "${1}[REDACTED]")
        .into_owned();
    text = rx
        .short_id_kv
        .replace_all(&text, "${1}[REDACTED]")
        .into_owned();
    text = rx
        .windows_users_path
        .replace_all(&text, "${1}<USER>")
        .into_owned();

    text
}

/// Recursively walks a `serde_json::Value` tree and sanitizes ONLY `Value::String`
/// leaf nodes so JSON syntax and escaping can never be broken.
pub fn sanitize_json_value(value: &mut Value, obs_ws_password: &str) {
    match value {
        Value::String(s) => {
            *s = sanitize_diagnostic_text(s, obs_ws_password);
        }
        Value::Array(items) => {
            for item in items {
                sanitize_json_value(item, obs_ws_password);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                sanitize_json_value(v, obs_ws_password);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Serializes `AppConfig` to a JSON tree, replaces non-empty `obs_ws_password`
/// with `"[REDACTED]"` first, then recursively sanitizes all string leaves.
pub fn sanitize_app_config(config: &AppConfig) -> Value {
    let mut value = serde_json::to_value(config).unwrap_or(Value::Null);
    if let Value::Object(ref mut map) = value {
        if let Some(Value::String(pw)) = map.get_mut("obs_ws_password") {
            if !pw.is_empty() {
                *pw = "[REDACTED]".to_string();
            }
        }
    }
    sanitize_json_value(&mut value, &config.obs_ws_password);
    value
}

// ---------------------------------------------------------------------------
// `agent.md` AI Troubleshooting Guide Renderer (~60–110 lines)
// ---------------------------------------------------------------------------

fn format_mm_ss(sec: f64) -> String {
    let total = if sec.is_finite() && sec > 0.0 {
        sec.round() as u64
    } else {
        0
    };
    let mins = total / 60;
    let rem = total % 60;
    format!("{mins:02}:{rem:02}")
}

fn gpu_preference_label(pref: ObsGpuPreference) -> &'static str {
    match pref {
        ObsGpuPreference::NotSet => "not_set",
        ObsGpuPreference::PowerSaving => "power_saving (1)",
        ObsGpuPreference::HighPerformance => "high_performance (2)",
        ObsGpuPreference::Unknown => "unknown",
    }
}

fn file_index_description(name: &str) -> &'static str {
    match name {
        "agent.md" => "本文件：面向 AI 排查的环境摘要、自动异常标记、会话指标与症状速查指引",
        "summary.json" => "结构化会话台账（anomalies、environment、obs_events、obs_stats_samples、recording_segments、demo_rough_cuts、edit_export_upload）",
        "config.sanitized.json" => "严格脱敏后的 AppConfig 运行配置快照（含 capture_mode、路径与更新源配置）",
        "app.log" => "当前会话内存 TracingRingBuffer 导出的全量脱敏运行日志",
        "prev.log" => "上次启动轮转留下的防崩溃历史日志（已脱敏）",
        "rough_cut_queue.json" => "缓存目录 _rough_cut_queue.json 脱敏快照（含失败原因与待重试队列）",
        _ if name.starts_with("obs-logs/") => "便携 OBS 最近运行日志（已脱敏，超 200 KB 时保留前 60 KB + 尾 140 KB）",
        _ => "诊断包附带文件（已脱敏）",
    }
}

/// Renders the concise AI-first `agent.md` guide covering all 6 Spec §5.4C
/// sections and passes the final output through `sanitize_diagnostic_text`.
pub fn render_agent_md(
    journal: &SessionJournal,
    anomalies: &[DiagnosticAnomaly],
    included_files: &[String],
    obs_ws_password: &str,
) -> String {
    let env = &journal.environment;
    let display_ver = if env.display_version.is_empty() {
        APP_DISPLAY_VERSION
    } else {
        env.display_version.as_str()
    };
    let semver = if env.semver.is_empty() {
        APP_SEMVER
    } else {
        env.semver.as_str()
    };
    let exported_at = Local::now().to_rfc3339();
    let session_started = if env.session_started_at.is_empty() {
        "unknown"
    } else {
        env.session_started_at.as_str()
    };

    let mut md = String::with_capacity(4096);

    let _ = writeln!(
        md,
        "# PUBGAutoRec Diagnostic Bundle (`{display_ver}` / `{semver}`)"
    );
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "> Read this file first. It summarizes host/GPU state, auto-detected anomalies, archive contents, and exact log keywords for root-cause analysis."
    );
    let _ = writeln!(md);

    // Section 1: Identity & Environment Summary
    let _ = writeln!(md, "## 1. 诊断包身份与环境摘要");
    let _ = writeln!(md);
    let _ = writeln!(md, "- **软件版本**: `{display_ver}` (`{semver}`)");
    let _ = writeln!(md, "- **导出时间**: `{exported_at}`");
    let _ = writeln!(md, "- **会话启动**: `{session_started}`");
    let _ = writeln!(
        md,
        "- **操作系统**: `{}`",
        if env.os_name.is_empty() {
            "unknown"
        } else {
            &env.os_name
        }
    );
    let _ = writeln!(
        md,
        "- **处理器 / 内存**: `{}` / `{} MB`",
        if env.cpu_brand.is_empty() {
            "unknown"
        } else {
            &env.cpu_brand
        },
        env.total_memory_mb
    );
    let _ = writeln!(
        md,
        "- **主屏分辨率**: `{}x{}`",
        env.display_width, env.display_height
    );
    let _ = writeln!(
        md,
        "- **缓存 / 素材目录**: cache=`{}` | clips=`{}`",
        env.resolved_cache_dir, env.resolved_clips_dir
    );
    let _ = writeln!(
        md,
        "- **导出 / 回放目录**: exports=`{}` | demos=`{}`",
        env.resolved_export_dir,
        env.resolved_demos_dir.as_deref().unwrap_or("<none>")
    );
    let _ = writeln!(md, "- **FFmpeg 路径**: `{}`", env.ffmpeg_bin);

    if let Some(ref gpu) = env.gpu_diagnostics {
        let gpu_list = if gpu.adapters.is_empty() {
            "none".to_string()
        } else {
            gpu.adapters
                .iter()
                .map(|a| {
                    format!(
                        "[{}] {} (0x{:04X}:0x{:04X}, {} MB, {})",
                        a.index,
                        a.name,
                        a.vendor_id,
                        a.device_id,
                        a.dedicated_vram_mb,
                        if a.is_discrete { "dGPU" } else { "iGPU" }
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        let _ = writeln!(md, "- **DXGI GPU 列表**: {gpu_list}");
        let _ = writeln!(
            md,
            "- **选定编码器**: `{}` (`{:?}`)",
            gpu.selected_encoder_id, gpu.selected_encoder
        );
        let _ = writeln!(
            md,
            "- **双显卡 / Optimus 状态**: hybrid_laptop=`{}` | managed_portable_obs=`{}` | obs_gpu_preference=`{}`",
            gpu.is_hybrid_laptop,
            gpu.is_managed_portable_obs,
            gpu_preference_label(gpu.obs_gpu_preference)
        );
        let _ = writeln!(
            md,
            "- **OBS 实际渲染卡**: d3d11_adapter=`{}` | obs_running_on_igpu=`{}` | nvenc_cuda_fallback=`{}`",
            gpu.obs_actual_d3d11_adapter.as_deref().unwrap_or("<unknown>"),
            gpu.obs_running_on_igpu,
            gpu.nvenc_cuda_fallback
        );
    } else {
        let _ = writeln!(md, "- **DXGI GPU / 编码器**: `<not probed>`");
    }

    if let Some(ref replay) = env.pubg_replay_check {
        let _ = writeln!(
            md,
            "- **PUBG 回放检查**: status=`{:?}` | ini=`{}` | msg=`{}`",
            replay.status, replay.ini_path, replay.message
        );
    } else {
        let _ = writeln!(md, "- **PUBG 回放检查**: `<not checked>`");
    }
    let _ = writeln!(md);

    // Section 2: Auto-Detected Anomalies
    let _ = writeln!(md, "## 2. 自动检测异常标记（优先排查）");
    let _ = writeln!(md);
    if anomalies.is_empty() {
        let _ = writeln!(md, "- 未检测到预设自动异常");
    } else {
        for anomaly in anomalies {
            let sev = anomaly.severity.to_ascii_uppercase();
            let _ = writeln!(md, "- **[{sev}] `{}`**: {}", anomaly.code, anomaly.message);
        }
    }
    let _ = writeln!(md);

    // Section 3: File Index
    let _ = writeln!(md, "## 3. 文件索引");
    let _ = writeln!(md);
    let _ = writeln!(md, "| 文件 | 用途说明 |");
    let _ = writeln!(md, "| :--- | :--- |");
    for name in included_files {
        let _ = writeln!(md, "| `{name}` | {} |", file_index_description(name));
    }
    let _ = writeln!(md);

    // Section 4: Session Metrics Summary
    let preview = journal.preview(included_files.iter().any(|f| f.starts_with("obs-logs/")));
    let failed_rough_cuts = journal
        .demo_rough_cuts
        .iter()
        .filter(|r| r.parse_error.is_some() || r.cache_action == "preserved_kills_zero_events")
        .count();
    let failed_exports = journal
        .edit_export_upload
        .iter()
        .filter(|r| r.category.eq_ignore_ascii_case("export") && !r.success)
        .count();
    let peak_fps = journal
        .obs_stats_samples
        .iter()
        .map(|s| s.stats.active_fps)
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    let last_sample = journal.obs_stats_samples.back();
    let last_fps = last_sample
        .map(|s| s.stats.active_fps)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let last_render_ms = last_sample
        .map(|s| s.stats.avg_frame_render_ms)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let max_render_lag = journal
        .recording_segments
        .iter()
        .map(|s| s.render_lag_pct)
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    let max_encode_lag = journal
        .recording_segments
        .iter()
        .map(|s| s.encode_lag_pct)
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);

    let _ = writeln!(md, "## 4. 本次会话统计");
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "- **录屏片段**: {} 段，累计时长 `{}`（{:.1}s）",
        preview.segment_count,
        format_mm_ss(preview.total_recorded_sec),
        preview.total_recorded_sec
    );
    let _ = writeln!(
        md,
        "- **自动粗剪**: 已处理 {} 局，生成 {} 个片段，失败/防误删保留 {} 局",
        preview.rough_cut_matches, preview.rough_cut_clips, failed_rough_cuts
    );
    let _ = writeln!(
        md,
        "- **剪辑 / 导出 / 上传**: 导出 {} 次（失败 {} 次），总操作台账 {} 条",
        preview.export_count,
        failed_exports,
        journal.edit_export_upload.len()
    );
    let _ = writeln!(
        md,
        "- **OBS 帧率采样**: 共 {} 次 | 峰值 FPS=`{peak_fps:.1}` | 末次 FPS=`{last_fps:.1}` | 末次帧渲染耗时=`{last_render_ms:.2} ms`",
        journal.obs_stats_samples.len()
    );
    let _ = writeln!(
        md,
        "- **单段最高丢帧率**: 渲染丢帧=`{max_render_lag:.2}%` | 编码丢帧=`{max_encode_lag:.2}%`（阈值 >= 1.00% 触发异常）"
    );
    let _ = writeln!(md);

    // Section 5: AI Symptom Triage Playbook
    let _ = writeln!(md, "## 5. 给 AI 的按症状速查指引");
    let _ = writeln!(md);
    let _ = writeln!(md, "### 5.1 黑屏 / 抓不到画面");
    let _ = writeln!(
        md,
        "- 检查 `config.sanitized.json` 的 `capture_mode`（`game` / `game_fullscreen` / `window_wgc` / `display`）与 `summary.json` 的 `obs_events`（场景集合名、动态 PUBG 窗口与主显示器 `monitor_id` 发现结果）。"
    );
    let _ = writeln!(
        md,
        "- 在 `obs-logs/*.txt` 搜索 `Loading up D3D11 on adapter`、`game_capture`、`window_capture`、`monitor_capture`、`error_acquiring` 与 `DUMMY`。"
    );
    let _ = writeln!(md, "### 5.2 掉帧 / 卡顿 / 性能开销过高");
    let _ = writeln!(
        md,
        "- 检查 `summary.json` 的 `environment.gpu_diagnostics`（`obs_running_on_igpu`、`nvenc_cuda_fallback`、`selected_encoder_id`）及 `recording_segments` 丢帧率与 `obs_stats_samples`。"
    );
    let _ = writeln!(
        md,
        "- 在 `obs-logs/*.txt` 搜索 `Loading up D3D11 on adapter`、`NV_ENC_ERR_UNSUPPORTED_DEVICE`、`falling back to non-texture encoder`、`obs_nvenc_h264_cuda` 与 `obs_x264`。"
    );
    let _ = writeln!(md, "### 5.3 打完未粗剪 / 0 片段");
    let _ = writeln!(
        md,
        "- 检查 `summary.json` 的 `environment.pubg_replay_check` 与 `demo_rough_cuts`（`identity_tier`、`summary_kills`、`kill_count`/`knockout_count`、`cache_action`、`parse_error`）以及 `rough_cut_queue.json`。"
    );
    let _ = writeln!(
        md,
        "- 在 `app.log` 搜索 `parse_demo_dir`、`preserved_kills_zero_events`、`DemoReadiness` 与 `PUBG.replayinfo`。"
    );
    let _ = writeln!(md, "### 5.4 导出或上传失败");
    let _ = writeln!(
        md,
        "- 检查 `summary.json` 的 `edit_export_upload`（动作类型、失败标志、回退警告/错误说明）。"
    );
    let _ = writeln!(
        md,
        "- 对照 `app.log` 与 `prev.log`（如前次崩溃）中的 `ffmpeg` 退出码或插件结果码定位具体失败阶段。"
    );
    let _ = writeln!(md);

    // Section 6: Redaction Confirmation
    let _ = writeln!(md, "## 6. 隐私脱敏确认");
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "- 全部文本与 JSON 字符串叶子节点均已自动脱敏：`obs_ws_password`、HTTP `Authorization`/`Bearer`/`Cookie`、B 站/115/WebDAV 凭证与词边界短键（`UID`/`CID`/`SEID`/`KID`）、RTMP 推流地址、URL 内嵌账密、飞书/Discord/钉钉/企微 Webhook URL、JWT 及 Windows `C:\\Users\\<USER>\\` 用户名均已抹除。"
    );
    let _ = writeln!(
        md,
        "- 本导出器严格遵守只读隐私边界：绝不读取 `<plugins_dir>/*/data/secrets/`、`%TEMP%/pubgautorec-secrets-*`、任何 `.mp4` 音视频文件或 PUBG `.demo` 二进制回放。"
    );

    sanitize_diagnostic_text(&md, obs_ws_password)
}

// ---------------------------------------------------------------------------
// Portable OBS Log Helpers & Timestamped Diagnostic ZIP Exporter
// ---------------------------------------------------------------------------

fn portable_obs_logs_dir(app_root: &Path) -> PathBuf {
    app_root
        .join("obs-portable")
        .join("config")
        .join("obs-studio")
        .join("logs")
}

fn is_txt_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
}

fn list_latest_portable_obs_logs(app_root: &Path, limit: usize) -> Vec<PathBuf> {
    let dir = portable_obs_logs_dir(app_root);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };

    let mut files: Vec<(u128, String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| is_txt_file(path))
        .map(|path| {
            let mtime_ms = fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (mtime_ms, name, path)
        })
        .collect();

    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    files.into_iter().take(limit).map(|(_, _, p)| p).collect()
}

/// Returns `true` when at least one portable OBS `.txt` log file exists under
/// `<app_root>/obs-portable/config/obs-studio/logs/`.
pub fn has_portable_obs_logs(app_root: &Path) -> bool {
    !list_latest_portable_obs_logs(app_root, 1).is_empty()
}

/// Returns the default local-time diagnostic ZIP filename:
/// `PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip`.
pub fn default_diagnostic_zip_name() -> String {
    format!(
        "PUBGAutoRec-diag-{}.zip",
        Local::now().format("%Y%m%d-%H%M%S")
    )
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, min_bytes: usize) -> usize {
    if min_bytes >= s.len() {
        return s.len();
    }
    let mut idx = min_bytes;
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Sanitizes an OBS log file and caps oversized logs (> 200 KB) to the first
/// 60 KB + truncation marker + last 140 KB on UTF-8 char boundaries.
fn sanitize_and_cap_obs_log(raw: &str, obs_ws_password: &str) -> String {
    if raw.len() <= OBS_LOG_MAX_BYTES {
        let cleaned = sanitize_diagnostic_text(raw, obs_ws_password);
        if cleaned.len() <= OBS_LOG_MAX_BYTES {
            return cleaned;
        }
        return cap_sanitized_obs_log(&cleaned);
    }

    // Sanitize bounded head/tail windows (with 2 KB overlap margin so secrets
    // straddling the 60 KB / 140 KB cut are never partially leaked).
    let margin = 2048usize;
    let raw_head_end = floor_char_boundary(raw, OBS_LOG_HEAD_BYTES.saturating_add(margin));
    let raw_tail_start = ceil_char_boundary(
        raw,
        raw.len()
            .saturating_sub(OBS_LOG_TAIL_BYTES.saturating_add(margin)),
    );

    let head_sanitized = sanitize_diagnostic_text(&raw[..raw_head_end], obs_ws_password);
    let tail_sanitized = sanitize_diagnostic_text(&raw[raw_tail_start..], obs_ws_password);

    let head_cut = floor_char_boundary(&head_sanitized, OBS_LOG_HEAD_BYTES);
    let tail_start = ceil_char_boundary(
        &tail_sanitized,
        tail_sanitized.len().saturating_sub(OBS_LOG_TAIL_BYTES),
    );
    let omitted = raw
        .len()
        .saturating_sub(head_cut + (tail_sanitized.len() - tail_start));
    let marker = format!(
        "\n\n[... PUBGAutoRec truncated ~{omitted} middle bytes of OBS log (kept first 60 KB + last 140 KB) ...]\n\n"
    );

    let mut out =
        String::with_capacity(head_cut + marker.len() + (tail_sanitized.len() - tail_start));
    out.push_str(&head_sanitized[..head_cut]);
    out.push_str(&marker);
    out.push_str(&tail_sanitized[tail_start..]);
    out
}

fn cap_sanitized_obs_log(cleaned: &str) -> String {
    let head_cut = floor_char_boundary(cleaned, OBS_LOG_HEAD_BYTES);
    let tail_start = ceil_char_boundary(cleaned, cleaned.len().saturating_sub(OBS_LOG_TAIL_BYTES));
    if head_cut >= tail_start {
        return cleaned.to_string();
    }
    let omitted = tail_start.saturating_sub(head_cut);
    let marker = format!(
        "\n\n[... PUBGAutoRec truncated {omitted} middle bytes of OBS log (kept first 60 KB + last 140 KB) ...]\n\n"
    );
    let mut out = String::with_capacity(head_cut + marker.len() + (cleaned.len() - tail_start));
    out.push_str(&cleaned[..head_cut]);
    out.push_str(&marker);
    out.push_str(&cleaned[tail_start..]);
    out
}

#[derive(Serialize)]
struct SummaryJsonEnvelope<'a> {
    anomalies: &'a [DiagnosticAnomaly],
    #[serde(flatten)]
    journal: &'a SessionJournal,
}

fn zip_file_options() -> SimpleFileOptions {
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let now = Local::now();
    if let Ok(year) = u16::try_from(now.year()) {
        if let Ok(dt) = ZipDateTime::from_date_and_time(
            year,
            now.month() as u8,
            now.day() as u8,
            now.hour() as u8,
            now.minute() as u8,
            now.second().min(59) as u8,
        ) {
            return opts.last_modified_time(dt);
        }
    }
    opts
}

fn write_zip_entry(
    writer: &mut ZipWriter<File>,
    name: &str,
    content: &[u8],
    options: SimpleFileOptions,
) -> Result<(), AppError> {
    writer
        .start_file(name, options)
        .map_err(|e| AppError::Other(format!("ZIP start_file '{name}' failed: {e}")))?;
    writer.write_all(content)?;
    Ok(())
}

/// Packages a strictly redacted, atomic Deflate Diagnostic ZIP archive
/// (`PUBGAutoRec-diag-YYYYMMDD-HHMMSS.zip` by default) containing `agent.md`,
/// `summary.json`, `config.sanitized.json`, `app.log`, and optional `prev.log`,
/// `rough_cut_queue.json`, and `obs-logs/*.txt`.
pub fn export_diagnostic_zip_archive(
    params: DiagnosticExportParams<'_>,
) -> Result<DiagnosticExportResult, AppError> {
    let obs_pw = params.config.obs_ws_password.as_str();
    let anomalies = detect_diagnostic_anomalies(params.journal);

    // 1. Prepare `summary.json` via JSON-leaf-safe recursive redaction.
    let mut summary_val = serde_json::to_value(SummaryJsonEnvelope {
        anomalies: &anomalies,
        journal: params.journal,
    })?;
    sanitize_json_value(&mut summary_val, obs_pw);
    let summary_json = serde_json::to_string_pretty(&summary_val)?;

    // 2. Prepare `config.sanitized.json`.
    let config_val = sanitize_app_config(params.config);
    let config_json = serde_json::to_string_pretty(&config_val)?;

    // 3. Prepare `app.log` from in-memory TracingRingBuffer (zero file lock contention).
    let app_log = sanitize_diagnostic_text(&params.ring_buffer.snapshot_text(), obs_pw);

    // 4. Optional `prev.log` from `<logs_dir>/prev.log`.
    let prev_log_path = params.logs_dir.join(PREV_LOG_FILE_NAME);
    let prev_log = if prev_log_path.is_file() {
        fs::read(&prev_log_path).ok().map(|bytes| {
            let raw = String::from_utf8_lossy(&bytes);
            sanitize_diagnostic_text(&raw, obs_pw)
        })
    } else {
        None
    };

    // 5. Optional `rough_cut_queue.json` from `<cache_dir>/_rough_cut_queue.json`.
    let queue_path = params.cache_dir.join(ROUGH_CUT_QUEUE_FILE);
    let rough_cut_queue_json = if queue_path.is_file() {
        fs::read(&queue_path).ok().and_then(|bytes| {
            let raw = String::from_utf8_lossy(&bytes);
            let sanitized_val = match serde_json::from_str::<Value>(&raw) {
                Ok(mut val) => {
                    sanitize_json_value(&mut val, obs_pw);
                    val
                }
                Err(err) => serde_json::json!({
                    "parse_error": err.to_string(),
                    "raw_sanitized": sanitize_diagnostic_text(&raw, obs_pw),
                }),
            };
            serde_json::to_string_pretty(&sanitized_val).ok()
        })
    } else {
        None
    };

    // 6. Optional `obs-logs/*.txt` (latest 1–2 files from portable OBS logs dir).
    let mut obs_log_entries: Vec<(String, String)> = Vec::new();
    if params.include_obs_logs {
        for path in list_latest_portable_obs_logs(params.app_root, MAX_PORTABLE_OBS_LOGS) {
            if let Ok(bytes) = fs::read(&path) {
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "obs.txt".to_string());
                let safe_name = file_name.replace(['/', '\\'], "_");
                let entry_name = format!("obs-logs/{safe_name}");
                let raw = String::from_utf8_lossy(&bytes);
                let sanitized = sanitize_and_cap_obs_log(&raw, obs_pw);
                obs_log_entries.push((entry_name, sanitized));
            }
        }
    }

    // Build exact `included_files` list before rendering `agent.md`.
    let mut included_files = vec![
        "agent.md".to_string(),
        "summary.json".to_string(),
        "config.sanitized.json".to_string(),
        "app.log".to_string(),
    ];
    if prev_log.is_some() {
        included_files.push("prev.log".to_string());
    }
    if rough_cut_queue_json.is_some() {
        included_files.push("rough_cut_queue.json".to_string());
    }
    for (entry_name, _) in &obs_log_entries {
        included_files.push(entry_name.clone());
    }

    let agent_md = render_agent_md(params.journal, &anomalies, &included_files, obs_pw);

    // Resolve output path and prepare atomic `<target>.tmp`.
    let final_path = match params.target_path {
        Some(path) => path.to_path_buf(),
        None => params.logs_dir.join(default_diagnostic_zip_name()),
    };
    if let Some(parent) = final_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut tmp_os = final_path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp_path = PathBuf::from(tmp_os);

    let write_result = (|| -> Result<(), AppError> {
        let tmp_file = File::create(&tmp_path)?;
        let mut zip_writer = ZipWriter::new(tmp_file);
        let opts = zip_file_options();

        write_zip_entry(&mut zip_writer, "agent.md", agent_md.as_bytes(), opts)?;
        write_zip_entry(
            &mut zip_writer,
            "summary.json",
            summary_json.as_bytes(),
            opts,
        )?;
        write_zip_entry(
            &mut zip_writer,
            "config.sanitized.json",
            config_json.as_bytes(),
            opts,
        )?;
        write_zip_entry(&mut zip_writer, "app.log", app_log.as_bytes(), opts)?;

        if let Some(ref content) = prev_log {
            write_zip_entry(&mut zip_writer, "prev.log", content.as_bytes(), opts)?;
        }
        if let Some(ref content) = rough_cut_queue_json {
            write_zip_entry(
                &mut zip_writer,
                "rough_cut_queue.json",
                content.as_bytes(),
                opts,
            )?;
        }
        for (entry_name, content) in &obs_log_entries {
            write_zip_entry(&mut zip_writer, entry_name, content.as_bytes(), opts)?;
        }

        let mut inner_file = zip_writer
            .finish()
            .map_err(|e| AppError::Other(format!("ZIP finish failed: {e}")))?;
        inner_file.flush()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(first_err) = fs::rename(&tmp_path, &final_path) {
        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
            if let Err(second_err) = fs::rename(&tmp_path, &final_path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(AppError::Io(second_err));
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::Io(first_err));
        }
    }

    let size_bytes = fs::metadata(&final_path)?.len();
    Ok(DiagnosticExportResult {
        zip_path: final_path.to_string_lossy().into_owned(),
        size_bytes,
        included_files,
        anomaly_count: anomalies.len(),
    })
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::thread;
    use std::time::Duration;

    struct FailingStdoutSink;

    impl Write for FailingStdoutSink {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "no console attached in Windows GUI subsystem",
            ))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "no console attached in Windows GUI subsystem",
            ))
        }
    }

    #[test]
    fn redacts_all_secret_classes_cjk_space_users_and_preserves_luid_hex_uuid_and_valid_json() {
        let raw = concat!(
            "ws_pass=MySuperSecret99! Authorization: Bearer tok_abc123 ",
            "Cookie: SESSDATA=sess_val; bili_jct=csrf1; DedeUserID=9988; UID=u1; CID=c1; SEID=s1; KID=k1 ",
            "rtmps://live.example.com/app/stream_secret_123 https://open.feishu.cn/open-apis/bot/v2/hook/1111-2222-3333 ",
            "https://discord.com/api/webhooks/123456/disc_secret_tok ",
            "https://oapi.dingtalk.com/robot/send?access_token=ding_secret_99 ",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wecom_secret_77 ",
            "https://user:pass123@mirror.example.com/proxy/ eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.sig_abc123 ",
            r#"p1=C:\Users\张三\AppData p2=C:\Users\John Doe\Desktop luid_hex=00000000:00010a2b uuid=7b2e1b30-4f10-4c9a-9a11-000000000001"#
        );
        let cleaned = sanitize_diagnostic_text(raw, "MySuperSecret99!");
        for secret in [
            "MySuperSecret99!",
            "tok_abc123",
            "sess_val",
            "csrf1",
            "9988",
            "UID=u1",
            "CID=c1",
            "SEID=s1",
            "KID=k1",
            "stream_secret_123",
            "1111-2222-3333",
            "disc_secret_tok",
            "ding_secret_99",
            "wecom_secret_77",
            "user:pass123@",
            "eyJhbGciOiJIUzI1NiJ9",
            "张三",
            "John Doe",
        ] {
            assert!(!cleaned.contains(secret), "leaked '{secret}' in: {cleaned}");
        }
        assert!(cleaned.contains(r"C:\Users\<USER>\AppData"));
        assert!(cleaned.contains(r"C:\Users\<USER>\Desktop"));
        assert!(cleaned.contains("luid_hex=00000000:00010a2b"));
        assert!(cleaned.contains("uuid=7b2e1b30-4f10-4c9a-9a11-000000000001"));

        // Standalone short keys outside Cookie headers must also redact without touching luid_hex/uuid.
        let standalone = "UID=u_only CID=c_only SEID=s_only KID=k_only luid_hex=ab:cd uuid=1234";
        let cleaned_standalone = sanitize_diagnostic_text(standalone, "");
        for secret in ["UID=u_only", "CID=c_only", "SEID=s_only", "KID=k_only"] {
            assert!(
                !cleaned_standalone.contains(secret),
                "leaked standalone '{secret}' in: {cleaned_standalone}"
            );
        }
        assert!(cleaned_standalone.contains("luid_hex=ab:cd"));
        assert!(cleaned_standalone.contains("uuid=1234"));

        // Recursive JSON leaf redaction preserves valid JSON + scrubs quotes, custom_mirror_url & escaped \\Users\\
        let mut cfg = AppConfig {
            obs_ws_password: "pw\"quoted\\x".into(),
            pubg_demos_dir: Some(r"C:\Users\张三\AppData\Local\TslGame\Saved\Demos".into()),
            ..Default::default()
        };
        cfg.updater.custom_mirror_url = "https://alice:s3cret@mirror.cn/".into();
        let serialized = serde_json::to_string_pretty(&sanitize_app_config(&cfg)).unwrap();
        let reparsed: Value = serde_json::from_str(&serialized).expect("valid JSON");
        assert_eq!(reparsed["obs_ws_password"], "[REDACTED]");
        assert!(!serialized.contains("张三"));
        assert!(!serialized.contains("alice:s3cret"));
        assert!(!serialized.contains("pw\\\"quoted"));
        assert!(reparsed["pubg_demos_dir"]
            .as_str()
            .unwrap()
            .contains("<USER>"));
    }

    #[test]
    fn fault_tolerant_logger_survives_broken_stdout_and_5mb_cap_preserves_prev_log() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("latest.log"), "PREVIOUS_CRASH_LINE\n").unwrap();

        let file = Arc::new(RollingCrashLogFile::init_at(&logs));
        assert_eq!(
            fs::read_to_string(logs.join("prev.log")).unwrap(),
            "PREVIOUS_CRASH_LINE\n"
        );

        let ring = Arc::new(TracingRingBuffer::new());
        let mut writer = FaultTolerantLogWriter::new(
            Arc::clone(&ring),
            Arc::clone(&file),
            Some(Box::new(FailingStdoutSink)),
        );
        Write::write_all(&mut writer, b"2026-12-29 INFO startup ok\n").unwrap();
        assert!(ring.snapshot_text().contains("startup ok"));
        assert!(fs::read_to_string(logs.join("latest.log"))
            .unwrap()
            .contains("startup ok"));

        // Writing > 5 MB sets file.is_capped(), stops disk growth, and NEVER overwrites prev.log
        let chunk = format!("{}\n", "A".repeat(4095));
        for _ in 0..1400 {
            file.write_bytes(chunk.as_bytes());
        }
        assert!(file.is_capped());
        assert!(
            fs::metadata(logs.join("latest.log")).unwrap().len()
                <= (LATEST_LOG_MAX_BYTES as u64) + 512
        );
        assert_eq!(
            fs::read_to_string(logs.join("prev.log")).unwrap(),
            "PREVIOUS_CRASH_LINE\n"
        );

        // Ring buffer continues capturing even after latest.log is capped
        Write::write_all(&mut writer, b"2026-12-29 INFO post-cap line\n").unwrap();
        assert!(ring.snapshot_text().contains("post-cap line"));

        // Unwritable path (file blocking directory creation) degrades silently to no-op
        let blocked_path = tmp.path().join("blocked_as_file");
        fs::write(&blocked_path, b"not a directory").unwrap();
        let noop_file = RollingCrashLogFile::init_at(&blocked_path);
        noop_file.write_bytes(b"should degrade silently without panic\n");
        assert!(!noop_file.is_capped());
    }

    #[test]
    fn exports_redacted_diagnostic_zip_with_agent_md_anomalies_and_200kb_capped_obs_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path();
        let cache_dir = app_root.join("cache");
        let logs_dir = app_root.join("logs");
        let obs_logs_dir = app_root
            .join("obs-portable")
            .join("config")
            .join("obs-studio")
            .join("logs");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&logs_dir).unwrap();
        fs::create_dir_all(&obs_logs_dir).unwrap();

        fs::write(
            logs_dir.join("prev.log"),
            "2026-12-28 ERROR crash at C:\\Users\\张三\\AppData\\Local\\Temp password=secret_pw_42\n",
        )
        .unwrap();

        let queue_json = serde_json::json!({
            "jobs": [{
                "job_id": "job-1",
                "cache_path": r"C:\Users\John Doe\Videos\cache.mp4",
                "message": "failed with secret_pw_42"
            }]
        });
        fs::write(
            cache_dir.join(ROUGH_CUT_QUEUE_FILE),
            serde_json::to_string_pretty(&queue_json).unwrap(),
        )
        .unwrap();

        // Construct a ~260 KB OBS log with HEAD_MARKER, CJK multi-byte padding across boundaries,
        // leaked username/password, and TAIL_MARKER.
        let mut big_obs_log = String::with_capacity(270 * 1024);
        big_obs_log
            .push_str("HEAD_MARKER Loading up D3D11 on adapter AMD Radeon(TM) 780M Graphics (0)\n");
        big_obs_log.push_str(r"Path: C:\Users\张三\AppData\Roaming\obs-studio secret_pw_42");
        big_obs_log.push('\n');
        let pad_line = "中文日志填充_OBS_LINE_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ\n";
        while big_obs_log.len() < 260 * 1024 {
            big_obs_log.push_str(pad_line);
        }
        big_obs_log
            .push_str("NV_ENC_ERR_UNSUPPORTED_DEVICE C:\\Users\\John Doe\\Desktop TAIL_MARKER\n");
        let obs_log_file = obs_logs_dir.join("2026-12-29 12-00-00.txt");
        fs::write(&obs_log_file, &big_obs_log).unwrap();

        let cfg = AppConfig {
            obs_ws_password: "secret_pw_42".into(),
            pubg_demos_dir: Some(r"C:\Users\张三\AppData\Local\TslGame\Saved\Demos".into()),
            ..Default::default()
        };

        let mut journal = SessionJournal::default();
        journal.environment.populate_host_environment();
        journal.environment.resolved_cache_dir = r"C:\Users\John Doe\PUBGAutoRec\cache".into();
        journal.environment.gpu_diagnostics = Some(GpuDiagnostics {
            is_hybrid_laptop: true,
            selected_encoder: ObsEncoder::ObsX264,
            selected_encoder_id: "obs_x264".into(),
            obs_actual_d3d11_adapter: Some("AMD Radeon(TM) 780M Graphics".into()),
            nvenc_cuda_fallback: true,
            obs_running_on_igpu: true,
            is_managed_portable_obs: true,
            ..Default::default()
        });
        journal.record_demo_rough_cut(DemoRoughCutRecord {
            demo_dir_name: "match.bro.test".into(),
            summary_kills: Some(8),
            cache_action: "preserved_kills_zero_events".into(),
            output_dir: Some(r"C:\Users\张三\Videos\clips".into()),
            ..Default::default()
        });

        let ring = TracingRingBuffer::new();
        ring.push_line(
            r#"2026-12-29 INFO connected obs_ws_password=secret_pw_42 user=C:\Users\John Doe\Docs"#,
        );

        let target_zip = logs_dir.join("PUBGAutoRec-diag-test.zip");
        let params = DiagnosticExportParams {
            app_root,
            cache_dir: &cache_dir,
            logs_dir: &logs_dir,
            target_path: Some(&target_zip),
            include_obs_logs: true,
            config: &cfg,
            journal: &journal,
            ring_buffer: &ring,
        };

        let res = export_diagnostic_zip_archive(params).unwrap();
        assert!(Path::new(&res.zip_path).is_file());
        assert!(
            res.anomaly_count >= 4,
            "expected >= 4 anomalies, got {}",
            res.anomaly_count
        );
        assert!(res.size_bytes > 0);
        assert!(!PathBuf::from(format!("{}.tmp", target_zip.display())).exists());

        let mut archive = zip::ZipArchive::new(File::open(&res.zip_path).unwrap()).unwrap();
        for name in [
            "agent.md",
            "summary.json",
            "config.sanitized.json",
            "app.log",
            "prev.log",
            "rough_cut_queue.json",
            "obs-logs/2026-12-29 12-00-00.txt",
        ] {
            let mut s = String::new();
            archive
                .by_name(name)
                .unwrap_or_else(|e| panic!("missing zip entry '{name}': {e}"))
                .read_to_string(&mut s)
                .unwrap();
            assert!(!s.contains("张三"), "leaked 张三 in {name}");
            assert!(!s.contains("John Doe"), "leaked John Doe in {name}");
            assert!(!s.contains("secret_pw_42"), "leaked secret_pw_42 in {name}");
            if name.ends_with(".json") {
                serde_json::from_str::<Value>(&s)
                    .unwrap_or_else(|e| panic!("invalid JSON in {name}: {e}"));
            }
            if name == "agent.md" {
                let line_count = s.lines().count();
                assert!(
                    (55..=115).contains(&line_count),
                    "agent.md should be ~60-110 lines, got {line_count}"
                );
                assert!(s.contains("OBS_RUNNING_ON_IGPU"));
                assert!(s.contains("NVENC_CUDA_FALLBACK"));
                assert!(s.contains("SOFTWARE_X264_FALLBACK"));
                assert!(s.contains("DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED"));
                assert!(s.contains("Loading up D3D11 on adapter"));
                assert!(s.contains("NV_ENC_ERR_UNSUPPORTED_DEVICE"));
            }
            if name.starts_with("obs-logs/") {
                assert!(
                    s.len() <= OBS_LOG_MAX_BYTES + 1024,
                    "obs log too large: {}",
                    s.len()
                );
                assert!(s.contains("HEAD_MARKER"));
                assert!(s.contains("TAIL_MARKER"));
            }
        }
    }

    #[test]
    fn detects_all_seven_anomalies_enforces_ledger_caps_and_keeps_latest_two_obs_logs() {
        let mut journal = SessionJournal::default();
        journal.environment.gpu_diagnostics = Some(GpuDiagnostics {
            selected_encoder: ObsEncoder::ObsX264,
            selected_encoder_id: "obs_x264".into(),
            obs_running_on_igpu: true,
            nvenc_cuda_fallback: true,
            ..Default::default()
        });
        journal.environment.pubg_replay_check = Some(PubgReplayCheckResult {
            status: PubgReplayCheckStatus::DisabledWhileRunning,
            ini_path: r"C:\Users\Test\GameUserSettings.ini".into(),
            was_readonly_restored: false,
            message: "disabled".into(),
        });
        journal.record_obs_event(ObsLifecycleEvent {
            timestamp_ms: 1000,
            kind: "ws_disconnected".into(),
            detail: "unexpected close".into(),
        });
        journal.record_segment(RecordingSegmentRecord {
            segment_id: "seg-1".into(),
            wall_duration_sec: 120.0,
            render_lag_pct: 1.5,
            encode_lag_pct: 0.2,
            ..Default::default()
        });
        assert!(journal.update_segment_by_id("seg-1", |seg| {
            seg.disposition = "preserved_error".into();
        }));
        assert_eq!(journal.recording_segments[0].disposition, "preserved_error");

        journal.record_demo_rough_cut(DemoRoughCutRecord {
            cache_action: "preserved_kills_zero_events".into(),
            generated_clips: 0,
            ..Default::default()
        });
        journal.record_edit_export_upload(EditExportUploadRecord {
            timestamp_ms: 2000,
            category: "export".into(),
            action: "start".into(),
            target: "montage.mp4".into(),
            details: "3 clips".into(),
            success: true,
            note: None,
        });
        journal.record_edit_export_upload(EditExportUploadRecord {
            timestamp_ms: 3000,
            category: "export".into(),
            action: "finish".into(),
            target: "montage.mp4".into(),
            details: "done".into(),
            success: true,
            note: None,
        });

        let preview = journal.preview(false);
        assert_eq!(preview.segment_count, 1);
        assert_eq!(preview.export_count, 1);
        assert_eq!(preview.anomaly_count, 7);
        let codes: Vec<&str> = preview.anomalies.iter().map(|a| a.code.as_str()).collect();
        for expected in [
            "OBS_RUNNING_ON_IGPU",
            "NVENC_CUDA_FALLBACK",
            "SOFTWARE_X264_FALLBACK",
            "HIGH_RENDER_OR_ENCODE_LAG",
            "DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED",
            "PUBG_REPLAY_DISABLED",
            "OBS_DISCONNECTED_DURING_SESSION",
        ] {
            assert!(codes.contains(&expected), "missing anomaly {expected}");
        }

        // Verify ledger cap at JOURNAL_LEDGER_CAP (500)
        for i in 0..(JOURNAL_LEDGER_CAP + 25) {
            journal.record_obs_event(ObsLifecycleEvent {
                timestamp_ms: i as i64,
                kind: "connected".into(),
                detail: format!("ev-{i}"),
            });
        }
        assert_eq!(journal.obs_events.len(), JOURNAL_LEDGER_CAP);

        // Verify latest-2 OBS log selection and `has_portable_obs_logs`
        let tmp = tempfile::tempdir().unwrap();
        assert!(!has_portable_obs_logs(tmp.path()));
        let obs_logs = tmp
            .path()
            .join("obs-portable")
            .join("config")
            .join("obs-studio")
            .join("logs");
        fs::create_dir_all(&obs_logs).unwrap();
        fs::write(obs_logs.join("2026-12-27 10-00-00.txt"), "oldest").unwrap();
        thread::sleep(Duration::from_millis(15));
        fs::write(obs_logs.join("2026-12-28 10-00-00.txt"), "middle").unwrap();
        thread::sleep(Duration::from_millis(15));
        fs::write(obs_logs.join("2026-12-29 10-00-00.txt"), "newest").unwrap();
        assert!(has_portable_obs_logs(tmp.path()));

        let latest = list_latest_portable_obs_logs(tmp.path(), MAX_PORTABLE_OBS_LOGS);
        assert_eq!(latest.len(), 2);
        assert_eq!(
            latest[0].file_name().unwrap().to_str().unwrap(),
            "2026-12-29 10-00-00.txt"
        );
        assert_eq!(
            latest[1].file_name().unwrap().to_str().unwrap(),
            "2026-12-28 10-00-00.txt"
        );
    }
}
