use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use chrono::Utc;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::config::{AppConfig, ResolvedPaths};
use crate::diagnostics::{
    DemoRoughCutRecord, ObsStatsSample, RecordingSegmentRecord, SessionJournal,
};
use crate::ffmpeg::{audio_track_labels_for_count, probe_media_streams, run_rough_cut, MediaInfo};
use crate::library::{write_match_manifest, MatchClip, MatchManifest};
use crate::obs_controller::{
    compute_segment_lag_delta, ObsClient, ObsConnectionState, ObsEncoder, ObsStats,
};
use crate::planner::{build_rough_cut_plan, partition_manual_marks, PlanInput, PlanOutput};
use crate::pubg_demo::{
    check_demo_readiness, format_match_folder_name, parse_demo_dir, DemoReadiness, EventType,
};
use crate::pubg_settings::{
    check_and_fix_pubg_replay_on_startup, inspect_pubg_replay_setting,
    resolve_default_pubg_settings_path, PubgReplayCheckResult, PubgReplayCheckStatus,
};
use crate::rough_cut_queue::{RoughCutJobRecord, RoughCutPhase, RoughCutQueueStore};
use crate::AppError;

/// Grace period after PUBG exits to keep the final OBS cache file parked so a
/// late-flushing `Demos` directory can still be paired for BR rough-cutting.
pub const TAIL_DEMO_GRACE_MS: i64 = 15_000;

/// Maximum number of 250ms polls (10s total) to wait for OBS to finish flushing
/// the MP4 `moov` atom after `StopRecord` returns.
pub const MEDIA_READY_MAX_POLLS: usize = 40;

/// Periodic OBS `GetStats` sampling interval while a recording segment is active (30s).
pub const STATS_SAMPLE_INTERVAL_MS: i64 = 30_000;

const MEDIA_READY_POLL_MS: u64 = 250;
const POST_EXIT_REPLAY_RECHECK_DELAY_MS: i64 = 2_000;
const NO_DEMO_WARN_MS: i64 = 15 * 60 * 1000;
const MAX_DEMO_READINESS_RETRIES: u32 = 10;
const PUBG_PROCESS_NAME: &str = "TslGame.exe";

/// Events broadcast by [`RecorderCoordinator`] to UI / Tauri listeners.
#[derive(Debug, Clone)]
pub enum RecorderEvent {
    ObsStateChanged(ObsConnectionState),
    PubgStatusChanged(bool),
    MatchProcessed(MatchManifest),
    RoughCutJobUpdated(RoughCutJobRecord),
    PubgReplayCheckAlert(PubgReplayCheckResult),
    ManualMarkAdded { timestamp_ms: i64 },
    Warning(String),
    Error(String),
}

/// Platform and FFmpeg abstraction injected into [`RecorderCoordinator`]
/// so the state machine can be driven deterministically in unit tests.
#[async_trait::async_trait]
pub trait SystemEnv: Send + Sync {
    fn now_utc_ms(&self) -> i64;
    fn is_pubg_running(&self) -> bool;

    async fn probe_media(&self, path: &Path) -> Result<(f64, bool), AppError> {
        let info = self.probe_media_streams(path).await?;
        Ok((info.duration_sec, info.audio_stream_count > 0))
    }

    async fn probe_media_streams(&self, path: &Path) -> Result<MediaInfo, AppError>;

    async fn rough_cut(
        &self,
        input: &Path,
        start: f64,
        end: f64,
        output: &Path,
    ) -> Result<(), AppError>;

    async fn sleep_ms(&self, ms: u64);

    fn file_size(&self, path: &Path) -> Option<u64>;

    fn pubg_settings_ini_path(&self) -> Option<PathBuf>;
}

/// Production [`SystemEnv`] backed by `sysinfo`, `chrono`, and bundled `ffmpeg`.
pub struct RealSystemEnv {
    ffmpeg_bin: PathBuf,
    demos_dir: StdMutex<Option<PathBuf>>,
}

impl RealSystemEnv {
    pub fn new(ffmpeg_bin: PathBuf, demos_dir: Option<PathBuf>) -> Self {
        Self {
            ffmpeg_bin,
            demos_dir: StdMutex::new(demos_dir),
        }
    }

    /// Updates the resolved `demos_dir` used when deriving PUBG's `GameUserSettings.ini` path.
    pub fn set_demos_dir(&self, demos_dir: Option<PathBuf>) {
        if let Ok(mut guard) = self.demos_dir.lock() {
            *guard = demos_dir;
        }
    }
}

#[async_trait::async_trait]
impl SystemEnv for RealSystemEnv {
    fn now_utc_ms(&self) -> i64 {
        Utc::now().timestamp_millis()
    }

    fn is_pubg_running(&self) -> bool {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.processes().values().any(|proc_| {
            proc_
                .name()
                .to_string_lossy()
                .eq_ignore_ascii_case(PUBG_PROCESS_NAME)
        })
    }

    async fn probe_media_streams(&self, path: &Path) -> Result<MediaInfo, AppError> {
        let ffmpeg_bin = self.ffmpeg_bin.clone();
        let media_path = path.to_path_buf();
        tokio::task::spawn_blocking(move || probe_media_streams(&ffmpeg_bin, &media_path))
            .await
            .map_err(|e| AppError::Other(format!("probe_media_streams worker failed: {e}")))?
    }

    async fn rough_cut(
        &self,
        input: &Path,
        start: f64,
        end: f64,
        output: &Path,
    ) -> Result<(), AppError> {
        run_rough_cut(&self.ffmpeg_bin, input, start, end, output).await
    }

    async fn sleep_ms(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        fs::metadata(path).ok().map(|m| m.len())
    }

    fn pubg_settings_ini_path(&self) -> Option<PathBuf> {
        let demos_dir = self.demos_dir.lock().ok().and_then(|g| g.clone());
        resolve_default_pubg_settings_path(demos_dir.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BatchOutcome {
    /// Zero planned clips and zero out-of-range events; no directory created.
    NoEvents,
    /// All planned clips cut, verified non-empty, `events.json` written and verified,
    /// zero out-of-range events. Safe to delete cache if configured.
    VerifiedCreated {
        output_dir: String,
        generated_clips: usize,
    },
    /// Any error, 0-byte/missing clip, manifest write failure, or out-of-range event occurred.
    /// Cache file MUST NOT be deleted.
    PreserveCacheError(String),
}

struct BatchMetadata {
    match_id: String,
    base_folder_name: String,
    started_at_ms: i64,
    map_raw: String,
    map_name: String,
    mode: String,
    player_name: String,
    kills: u32,
    rank: Option<u32>,
    match_duration_sec: f64,
}

#[derive(Debug, Clone)]
struct ActiveSegmentState {
    segment_id: String,
    trigger_source: String,
    started_at_ms: i64,
    start_stats: Option<ObsStats>,
    last_stats_sample_ms: i64,
}

#[derive(Debug, Clone)]
struct PendingTailRecording {
    cache_path: PathBuf,
    rec_start_ms: i64,
    manual_marks_ms: Vec<i64>,
    stopped_at_ms: i64,
    segment_id: String,
}

/// Core auto-recording & post-match verified rough-cut state machine.
pub struct RecorderCoordinator<O: ObsClient, E: SystemEnv> {
    obs: Arc<O>,
    env: Arc<E>,
    config: AppConfig,
    paths: ResolvedPaths,
    queue: Arc<StdMutex<RoughCutQueueStore>>,
    journal: Arc<StdMutex<SessionJournal>>,
    tx: broadcast::Sender<RecorderEvent>,

    active_encoder: ObsEncoder,
    obs_state: ObsConnectionState,
    recording_start_utc_ms: Option<i64>,
    active_segment: Option<ActiveSegmentState>,
    manual_recording_active: bool,
    user_suppressed_auto_record: bool,
    manual_marks_ms: Vec<i64>,

    pubg_running_prev: bool,
    pubg_session_start_ms: Option<i64>,
    pubg_session_demo_detected: bool,
    no_demo_warning_emitted: bool,
    pending_tail_recording: Option<PendingTailRecording>,
    post_exit_replay_recheck_at_ms: Option<i64>,

    seen_demos: HashSet<PathBuf>,
    demo_retries: HashMap<PathBuf, u32>,
}

impl<O: ObsClient, E: SystemEnv> RecorderCoordinator<O, E> {
    pub fn new(
        obs: Arc<O>,
        env: Arc<E>,
        config: AppConfig,
        paths: ResolvedPaths,
        queue: Arc<StdMutex<RoughCutQueueStore>>,
        tx: broadcast::Sender<RecorderEvent>,
    ) -> Self {
        Self::with_journal(
            obs,
            env,
            config,
            paths,
            queue,
            Arc::new(StdMutex::new(SessionJournal::default())),
            tx,
        )
    }

    /// Creates a [`RecorderCoordinator`] sharing an application-wide [`SessionJournal`]
    /// for recording OBS `GetStats` deltas, segment metadata, and rough-cut diagnostics.
    pub fn with_journal(
        obs: Arc<O>,
        env: Arc<E>,
        config: AppConfig,
        paths: ResolvedPaths,
        queue: Arc<StdMutex<RoughCutQueueStore>>,
        journal: Arc<StdMutex<SessionJournal>>,
        tx: broadcast::Sender<RecorderEvent>,
    ) -> Self {
        let seen_demos = snapshot_demo_dirs(paths.demos_dir.as_deref());
        Self {
            obs,
            env,
            config,
            paths,
            queue,
            journal,
            tx,
            active_encoder: ObsEncoder::ObsX264,
            obs_state: ObsConnectionState::Idle,
            recording_start_utc_ms: None,
            active_segment: None,
            manual_recording_active: false,
            user_suppressed_auto_record: false,
            manual_marks_ms: Vec::new(),
            pubg_running_prev: false,
            pubg_session_start_ms: None,
            pubg_session_demo_detected: false,
            no_demo_warning_emitted: false,
            pending_tail_recording: None,
            post_exit_replay_recheck_at_ms: None,
            seen_demos,
            demo_retries: HashMap::new(),
        }
    }

    /// Sets the active OBS encoder recorded into subsequent [`RecordingSegmentRecord`] entries.
    pub fn set_active_encoder(&mut self, encoder: ObsEncoder) {
        self.active_encoder = encoder;
    }

    pub fn current_obs_state(&self) -> ObsConnectionState {
        self.obs_state.clone()
    }

    /// Returns the last observed PUBG (`TslGame.exe`) running state.
    pub fn is_pubg_running(&self) -> bool {
        self.pubg_running_prev
    }

    /// Returns `true` if any rough-cut job is currently active in the persisted queue
    /// or a post-exit tail recording is awaiting late Demo pairing.
    pub fn has_active_rough_cuts(&self) -> bool {
        let queue_active = self
            .queue
            .lock()
            .map(|store| store.has_active())
            .unwrap_or(false);
        queue_active || self.pending_tail_recording.is_some()
    }

    /// Cleanly stops OBS recording during app shutdown or update restart so OBS
    /// finalizes the MP4 `moov` atom and preserves the raw cache file intact.
    pub async fn stop_recording_for_exit(&mut self) -> Result<(), AppError> {
        if self.recording_start_utc_ms.is_some() {
            let _ = self.stop_recording("app_exit").await?;
            self.manual_recording_active = false;
        }
        // Drop any parked tail reference without deleting its cache file on disk.
        if let Some(tail) = self.pending_tail_recording.take() {
            self.update_segment(Some(&tail.segment_id), &tail.cache_path, |seg| {
                seg.disposition = "preserved_config".to_string();
            });
        }
        self.post_exit_replay_recheck_at_ms = None;
        Ok(())
    }

    /// Re-runs a persisted non-active rough-cut job from `queue`, validating that
    /// its `cache_path` still exists on disk and upholding all cache-safety invariants.
    pub async fn retry_rough_cut_job(&mut self, job_id: &str) -> Result<(), AppError> {
        let mut job = {
            let guard = self
                .queue
                .lock()
                .map_err(|_| AppError::Other("粗剪队列锁异常".to_string()))?;
            guard
                .get(job_id)
                .cloned()
                .ok_or_else(|| AppError::InvalidInput(format!("未找到粗剪任务：{job_id}")))?
        };

        if job.phase.is_active() {
            return Err(AppError::InvalidInput(
                "该粗剪任务正在执行中，请勿重复重试".to_string(),
            ));
        }

        let cache_path = PathBuf::from(&job.cache_path);
        if !cache_path.is_file() {
            let msg = format!("缓存原片不存在，无法重试：{}", cache_path.display());
            job.phase = RoughCutPhase::Failed;
            job.message = msg.clone();
            self.persist_and_emit_job(&mut job);
            return Err(AppError::InvalidInput(msg));
        }

        if let Some(demo_dir_str) = job.demo_dir.clone() {
            let demo_dir = PathBuf::from(&demo_dir_str);
            if !demo_dir.is_dir() {
                let msg = format!("PUBG 回放目录不存在，无法重试：{}", demo_dir.display());
                job.phase = RoughCutPhase::Failed;
                job.message = msg.clone();
                self.persist_and_emit_job(&mut job);
                return Err(AppError::InvalidInput(msg));
            }

            let rec_start_ms = job.rec_start_ms;
            let marks = job.manual_marks_ms.clone();
            job.phase = RoughCutPhase::Queued;
            job.completed_clips = 0;
            job.total_clips = 0;
            job.message = "正在重试粗剪...".to_string();
            self.persist_and_emit_job(&mut job);

            self.run_demo_rough_cut_job(&cache_path, &demo_dir, rec_start_ms, &marks, job, None)
                .await
        } else {
            // Never delete a preserved cache MP4 when retrying a failed job that had
            // neither a Demo directory nor any F8 manual marks (e.g. replay-disabled notice).
            if job.manual_marks_ms.is_empty() {
                return Err(AppError::InvalidInput(
                    "该记录未关联 PUBG 回放（Demo）且没有 F8 手动标记，无法自动粗剪，缓存原片已保留。"
                        .to_string(),
                ));
            }

            let rec_start_ms = job.rec_start_ms;
            let marks = job.manual_marks_ms.clone();
            job.phase = RoughCutPhase::Queued;
            job.completed_clips = 0;
            job.total_clips = 0;
            job.message = "正在重试手动标记粗剪...".to_string();
            self.persist_and_emit_job(&mut job);

            self.run_manual_rough_cut_job(&cache_path, rec_start_ms, &marks, job, None)
                .await
        }
    }

    /// Records a manual `F8` highlight/fail timestamp while OBS is actively recording.
    pub fn register_manual_mark(&mut self) {
        if self.recording_start_utc_ms.is_none() {
            debug!("Ignoring manual mark request while OBS is not recording");
            return;
        }
        let timestamp_ms = self.env.now_utc_ms();
        self.manual_marks_ms.push(timestamp_ms);
        self.emit(RecorderEvent::ManualMarkAdded { timestamp_ms });
    }

    /// Manually starts or stops OBS recording from the UI toggle button.
    pub async fn toggle_manual_recording(&mut self) -> Result<(), AppError> {
        if self.recording_start_utc_ms.is_some() {
            let (cache_path, rec_start_ms, marks, segment_id) =
                self.stop_recording("manual_stop").await?;
            self.manual_recording_active = false;
            if self.env.is_pubg_running() {
                // Respect manual stop during the current PUBG run until PUBG restarts
                // or the user manually starts recording again.
                self.user_suppressed_auto_record = true;
            }
            self.finalize_manual_segment(&cache_path, rec_start_ms, &marks, Some(&segment_id))
                .await;
        } else {
            self.user_suppressed_auto_record = false;
            self.start_recording("manual").await?;
            self.manual_recording_active = true;
        }
        Ok(())
    }

    /// Updates runtime configuration and resolved paths.
    /// If `demos_dir` changes, snapshots existing subdirectories in the new directory
    /// so historical replays there are never re-processed.
    /// If `cache_dir` changes, switches the persisted rough-cut queue directory.
    pub fn update_config(&mut self, config: AppConfig, paths: ResolvedPaths) {
        if paths.demos_dir != self.paths.demos_dir {
            self.seen_demos = snapshot_demo_dirs(paths.demos_dir.as_deref());
            self.demo_retries.clear();
        }
        if paths.cache_dir != self.paths.cache_dir {
            let now_ms = self.env.now_utc_ms();
            if let Ok(mut guard) = self.queue.lock() {
                guard.switch_cache_dir(&paths.cache_dir, now_ms);
            }
        }
        self.config = config;
        self.paths = paths;
    }

    /// Executes a single deterministic state-machine step (called every ~2s in production).
    pub async fn tick(&mut self) -> Result<(), AppError> {
        let now_ms = self.env.now_utc_ms();
        let pubg_running = self.env.is_pubg_running();

        // 0. Broadcast PUBG process state transitions.
        if pubg_running != self.pubg_running_prev {
            info!(pubg_running, "PUBG process state changed (TslGame.exe)");
            self.emit(RecorderEvent::PubgStatusChanged(pubg_running));
        }

        // 1. Track PUBG session start transition.
        if pubg_running && !self.pubg_running_prev {
            if let Some(tail) = self.pending_tail_recording.take() {
                if now_ms.saturating_sub(tail.stopped_at_ms) >= TAIL_DEMO_GRACE_MS {
                    self.finalize_expired_tail_recording(tail, pubg_running, now_ms)
                        .await;
                } else {
                    self.pending_tail_recording = Some(tail);
                }
            }
            self.pubg_session_start_ms = Some(now_ms);
            self.pubg_session_demo_detected = false;
            self.no_demo_warning_emitted = false;
            self.user_suppressed_auto_record = false;
            self.post_exit_replay_recheck_at_ms = None;
        }

        // 2. Auto-start recording when PUBG is running.
        if pubg_running
            && self.config.auto_record_on_pubg
            && self.recording_start_utc_ms.is_none()
            && !self.user_suppressed_auto_record
        {
            self.start_recording("auto_pubg").await?;
        }

        // 3. Poll `demos_dir` for unseen subdirectories BEFORE game-exit parking,
        //    tail-grace expiration, or rolling rotation so a freshly completed BR match
        //    is never discarded as a tail/manual segment.
        let processed_demo = self.poll_demos(pubg_running).await?;

        // 4. Handle PUBG exit: stop live recording and park it into `pending_tail_recording`
        //    for 15s (`TAIL_DEMO_GRACE_MS`) so late-flushing Demos can still pair with it.
        if !pubg_running && self.pubg_running_prev {
            let had_session_demo = self.pubg_session_demo_detected;
            if self.recording_start_utc_ms.is_some() {
                let (cache_path, rec_start_ms, marks, segment_id) =
                    self.stop_recording("pubg_exit").await?;
                if let Some(previous_tail) = self.pending_tail_recording.take() {
                    self.finalize_expired_tail_recording(previous_tail, pubg_running, now_ms)
                        .await;
                }
                self.pending_tail_recording = Some(PendingTailRecording {
                    cache_path,
                    rec_start_ms,
                    manual_marks_ms: marks,
                    stopped_at_ms: now_ms,
                    segment_id,
                });
            } else if !had_session_demo && self.pending_tail_recording.is_none() {
                self.post_exit_replay_recheck_at_ms =
                    Some(now_ms.saturating_add(POST_EXIT_REPLAY_RECHECK_DELAY_MS));
            }
            self.manual_recording_active = false;
            self.user_suppressed_auto_record = false;
            self.pubg_session_start_ms = None;
            self.pubg_session_demo_detected = false;
            self.no_demo_warning_emitted = false;
        }

        // 4b. Finalize `pending_tail_recording` once its 15s grace period expires without a Demo.
        if let Some(ref tail) = self.pending_tail_recording {
            if now_ms.saturating_sub(tail.stopped_at_ms) >= TAIL_DEMO_GRACE_MS {
                if let Some(expired) = self.pending_tail_recording.take() {
                    self.finalize_expired_tail_recording(expired, pubg_running, now_ms)
                        .await;
                }
            }
        }

        // 4c. Post-exit PUBG replay recheck when PUBG exited without an active recording.
        if !pubg_running && self.pending_tail_recording.is_none() {
            if let Some(due_ms) = self.post_exit_replay_recheck_at_ms {
                if now_ms >= due_ms {
                    self.post_exit_replay_recheck_at_ms = None;
                    if let Some(ini_path) = self.env.pubg_settings_ini_path() {
                        if matches!(inspect_pubg_replay_setting(&ini_path), Ok(Some(false))) {
                            let check_res = check_and_fix_pubg_replay_on_startup(
                                Some(&ini_path),
                                false,
                                self.config.auto_enable_pubg_replay,
                                false,
                            );
                            self.emit(RecorderEvent::PubgReplayCheckAlert(check_res));
                        }
                    }
                }
            }
        }

        // 5. 15-minute no-Demo warning (at most once per PUBG session).
        if pubg_running && !self.pubg_session_demo_detected && !self.no_demo_warning_emitted {
            if let Some(session_start) = self.pubg_session_start_ms {
                if now_ms.saturating_sub(session_start) >= NO_DEMO_WARN_MS {
                    self.no_demo_warning_emitted = true;
                    warn!(
                        "PUBG running >15m without any new Demos detected; emitting replay warning"
                    );
                    self.emit(RecorderEvent::Warning(
                        "PUBG 已运行超过 15 分钟但未检测到新回放（Demos），请确认已在 PUBG 设置中开启回放录制。"
                            .to_string(),
                    ));
                }
            }
        }

        // 6. Rolling cache segment protection (default 45 min).
        if !processed_demo && self.config.max_cache_segment_min > 0 {
            if let Some(rec_start_ms) = self.recording_start_utc_ms {
                let max_segment_ms = (self.config.max_cache_segment_min as i64)
                    .saturating_mul(60)
                    .saturating_mul(1000);
                if now_ms.saturating_sub(rec_start_ms) >= max_segment_ms {
                    let (cache_path, started_ms, marks, segment_id) =
                        self.stop_recording("rotation").await?;

                    // Immediately start a fresh recording segment before rough-cutting the old one.
                    if let Err(e) = self.start_recording("rolling_rotation").await {
                        self.emit(RecorderEvent::Error(format!(
                            "缓存分段轮换后重新启动 OBS 录制失败：{}",
                            e
                        )));
                    }

                    self.finalize_manual_segment(
                        &cache_path,
                        started_ms,
                        &marks,
                        Some(&segment_id),
                    )
                    .await;
                }
            }
        }

        // 7. Periodic OBS `GetStats` sampling every 30s while actively recording.
        if let Some(last_sample_ms) = self
            .active_segment
            .as_ref()
            .map(|seg| seg.last_stats_sample_ms)
        {
            if now_ms.saturating_sub(last_sample_ms) >= STATS_SAMPLE_INTERVAL_MS {
                let periodic_stats = self.obs.get_stats().await.ok();
                if let Some(seg) = self.active_segment.as_mut() {
                    seg.last_stats_sample_ms = now_ms;
                }
                if let Some(stats) = periodic_stats {
                    self.record_stats_sample(now_ms, "periodic", stats);
                }
            }
        }

        self.pubg_running_prev = pubg_running;
        Ok(())
    }

    fn emit(&self, event: RecorderEvent) {
        let _ = self.tx.send(event);
    }

    fn record_stats_sample(&self, timestamp_ms: i64, phase: &str, stats: ObsStats) {
        if let Ok(mut guard) = self.journal.lock() {
            guard.record_obs_stats(ObsStatsSample {
                timestamp_ms,
                phase: phase.to_string(),
                stats,
            });
        }
    }

    fn record_demo_rough_cut(&self, record: DemoRoughCutRecord) {
        if let Ok(mut guard) = self.journal.lock() {
            guard.record_demo_rough_cut(record);
        }
    }

    fn update_segment<F>(&self, segment_id: Option<&str>, cache_path: &Path, updater: F)
    where
        F: FnOnce(&mut RecordingSegmentRecord),
    {
        if let Ok(mut guard) = self.journal.lock() {
            if let Some(id) = segment_id {
                guard.update_segment_by_id(id, updater);
                return;
            }
            if let Some(file_name) = cache_path.file_name().and_then(|n| n.to_str()) {
                if let Some(seg) = guard
                    .recording_segments
                    .iter_mut()
                    .rev()
                    .find(|s| s.file_name == file_name)
                {
                    updater(seg);
                }
            }
        }
    }

    fn persist_and_emit_job(&self, job: &mut RoughCutJobRecord) {
        job.updated_at_ms = self.env.now_utc_ms();
        if let Ok(mut guard) = self.queue.lock() {
            if let Err(err) = guard.upsert(job.clone()) {
                warn!("Failed to persist rough-cut job {}: {}", job.job_id, err);
            }
        } else {
            warn!(
                "Rough-cut queue mutex poisoned while persisting job {}",
                job.job_id
            );
        }
        self.emit(RecorderEvent::RoughCutJobUpdated(job.clone()));
    }

    fn set_obs_state(&mut self, next: ObsConnectionState) {
        if self.obs_state != next {
            self.obs_state = next.clone();
            self.emit(RecorderEvent::ObsStateChanged(next));
        }
    }

    async fn start_recording(&mut self, trigger_source: &str) -> Result<(), AppError> {
        let started_at_utc_ms = self.obs.start_record().await?;
        let sample_ts_ms = self.env.now_utc_ms();
        let start_stats = self.obs.get_stats().await.ok();
        let segment_id = Uuid::new_v4().to_string();

        if let Some(ref stats) = start_stats {
            self.record_stats_sample(sample_ts_ms, "start", stats.clone());
        }

        self.recording_start_utc_ms = Some(started_at_utc_ms);
        self.active_segment = Some(ActiveSegmentState {
            segment_id: segment_id.clone(),
            trigger_source: trigger_source.to_string(),
            started_at_ms: started_at_utc_ms,
            start_stats,
            last_stats_sample_ms: sample_ts_ms,
        });
        self.manual_marks_ms.clear();
        self.set_obs_state(ObsConnectionState::Recording { started_at_utc_ms });

        info!(
            segment_id = %segment_id,
            trigger_source = trigger_source,
            started_at_utc_ms,
            capture_mode = ?self.config.capture_mode,
            encoder = self.active_encoder.as_obs_id(),
            "OBS recording started"
        );
        Ok(())
    }

    async fn stop_recording(
        &mut self,
        stop_reason: &str,
    ) -> Result<(PathBuf, i64, Vec<i64>, String), AppError> {
        let rec_start_ms = self
            .recording_start_utc_ms
            .ok_or_else(|| AppError::Obs("OBS is not currently recording".to_string()))?;

        let end_stats = self.obs.get_stats().await.ok();
        let cache_path = self.obs.stop_record().await?;
        let stopped_at_ms = self.env.now_utc_ms();

        self.recording_start_utc_ms = None;
        let marks = std::mem::take(&mut self.manual_marks_ms);
        let active_seg = self.active_segment.take();
        self.set_obs_state(ObsConnectionState::Idle);

        if let Some(ref stats) = end_stats {
            self.record_stats_sample(stopped_at_ms, "stop", stats.clone());
        }

        let (segment_id, trigger_source, started_at_ms, start_stats) = match active_seg {
            Some(seg) => (
                seg.segment_id,
                seg.trigger_source,
                seg.started_at_ms,
                seg.start_stats,
            ),
            None => (
                Uuid::new_v4().to_string(),
                "unknown".to_string(),
                rec_start_ms,
                None,
            ),
        };

        let (
            render_skipped_delta,
            render_total_delta,
            render_lag_pct,
            output_skipped_delta,
            output_total_delta,
            encode_lag_pct,
        ) = match (start_stats.as_ref(), end_stats.as_ref()) {
            (Some(start), Some(end)) => {
                let delta = compute_segment_lag_delta(start, end);
                (
                    delta.render_skipped_delta,
                    delta.render_total_delta,
                    delta.render_lag_pct,
                    delta.output_skipped_delta,
                    delta.output_total_delta,
                    delta.encode_lag_pct,
                )
            }
            _ => (0, 0, 0.0, 0, 0, 0.0),
        };

        let wall_duration_sec =
            (stopped_at_ms.saturating_sub(started_at_ms).max(0) as f64) / 1000.0;
        let file_name = cache_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let file_size_bytes = fs::metadata(&cache_path).ok().map(|m| m.len()).unwrap_or(0);
        let initial_disposition = match stop_reason {
            "demo_ready" => "paired_demo",
            "pubg_exit" => "pending_tail",
            "app_exit" => "preserved_config",
            _ => "manual_cut",
        }
        .to_string();

        if let Ok(mut guard) = self.journal.lock() {
            guard.record_segment(RecordingSegmentRecord {
                segment_id: segment_id.clone(),
                trigger_source: trigger_source.clone(),
                started_at_ms,
                stopped_at_ms,
                wall_duration_sec,
                stop_reason: stop_reason.to_string(),
                file_name: file_name.clone(),
                file_size_bytes,
                probed_duration_sec: None,
                audio_track_count: None,
                manual_marks_count: marks.len(),
                capture_mode: self.config.capture_mode,
                encoder: self.active_encoder,
                render_skipped_delta,
                render_total_delta,
                render_lag_pct,
                output_skipped_delta,
                output_total_delta,
                encode_lag_pct,
                disposition: initial_disposition,
            });
        }

        info!(
            segment_id = %segment_id,
            trigger_source = %trigger_source,
            stop_reason = stop_reason,
            wall_duration_sec,
            file_name = %file_name,
            file_size_bytes,
            manual_marks = marks.len(),
            render_lag_pct,
            encode_lag_pct,
            "OBS recording stopped"
        );

        Ok((cache_path, rec_start_ms, marks, segment_id))
    }

    /// Waits for OBS to finish flushing the recorded MP4 (including the trailing `moov` atom)
    /// by checking that file size is non-zero and unchanged across 2 consecutive polls and
    /// `probe_media_streams` returns a finite duration > 0.
    async fn wait_for_media_ready(&self, cache_path: &Path) -> Result<(MediaInfo, u64), AppError> {
        let mut last_size: Option<u64> = None;
        let mut last_err: Option<AppError> = None;

        for attempt in 0..MEDIA_READY_MAX_POLLS {
            match self.env.file_size(cache_path) {
                Some(size) if size > 0 => {
                    if last_size == Some(size) {
                        match self.env.probe_media_streams(cache_path).await {
                            Ok(info)
                                if info.duration_sec.is_finite() && info.duration_sec > 0.0 =>
                            {
                                return Ok((info, size));
                            }
                            Ok(info) => {
                                last_err = Some(AppError::Ffmpeg(format!(
                                    "缓存原片 {} 时长无效（{:.2}s）",
                                    cache_path.display(),
                                    info.duration_sec
                                )));
                            }
                            Err(err) => {
                                last_err = Some(err);
                            }
                        }
                    } else {
                        last_size = Some(size);
                    }
                }
                _ => {
                    last_size = None;
                    last_err = Some(AppError::Ffmpeg(format!(
                        "缓存原片 {} 尚未落盘或文件大小为 0",
                        cache_path.display()
                    )));
                }
            }

            if attempt + 1 < MEDIA_READY_MAX_POLLS {
                self.env.sleep_ms(MEDIA_READY_POLL_MS).await;
            }
        }

        Err(last_err.unwrap_or_else(|| {
            AppError::Ffmpeg(format!(
                "等待缓存原片 {} 落盘超时（已轮询 {} 次）",
                cache_path.display(),
                MEDIA_READY_MAX_POLLS
            ))
        }))
    }

    async fn finalize_expired_tail_recording(
        &self,
        tail: PendingTailRecording,
        pubg_running: bool,
        now_ms: i64,
    ) {
        let ini_path = self.env.pubg_settings_ini_path();
        let replay_disabled = ini_path
            .as_deref()
            .and_then(|p| inspect_pubg_replay_setting(p).ok().flatten())
            == Some(false);

        if replay_disabled && tail.manual_marks_ms.is_empty() {
            warn!(
                segment_id = %tail.segment_id,
                cache_path = %tail.cache_path.display(),
                "Preserving expired tail recording because PUBG Replay is disabled"
            );
            self.update_segment(Some(&tail.segment_id), &tail.cache_path, |seg| {
                seg.disposition = "preserved_error".to_string();
            });
            let label = tail
                .cache_path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("PUBG 录屏原片")
                .to_string();
            let mut job = RoughCutJobRecord {
                job_id: Uuid::new_v4().to_string(),
                label,
                map_name: String::new(),
                phase: RoughCutPhase::Failed,
                completed_clips: 0,
                total_clips: 0,
                message: "未生成新 Demo：检测到 PUBG 回放录制已关闭，原片已保留在缓存目录。"
                    .to_string(),
                cache_path: tail.cache_path.to_string_lossy().into_owned(),
                demo_dir: None,
                rec_start_ms: tail.rec_start_ms,
                manual_marks_ms: Vec::new(),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            };
            self.persist_and_emit_job(&mut job);

            // NEVER delete `tail.cache_path` when PUBG Replay was off!
            let check_res = check_and_fix_pubg_replay_on_startup(
                ini_path.as_deref(),
                pubg_running,
                self.config.auto_enable_pubg_replay,
                false,
            );
            self.emit(RecorderEvent::PubgReplayCheckAlert(check_res));
            return;
        }

        self.finalize_manual_segment(
            &tail.cache_path,
            tail.rec_start_ms,
            &tail.manual_marks_ms,
            Some(&tail.segment_id),
        )
        .await;

        // If PUBG Replay was disabled while the player still had F8 marks, we already cut
        // their manual highlights above; also auto-fix/alert so future BR matches generate Demos.
        if replay_disabled {
            let check_res = check_and_fix_pubg_replay_on_startup(
                ini_path.as_deref(),
                pubg_running,
                self.config.auto_enable_pubg_replay,
                false,
            );
            if matches!(
                check_res.status,
                PubgReplayCheckStatus::AutoEnabled
                    | PubgReplayCheckStatus::Disabled
                    | PubgReplayCheckStatus::DisabledWhileRunning
            ) {
                self.emit(RecorderEvent::PubgReplayCheckAlert(check_res));
            }
        }
    }

    /// Scans `demos_dir` for unseen subdirectories and processes at most one `Ready` Demo per tick.
    /// Returns `Ok(true)` if a `Ready` Demo was processed during this tick.
    async fn poll_demos(&mut self, pubg_running: bool) -> Result<bool, AppError> {
        let Some(demos_dir) = self.paths.demos_dir.clone() else {
            return Ok(false);
        };

        let candidates = list_subdirs_sorted(&demos_dir);
        for demo_dir in candidates {
            if self.seen_demos.contains(&demo_dir) {
                continue;
            }

            // Seeing any new unseen replay directory proves PUBG Replay is enabled this session.
            if self.pubg_session_start_ms.is_some() {
                self.pubg_session_demo_detected = true;
            }

            match check_demo_readiness(&demo_dir) {
                DemoReadiness::NotReady(reason) => {
                    // PUBG creates `PUBG.replayinfo` with `bIsLive=true` at match START (and only
                    // flips it to `bIsLive=false` 15-35 min later) and has a ~4ms flush window
                    // where `PUBG.replayinfo` may transiently not exist or contain half-flushed JSON.
                    // Never increment retries or blacklist while PUBG is actively running.
                    if pubg_running && is_transient_live_or_flush_not_ready(&reason) {
                        self.demo_retries.remove(&demo_dir);
                        debug!(
                            "Demo {} not yet finalized while PUBG is running ({}); waiting without retry penalty",
                            demo_dir.display(),
                            reason
                        );
                        continue;
                    }

                    let retries = self.demo_retries.entry(demo_dir.clone()).or_insert(0);
                    *retries += 1;
                    debug!(
                        "Demo {} not ready (attempt {}/{}): {}",
                        demo_dir.display(),
                        *retries,
                        MAX_DEMO_READINESS_RETRIES,
                        reason
                    );
                    if *retries >= MAX_DEMO_READINESS_RETRIES {
                        self.seen_demos.insert(demo_dir.clone());
                        self.demo_retries.remove(&demo_dir);
                        warn!(
                            demo_dir = %demo_dir.display(),
                            retries = MAX_DEMO_READINESS_RETRIES,
                            reason = %reason,
                            "Skipping PUBG demo after repeated NotReady checks"
                        );
                        self.emit(RecorderEvent::Warning(format!(
                            "PUBG 回放目录 {} 连续 {} 次未就绪（{}），已跳过自动粗剪。",
                            demo_dir.display(),
                            MAX_DEMO_READINESS_RETRIES,
                            reason
                        )));
                    }
                }
                DemoReadiness::Ready => {
                    self.demo_retries.remove(&demo_dir);
                    info!(
                        demo_dir = %demo_dir.display(),
                        pubg_running,
                        "PUBG replay demo became Ready"
                    );

                    let (cache_path, rec_start_ms, marks, segment_id) = if let Some(tail) =
                        self.pending_tail_recording.take()
                    {
                        self.seen_demos.insert(demo_dir.clone());
                        self.update_segment(Some(&tail.segment_id), &tail.cache_path, |seg| {
                            seg.disposition = "paired_demo".to_string();
                        });
                        (
                            tail.cache_path,
                            tail.rec_start_ms,
                            tail.manual_marks_ms,
                            Some(tail.segment_id),
                        )
                    } else if self.recording_start_utc_ms.is_some() {
                        // Stop OBS recording first; only mark demo seen once stop succeeds.
                        let (cache_path, rec_start_ms, marks, seg_id) =
                            self.stop_recording("demo_ready").await?;
                        self.seen_demos.insert(demo_dir.clone());

                        // Immediately restart OBS recording for the next match if PUBG is still running.
                        if pubg_running
                            && (self.config.auto_record_on_pubg || self.manual_recording_active)
                            && !self.user_suppressed_auto_record
                        {
                            if let Err(e) = self.start_recording("post_match").await {
                                self.emit(RecorderEvent::Error(format!(
                                    "完局后重新开启 OBS 录制失败：{}",
                                    e
                                )));
                            }
                        }
                        (cache_path, rec_start_ms, marks, Some(seg_id))
                    } else {
                        self.seen_demos.insert(demo_dir.clone());
                        warn!(
                            demo_dir = %demo_dir.display(),
                            "Ready PUBG replay detected while OBS was not recording; skipping rough-cut"
                        );
                        self.emit(RecorderEvent::Warning(format!(
                            "检测到已完成的 PUBG 回放 {}，但当前未在录屏，已跳过粗剪。",
                            demo_dir.display()
                        )));
                        continue;
                    };

                    let now_ms = self.env.now_utc_ms();
                    let initial_label = demo_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("PUBG 对局")
                        .to_string();

                    let mut job = RoughCutJobRecord {
                        job_id: Uuid::new_v4().to_string(),
                        label: initial_label,
                        map_name: String::new(),
                        phase: RoughCutPhase::Queued,
                        completed_clips: 0,
                        total_clips: 0,
                        message: "已加入粗剪队列".to_string(),
                        cache_path: cache_path.to_string_lossy().into_owned(),
                        demo_dir: Some(demo_dir.to_string_lossy().into_owned()),
                        rec_start_ms,
                        manual_marks_ms: marks.clone(),
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    };
                    self.persist_and_emit_job(&mut job);

                    let _ = self
                        .run_demo_rough_cut_job(
                            &cache_path,
                            &demo_dir,
                            rec_start_ms,
                            &marks,
                            job,
                            segment_id.as_deref(),
                        )
                        .await;
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    async fn run_demo_rough_cut_job(
        &self,
        cache_path: &Path,
        demo_dir: &Path,
        rec_start_ms: i64,
        marks: &[i64],
        mut job: RoughCutJobRecord,
        segment_id: Option<&str>,
    ) -> Result<(), AppError> {
        let dir_name = demo_dir_name(demo_dir);

        // 1. Wait for OBS to finish writing MP4 moov atom & probe audio stream count.
        job.phase = RoughCutPhase::WaitingFile;
        job.message = "等待 OBS 录屏原片完成写盘...".to_string();
        self.persist_and_emit_job(&mut job);

        let (media_info, file_size_bytes) = match self.wait_for_media_ready(cache_path).await {
            Ok(ready) => ready,
            Err(e) => {
                let msg = format!(
                    "探测缓存原片 {} 信息失败（已保留缓存原片）：{}",
                    cache_path.display(),
                    e
                );
                warn!(
                    demo_dir = %dir_name,
                    cache_path = %cache_path.display(),
                    error = %e,
                    "Media readiness probe failed; preserving cache"
                );
                self.update_segment(segment_id, cache_path, |seg| {
                    seg.disposition = "preserved_error".to_string();
                });
                self.record_demo_rough_cut(DemoRoughCutRecord {
                    timestamp_ms: self.env.now_utc_ms(),
                    demo_dir_name: dir_name,
                    parse_error: Some(msg.clone()),
                    cache_action: "preserved_error".to_string(),
                    ..DemoRoughCutRecord::default()
                });
                job.phase = RoughCutPhase::Failed;
                job.message = msg.clone();
                self.persist_and_emit_job(&mut job);
                self.emit(RecorderEvent::Error(msg.clone()));
                return Err(AppError::Other(msg));
            }
        };
        let video_duration_sec = media_info.duration_sec;

        self.update_segment(segment_id, cache_path, |seg| {
            seg.file_size_bytes = file_size_bytes;
            seg.probed_duration_sec = Some(media_info.duration_sec);
            seg.audio_track_count = Some(media_info.audio_stream_count);
        });

        // 2. Parse PUBG Demo metadata & events.
        job.phase = RoughCutPhase::Parsing;
        job.message = "正在解析 PUBG 回放与击杀事件...".to_string();
        self.persist_and_emit_job(&mut job);

        let parsed = match parse_demo_dir(demo_dir, self.config.player_nickname_override.as_deref())
        {
            Ok(p) => p,
            Err(e) => {
                let msg = format!(
                    "解析 PUBG 回放 {} 失败（已保留缓存原片 {}）：{}",
                    demo_dir.display(),
                    cache_path.display(),
                    e
                );
                warn!(
                    demo_dir = %dir_name,
                    cache_path = %cache_path.display(),
                    error = %e,
                    "parse_demo_dir failed; preserving cache"
                );
                self.update_segment(segment_id, cache_path, |seg| {
                    seg.disposition = "preserved_error".to_string();
                });
                self.record_demo_rough_cut(DemoRoughCutRecord {
                    timestamp_ms: self.env.now_utc_ms(),
                    demo_dir_name: dir_name,
                    parse_error: Some(e.to_string()),
                    cache_action: "preserved_error".to_string(),
                    ..DemoRoughCutRecord::default()
                });
                job.phase = RoughCutPhase::Failed;
                job.message = msg.clone();
                self.persist_and_emit_job(&mut job);
                self.emit(RecorderEvent::Error(msg.clone()));
                return Err(AppError::Other(msg));
            }
        };

        let knockout_count = parsed
            .events
            .iter()
            .filter(|e| e.event_type == EventType::Knockout)
            .count();
        let kill_count = parsed
            .events
            .iter()
            .filter(|e| e.event_type == EventType::Kill)
            .count();
        let knocked_count = parsed
            .events
            .iter()
            .filter(|e| e.event_type == EventType::Knocked)
            .count();
        let death_count = parsed
            .events
            .iter()
            .filter(|e| e.event_type == EventType::Death)
            .count();

        let br_folder_name = format_match_folder_name(
            parsed.started_at_ms,
            &parsed.map_name,
            parsed.kills,
            parsed.rank,
        );
        job.map_name = parsed.map_name.clone();
        job.label = br_folder_name.clone();

        // ANTI-DATA-LOSS GUARD: if ReplaySummary reported kills > 0 but 0 combat events
        // matched, NEVER treat the match as a zero-event game or delete the raw cache MP4.
        if parsed.kills > 0 && parsed.events.is_empty() {
            let msg = format!(
                "检测到本局摘要有 {} 个击杀，但未匹配到战斗事件，已保留缓存原片防止误删，请在设置→关于导出诊断包排查",
                parsed.kills
            );
            warn!(
                demo_dir = %dir_name,
                match_id = %parsed.match_id,
                cache_path = %cache_path.display(),
                kills = parsed.kills,
                summary_kills = ?parsed.summary_kills,
                identity_tier = ?parsed.identity_tier,
                "Anti-data-loss guard triggered: summary kills > 0 with 0 matched combat events; preserving raw cache"
            );
            self.record_demo_rough_cut(DemoRoughCutRecord {
                timestamp_ms: self.env.now_utc_ms(),
                demo_dir_name: dir_name,
                match_id: parsed.match_id.clone(),
                map_raw: parsed.map_raw.clone(),
                map_name: parsed.map_name.clone(),
                mode: parsed.mode.clone(),
                player_name: parsed.player_name.clone(),
                identity_tier: parsed.identity_tier.clone(),
                summary_kills: parsed.summary_kills,
                knockout_count,
                kill_count,
                knocked_count,
                death_count,
                rank: parsed.rank,
                match_duration_sec: parsed.match_duration_sec,
                parse_error: Some(msg.clone()),
                planned_clips: 0,
                out_of_range_events: 0,
                orphan_marks: 0,
                generated_clips: 0,
                output_dir: None,
                cache_action: "preserved_kills_zero_events".to_string(),
            });
            self.update_segment(segment_id, cache_path, |seg| {
                seg.disposition = "preserved_error".to_string();
            });
            job.phase = RoughCutPhase::Failed;
            job.message = msg.clone();
            self.persist_and_emit_job(&mut job);
            self.emit(RecorderEvent::Error(msg.clone()));
            return Err(AppError::Other(msg));
        }

        // Partition F8 marks into in-match BR marks vs pre-BR orphan marks (TDM/Arcade/Lobby).
        let (in_match_marks, orphan_marks) = partition_manual_marks(
            rec_start_ms,
            parsed.started_at_ms,
            parsed.match_duration_sec,
            marks,
        );
        let orphan_marks_count = orphan_marks.len();

        let orphan_batch = if !orphan_marks.is_empty() {
            let pre_br_span_sec =
                ((parsed.started_at_ms as i128 - rec_start_ms as i128) as f64 / 1000.0).max(1.0);
            let max_orphan_offset_sec = orphan_marks
                .iter()
                .map(|&m| ((m as i128 - rec_start_ms as i128) as f64 / 1000.0).max(0.0))
                .fold(0.0_f64, f64::max);
            let manual_post = self.config.event_windows.manual.post_sec as f64;
            let timeline_dur = pre_br_span_sec
                .max(max_orphan_offset_sec + manual_post)
                .min(video_duration_sec)
                .max(max_orphan_offset_sec);

            let orphan_plan = build_rough_cut_plan(PlanInput {
                match_started_at_ms: rec_start_ms,
                match_duration_sec: timeline_dur,
                recording_start_utc_ms: rec_start_ms,
                video_duration_sec: Some(video_duration_sec),
                demo_events: &[],
                manual_marks_ms: &orphan_marks,
                config: &self.config,
            });

            let player_name = if !parsed.player_name.is_empty() {
                parsed.player_name.clone()
            } else {
                self.config
                    .player_nickname_override
                    .clone()
                    .unwrap_or_default()
            };

            let meta = BatchMetadata {
                match_id: format!("manual_{rec_start_ms}"),
                base_folder_name: format_match_folder_name(rec_start_ms, "Manual", 0, None),
                started_at_ms: rec_start_ms,
                map_raw: "Manual".to_string(),
                map_name: "Manual".to_string(),
                mode: "manual".to_string(),
                player_name,
                kills: 0,
                rank: None,
                match_duration_sec: timeline_dur.min(video_duration_sec),
            };
            Some((orphan_plan, meta))
        } else {
            None
        };

        let br_plan = build_rough_cut_plan(PlanInput {
            match_started_at_ms: parsed.started_at_ms,
            match_duration_sec: parsed.match_duration_sec,
            recording_start_utc_ms: rec_start_ms,
            video_duration_sec: Some(video_duration_sec),
            demo_events: &parsed.events,
            manual_marks_ms: &in_match_marks,
            config: &self.config,
        });

        let br_meta = BatchMetadata {
            match_id: parsed.match_id.clone(),
            base_folder_name: br_folder_name,
            started_at_ms: parsed.started_at_ms,
            map_raw: parsed.map_raw.clone(),
            map_name: parsed.map_name.clone(),
            mode: parsed.mode.clone(),
            player_name: parsed.player_name.clone(),
            kills: parsed.kills,
            rank: parsed.rank,
            match_duration_sec: parsed.match_duration_sec,
        };

        let planned_clips =
            orphan_batch.as_ref().map_or(0, |(p, _)| p.clips.len()) + br_plan.clips.len();
        let out_of_range_events = orphan_batch
            .as_ref()
            .map_or(0, |(p, _)| p.out_of_range_events)
            + br_plan.out_of_range_events;
        let total_clips = planned_clips as u32;
        job.total_clips = total_clips;
        job.completed_clips = 0;

        info!(
            demo_dir = %dir_name,
            match_id = %parsed.match_id,
            map_name = %parsed.map_name,
            kills = parsed.kills,
            summary_kills = ?parsed.summary_kills,
            identity_tier = ?parsed.identity_tier,
            events = parsed.events.len(),
            planned_clips,
            out_of_range_events,
            orphan_marks = orphan_marks_count,
            "Parsed PUBG replay and built rough-cut plan"
        );

        if total_clips > 0 {
            job.phase = RoughCutPhase::Cutting;
            job.message = format!("正在无损粗剪（0/{total_clips} 段）");
            self.persist_and_emit_job(&mut job);
        }

        // 3. Export pre-BR orphan F8 marks FIRST into a separate `*_Manual_0K` match folder.
        let orphan_outcome = if let Some((orphan_plan, orphan_meta)) = orphan_batch {
            self.export_clip_batch(cache_path, &orphan_plan, orphan_meta, media_info, &mut job)
                .await
        } else {
            BatchOutcome::NoEvents
        };

        // 4. Export BR Demo clips (plus any in-match F8 marks) into `*_Map_NK_#R`.
        let br_outcome = self
            .export_clip_batch(cache_path, &br_plan, br_meta, media_info, &mut job)
            .await;

        let mut output_dir: Option<String> = None;
        let mut generated_clips: usize = 0;
        if let BatchOutcome::VerifiedCreated {
            output_dir: ref dir,
            generated_clips: count,
        } = orphan_outcome
        {
            output_dir = Some(dir.clone());
            generated_clips += count;
        }
        if let BatchOutcome::VerifiedCreated {
            output_dir: ref dir,
            generated_clips: count,
        } = br_outcome
        {
            output_dir = Some(dir.clone());
            generated_clips += count;
        }

        // 5. Apply ZERO-DESTRUCTION cache cleanup policy across both batches.
        let (cache_action, seg_disposition, final_err, result) = match (orphan_outcome, br_outcome)
        {
            (BatchOutcome::PreserveCacheError(e1), BatchOutcome::PreserveCacheError(e2)) => {
                let combined = format!("{e1}；{e2}");
                warn!(
                    "Preserving cache file {} due to rough-cut verification or alignment issue: {}",
                    cache_path.display(),
                    combined
                );
                job.phase = RoughCutPhase::Failed;
                job.message = combined.clone();
                self.persist_and_emit_job(&mut job);
                (
                    "preserved_error",
                    "preserved_error",
                    Some(combined.clone()),
                    Err(AppError::Other(combined)),
                )
            }
            (BatchOutcome::PreserveCacheError(err), _)
            | (_, BatchOutcome::PreserveCacheError(err)) => {
                warn!(
                    "Preserving cache file {} due to rough-cut verification or alignment issue: {}",
                    cache_path.display(),
                    err
                );
                job.phase = RoughCutPhase::Failed;
                job.message = err.clone();
                self.persist_and_emit_job(&mut job);
                (
                    "preserved_error",
                    "preserved_error",
                    Some(err.clone()),
                    Err(AppError::Other(err)),
                )
            }
            (BatchOutcome::NoEvents, BatchOutcome::NoEvents) => {
                info!(
                    "Zero-event match processed (no directory created); delete_zero_event_cache={}",
                    self.config.delete_zero_event_cache
                );
                job.phase = RoughCutPhase::Completed;
                job.message = "本局无高光事件，未生成片段".to_string();
                self.persist_and_emit_job(&mut job);
                let action = if self.config.delete_zero_event_cache {
                    if self.try_delete_cache(cache_path) {
                        "deleted_zero_event"
                    } else {
                        "preserved_error"
                    }
                } else {
                    "preserved_config"
                };
                (action, action, None, Ok(()))
            }
            _ => {
                info!(
                    demo_dir = %dir_name,
                    generated_clips,
                    output_dir = ?output_dir,
                    delete_cache_after_rough_cut = self.config.delete_cache_after_rough_cut,
                    "Demo rough-cut completed"
                );
                job.phase = RoughCutPhase::Completed;
                job.message = format!("粗剪完成，共生成 {} 段高光素材", job.completed_clips);
                self.persist_and_emit_job(&mut job);
                let action = if self.config.delete_cache_after_rough_cut {
                    if self.try_delete_cache(cache_path) {
                        "deleted_after_cut"
                    } else {
                        "preserved_error"
                    }
                } else {
                    "preserved_config"
                };
                (action, action, None, Ok(()))
            }
        };

        self.update_segment(segment_id, cache_path, |seg| {
            seg.disposition = seg_disposition.to_string();
        });
        self.record_demo_rough_cut(DemoRoughCutRecord {
            timestamp_ms: self.env.now_utc_ms(),
            demo_dir_name: dir_name,
            match_id: parsed.match_id,
            map_raw: parsed.map_raw,
            map_name: parsed.map_name,
            mode: parsed.mode,
            player_name: parsed.player_name,
            identity_tier: parsed.identity_tier,
            summary_kills: parsed.summary_kills,
            knockout_count,
            kill_count,
            knocked_count,
            death_count,
            rank: parsed.rank,
            match_duration_sec: parsed.match_duration_sec,
            parse_error: final_err,
            planned_clips,
            out_of_range_events,
            orphan_marks: orphan_marks_count,
            generated_clips,
            output_dir,
            cache_action: cache_action.to_string(),
        });

        result
    }

    /// Finalizes a non-BR recording segment (game exit after 15s grace, 45-min rotation,
    /// or manual stop).
    async fn finalize_manual_segment(
        &self,
        cache_path: &Path,
        rec_start_ms: i64,
        marks: &[i64],
        segment_id: Option<&str>,
    ) {
        if marks.is_empty() {
            let disposition = if self.config.delete_zero_event_cache {
                if self.try_delete_cache(cache_path) {
                    "deleted_zero_event"
                } else {
                    "preserved_error"
                }
            } else {
                "preserved_config"
            };
            self.update_segment(segment_id, cache_path, |seg| {
                seg.disposition = disposition.to_string();
            });
            info!(
                cache_path = %cache_path.display(),
                disposition,
                "Finalized non-BR segment with zero manual marks"
            );
            return;
        }

        let now_ms = self.env.now_utc_ms();
        let label = format_match_folder_name(rec_start_ms, "Manual", 0, None);
        let mut job = RoughCutJobRecord {
            job_id: Uuid::new_v4().to_string(),
            label,
            map_name: "Manual".to_string(),
            phase: RoughCutPhase::Queued,
            completed_clips: 0,
            total_clips: 0,
            message: "已加入手动标记粗剪队列".to_string(),
            cache_path: cache_path.to_string_lossy().into_owned(),
            demo_dir: None,
            rec_start_ms,
            manual_marks_ms: marks.to_vec(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        self.persist_and_emit_job(&mut job);

        let _ = self
            .run_manual_rough_cut_job(cache_path, rec_start_ms, marks, job, segment_id)
            .await;
    }

    async fn run_manual_rough_cut_job(
        &self,
        cache_path: &Path,
        rec_start_ms: i64,
        marks: &[i64],
        mut job: RoughCutJobRecord,
        segment_id: Option<&str>,
    ) -> Result<(), AppError> {
        job.phase = RoughCutPhase::WaitingFile;
        job.message = "等待 OBS 录屏原片完成写盘...".to_string();
        self.persist_and_emit_job(&mut job);

        let (media_info, file_size_bytes) = match self.wait_for_media_ready(cache_path).await {
            Ok(ready) => ready,
            Err(e) => {
                let msg = format!(
                    "探测手动分段缓存 {} 失败（已保留缓存原片）：{}",
                    cache_path.display(),
                    e
                );
                self.update_segment(segment_id, cache_path, |seg| {
                    seg.disposition = "preserved_error".to_string();
                });
                job.phase = RoughCutPhase::Failed;
                job.message = msg.clone();
                self.persist_and_emit_job(&mut job);
                self.emit(RecorderEvent::Error(msg.clone()));
                return Err(AppError::Other(msg));
            }
        };
        let video_duration_sec = media_info.duration_sec;

        self.update_segment(segment_id, cache_path, |seg| {
            seg.file_size_bytes = file_size_bytes;
            seg.probed_duration_sec = Some(media_info.duration_sec);
            seg.audio_track_count = Some(media_info.audio_stream_count);
        });

        // Extend planner match_duration_sec to cover any clock-skewed mark so
        // `build_rough_cut_plan` surfaces it via `out_of_range_events` instead of dropping it.
        let max_mark_offset_sec = marks
            .iter()
            .map(|&m| ((m as i128 - rec_start_ms as i128) as f64 / 1000.0).max(0.0))
            .fold(0.0_f64, f64::max);
        let plan_duration_sec = video_duration_sec.max(max_mark_offset_sec);

        let plan = build_rough_cut_plan(PlanInput {
            match_started_at_ms: rec_start_ms,
            match_duration_sec: plan_duration_sec,
            recording_start_utc_ms: rec_start_ms,
            video_duration_sec: Some(video_duration_sec),
            demo_events: &[],
            manual_marks_ms: marks,
            config: &self.config,
        });

        let base_folder_name = format_match_folder_name(rec_start_ms, "Manual", 0, None);
        job.label = base_folder_name.clone();
        job.map_name = "Manual".to_string();
        job.total_clips = plan.clips.len() as u32;
        job.completed_clips = 0;

        if job.total_clips > 0 {
            job.phase = RoughCutPhase::Cutting;
            job.message = format!("正在无损粗剪（0/{} 段）", job.total_clips);
            self.persist_and_emit_job(&mut job);
        }

        let meta = BatchMetadata {
            match_id: format!("manual_{rec_start_ms}"),
            base_folder_name,
            started_at_ms: rec_start_ms,
            map_raw: "Manual".to_string(),
            map_name: "Manual".to_string(),
            mode: "manual".to_string(),
            player_name: self
                .config
                .player_nickname_override
                .clone()
                .unwrap_or_default(),
            kills: 0,
            rank: None,
            match_duration_sec: video_duration_sec,
        };

        let (disposition, result) = match self
            .export_clip_batch(cache_path, &plan, meta, media_info, &mut job)
            .await
        {
            BatchOutcome::PreserveCacheError(err) => {
                warn!(
                    "Preserving cache file {} after manual segment verification issue: {}",
                    cache_path.display(),
                    err
                );
                job.phase = RoughCutPhase::Failed;
                job.message = err.clone();
                self.persist_and_emit_job(&mut job);
                ("preserved_error", Err(AppError::Other(err)))
            }
            BatchOutcome::NoEvents => {
                job.phase = RoughCutPhase::Completed;
                job.message = "无有效手动标记片段".to_string();
                self.persist_and_emit_job(&mut job);
                let disp = if self.config.delete_zero_event_cache {
                    if self.try_delete_cache(cache_path) {
                        "deleted_zero_event"
                    } else {
                        "preserved_error"
                    }
                } else {
                    "preserved_config"
                };
                (disp, Ok(()))
            }
            BatchOutcome::VerifiedCreated { .. } => {
                job.phase = RoughCutPhase::Completed;
                job.message = format!("粗剪完成，共生成 {} 段高光素材", job.completed_clips);
                self.persist_and_emit_job(&mut job);
                let disp = if self.config.delete_cache_after_rough_cut {
                    if self.try_delete_cache(cache_path) {
                        "deleted_after_cut"
                    } else {
                        "preserved_error"
                    }
                } else {
                    "preserved_config"
                };
                (disp, Ok(()))
            }
        };

        self.update_segment(segment_id, cache_path, |seg| {
            seg.disposition = disposition.to_string();
        });
        result
    }

    /// Cuts every planned clip in `plan`, verifies all output MP4s exist with `len() > 0`,
    /// atomically writes & verifies `events.json` (including multi-track audio metadata),
    /// reports per-clip progress to `job`, and emits `MatchProcessed` on success.
    ///
    /// Enforces the ZERO-DESTRUCTION RULE: any out-of-range event, FFmpeg failure,
    /// missing/0-byte clip, or manifest write error emits `RecorderEvent::Error`
    /// and returns [`BatchOutcome::PreserveCacheError`].
    async fn export_clip_batch(
        &self,
        cache_path: &Path,
        plan: &PlanOutput,
        meta: BatchMetadata,
        media_info: MediaInfo,
        job: &mut RoughCutJobRecord,
    ) -> BatchOutcome {
        if plan.clips.is_empty() {
            if plan.out_of_range_events > 0 {
                let msg = format!(
                    "时间轴对齐异常：{} 个事件落在缓存原片有效时长之外，已保留缓存原片 {}。",
                    plan.out_of_range_events,
                    cache_path.display()
                );
                self.emit(RecorderEvent::Error(msg.clone()));
                return BatchOutcome::PreserveCacheError(msg);
            }
            return BatchOutcome::NoEvents;
        }

        let (folder_name, match_dir) =
            match allocate_unique_match_dir(&self.paths.clips_dir, &meta.base_folder_name) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!(
                        "创建对局素材目录失败（已保留缓存原片 {}）：{}",
                        cache_path.display(),
                        e
                    );
                    self.emit(RecorderEvent::Error(msg.clone()));
                    return BatchOutcome::PreserveCacheError(msg);
                }
            };

        for planned_clip in &plan.clips {
            let out_path = match_dir.join(&planned_clip.file);
            if let Err(e) = self
                .env
                .rough_cut(
                    cache_path,
                    planned_clip.video_start_sec,
                    planned_clip.video_end_sec,
                    &out_path,
                )
                .await
            {
                let _ = fs::remove_dir_all(&match_dir);
                let msg = format!(
                    "粗剪片段 {} 失败（已保留缓存原片 {}）：{}",
                    planned_clip.file,
                    cache_path.display(),
                    e
                );
                self.emit(RecorderEvent::Error(msg.clone()));
                return BatchOutcome::PreserveCacheError(msg);
            }

            match fs::metadata(&out_path) {
                Ok(m) if m.is_file() && m.len() > 0 => {}
                Ok(_) => {
                    let _ = fs::remove_dir_all(&match_dir);
                    let msg = format!(
                        "粗剪片段 {} 校验失败（文件为空 0 字节），已保留缓存原片 {}。",
                        planned_clip.file,
                        cache_path.display()
                    );
                    self.emit(RecorderEvent::Error(msg.clone()));
                    return BatchOutcome::PreserveCacheError(msg);
                }
                Err(e) => {
                    let _ = fs::remove_dir_all(&match_dir);
                    let msg = format!(
                        "粗剪片段 {} 缺失或不可读（{}），已保留缓存原片 {}。",
                        planned_clip.file,
                        e,
                        cache_path.display()
                    );
                    self.emit(RecorderEvent::Error(msg.clone()));
                    return BatchOutcome::PreserveCacheError(msg);
                }
            }

            job.completed_clips = job.completed_clips.saturating_add(1);
            job.phase = RoughCutPhase::Cutting;
            job.message = format!(
                "正在无损粗剪（{}/{} 段）",
                job.completed_clips, job.total_clips
            );
            self.persist_and_emit_job(job);
        }

        let audio_track_labels = audio_track_labels_for_count(media_info.audio_stream_count);
        let clips: Vec<MatchClip> = plan
            .clips
            .iter()
            .cloned()
            .map(|planned| {
                let mut clip = MatchClip::from(planned);
                clip.audio_track_count = media_info.audio_stream_count;
                clip.audio_track_labels = audio_track_labels.clone();
                clip
            })
            .collect();
        let generated_clips = clips.len();

        let manifest = MatchManifest {
            schema_version: 1,
            match_id: meta.match_id,
            folder_name: folder_name.clone(),
            started_at_ms: meta.started_at_ms,
            map_raw: meta.map_raw,
            map_name: meta.map_name,
            mode: meta.mode,
            player_name: meta.player_name,
            kills: meta.kills,
            rank: meta.rank,
            match_duration_sec: meta.match_duration_sec,
            clips,
        };

        if let Err(e) = write_match_manifest(&match_dir, &manifest) {
            let _ = fs::remove_dir_all(&match_dir);
            let msg = format!(
                "写入对局清单 events.json 失败（已保留缓存原片 {}）：{}",
                cache_path.display(),
                e
            );
            self.emit(RecorderEvent::Error(msg.clone()));
            return BatchOutcome::PreserveCacheError(msg);
        }

        let events_path = match_dir.join("events.json");
        match fs::metadata(&events_path) {
            Ok(m) if m.is_file() && m.len() > 0 => {}
            _ => {
                let _ = fs::remove_dir_all(&match_dir);
                let msg = format!(
                    "对局清单 events.json 校验失败，已保留缓存原片 {}。",
                    cache_path.display()
                );
                self.emit(RecorderEvent::Error(msg.clone()));
                return BatchOutcome::PreserveCacheError(msg);
            }
        }

        self.emit(RecorderEvent::MatchProcessed(manifest));

        if plan.out_of_range_events > 0 {
            let msg = format!(
                "对局存在 {} 个事件超出缓存原片时长范围（部分片段未完整对齐），已保留缓存原片 {}。",
                plan.out_of_range_events,
                cache_path.display()
            );
            self.emit(RecorderEvent::Error(msg.clone()));
            return BatchOutcome::PreserveCacheError(msg);
        }

        BatchOutcome::VerifiedCreated {
            output_dir: folder_name,
            generated_clips,
        }
    }

    fn try_delete_cache(&self, cache_path: &Path) -> bool {
        if cache_path.exists() {
            match fs::remove_file(cache_path) {
                Ok(()) => {
                    info!("Deleted raw cache file {}", cache_path.display());
                    true
                }
                Err(e) => {
                    warn!(
                        "Failed to remove cache file {}: {}",
                        cache_path.display(),
                        e
                    );
                    self.emit(RecorderEvent::Warning(format!(
                        "清理缓存原片 {} 失败：{}",
                        cache_path.display(),
                        e
                    )));
                    false
                }
            }
        } else {
            true
        }
    }
}

fn is_transient_live_or_flush_not_ready(reason: &str) -> bool {
    reason.contains("bIsLive=true")
        || reason.contains("does not exist")
        || reason.contains("failed to read PUBG.replayinfo")
        || reason.contains("failed to unwrap PUBG.replayinfo")
        || reason.contains("failed to parse PUBG.replayinfo")
}

fn demo_dir_name(demo_dir: &Path) -> String {
    demo_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string()
}

fn snapshot_demo_dirs(demos_dir: Option<&Path>) -> HashSet<PathBuf> {
    let Some(dir) = demos_dir else {
        return HashSet::new();
    };
    list_subdirs_sorted(dir).into_iter().collect()
}

fn list_subdirs_sorted(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn allocate_unique_match_dir(
    clips_dir: &Path,
    base_name: &str,
) -> Result<(String, PathBuf), AppError> {
    fs::create_dir_all(clips_dir)?;
    let first_path = clips_dir.join(base_name);
    if !first_path.exists() {
        fs::create_dir_all(&first_path)?;
        return Ok((base_name.to_string(), first_path));
    }

    for idx in 2..=10_000 {
        let candidate_name = format!("{base_name}_{idx}");
        let candidate_path = clips_dir.join(&candidate_name);
        if !candidate_path.exists() {
            fs::create_dir_all(&candidate_path)?;
            return Ok((candidate_name, candidate_path));
        }
    }

    Err(AppError::Other(format!(
        "Unable to allocate unique match directory for {base_name}"
    )))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde_json::json;

    use super::*;
    use crate::config::CaptureMode;
    use crate::library::list_matches;
    use crate::obs_controller::ObsAudioDevices;

    struct MockObsClient {
        now_ms: Arc<AtomicI64>,
        recording: AtomicBool,
        start_calls: AtomicUsize,
        stop_calls: AtomicUsize,
        stop_paths: Mutex<VecDeque<PathBuf>>,
        stats_queue: Mutex<VecDeque<ObsStats>>,
    }

    impl MockObsClient {
        fn new(now_ms: Arc<AtomicI64>, stop_paths: Vec<PathBuf>) -> Self {
            Self {
                now_ms,
                recording: AtomicBool::new(false),
                start_calls: AtomicUsize::new(0),
                stop_calls: AtomicUsize::new(0),
                stop_paths: Mutex::new(VecDeque::from(stop_paths)),
                stats_queue: Mutex::new(VecDeque::new()),
            }
        }

        fn set_stats_responses(&self, responses: Vec<ObsStats>) {
            *self.stats_queue.lock().unwrap() = VecDeque::from(responses);
        }

        fn start_count(&self) -> usize {
            self.start_calls.load(Ordering::SeqCst)
        }

        fn stop_count(&self) -> usize {
            self.stop_calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl ObsClient for MockObsClient {
        async fn set_record_directory(&self, _dir: &Path) -> Result<(), AppError> {
            Ok(())
        }

        async fn set_mic_muted(&self, _muted: bool) -> Result<(), AppError> {
            Ok(())
        }

        async fn start_record(&self) -> Result<i64, AppError> {
            self.start_calls.fetch_add(1, Ordering::SeqCst);
            self.recording.store(true, Ordering::SeqCst);
            Ok(self.now_ms.load(Ordering::SeqCst))
        }

        async fn stop_record(&self) -> Result<PathBuf, AppError> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            self.recording.store(false, Ordering::SeqCst);
            self.stop_paths
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| AppError::Obs("MockObsClient has no queued cache path".to_string()))
        }

        async fn is_recording(&self) -> Result<bool, AppError> {
            Ok(self.recording.load(Ordering::SeqCst))
        }

        async fn current_scene_collection(&self) -> Result<String, AppError> {
            Ok("PUBGAutoRec".to_string())
        }

        async fn list_audio_devices(&self) -> Result<ObsAudioDevices, AppError> {
            Ok(ObsAudioDevices::default())
        }

        async fn set_audio_device(
            &self,
            _input_name: &str,
            _device_id: &str,
        ) -> Result<(), AppError> {
            Ok(())
        }

        async fn apply_capture_mode(
            &self,
            _mode: CaptureMode,
            _is_hybrid_laptop: bool,
        ) -> Result<(), AppError> {
            Ok(())
        }

        async fn discover_pubg_window(
            &self,
            _input_name: &str,
        ) -> Result<Option<String>, AppError> {
            Ok(None)
        }

        async fn sync_pubg_window_target(
            &self,
            _window_id: &str,
            _has_pubg_audio_track: bool,
        ) -> Result<(), AppError> {
            Ok(())
        }

        async fn discover_primary_monitor_id(&self) -> Result<Option<String>, AppError> {
            Ok(None)
        }

        async fn sync_display_capture_monitor(
            &self,
            _monitor_id: &str,
            _is_hybrid_laptop: bool,
        ) -> Result<(), AppError> {
            Ok(())
        }

        async fn get_stats(&self) -> Result<ObsStats, AppError> {
            if let Some(stats) = self.stats_queue.lock().unwrap().pop_front() {
                return Ok(stats);
            }
            Ok(ObsStats {
                active_fps: 60.0,
                avg_frame_render_ms: 1.0,
                render_skipped_frames: 0,
                render_total_frames: 0,
                output_skipped_frames: 0,
                output_total_frames: 0,
                cpu_usage: 1.0,
            })
        }
    }

    #[derive(Clone)]
    enum RoughCutBehavior {
        /// Write valid non-empty bytes for every clip.
        AlwaysSucceed,
        /// Succeed for `clip_01.mp4`, return `Err` for `clip_02.mp4`.
        FailOnClip(String),
        /// Succeed for `clip_01.mp4`, write 0-byte file and return `Ok` for `clip_02.mp4`.
        ZeroBytesOnClip(String),
    }

    struct MockSystemEnv {
        now_ms: Arc<AtomicI64>,
        pubg_running: AtomicBool,
        probed_duration_sec: Mutex<f64>,
        probed_audio_streams: Mutex<u8>,
        probe_fail_remaining: AtomicUsize,
        probe_attempts: AtomicUsize,
        sleep_calls: AtomicUsize,
        scripted_file_sizes: Mutex<VecDeque<Option<u64>>>,
        pubg_settings_ini: Mutex<Option<PathBuf>>,
        behavior: Mutex<RoughCutBehavior>,
        rough_cut_calls: Mutex<Vec<(PathBuf, f64, f64, PathBuf)>>,
    }

    impl MockSystemEnv {
        fn new(now_ms: Arc<AtomicI64>, pubg_running: bool, probed_duration_sec: f64) -> Self {
            Self {
                now_ms,
                pubg_running: AtomicBool::new(pubg_running),
                probed_duration_sec: Mutex::new(probed_duration_sec),
                probed_audio_streams: Mutex::new(3),
                probe_fail_remaining: AtomicUsize::new(0),
                probe_attempts: AtomicUsize::new(0),
                sleep_calls: AtomicUsize::new(0),
                scripted_file_sizes: Mutex::new(VecDeque::new()),
                pubg_settings_ini: Mutex::new(None),
                behavior: Mutex::new(RoughCutBehavior::AlwaysSucceed),
                rough_cut_calls: Mutex::new(Vec::new()),
            }
        }

        fn advance_ms(&self, delta_ms: i64) {
            self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
        }

        fn set_pubg_running(&self, running: bool) {
            self.pubg_running.store(running, Ordering::SeqCst);
        }

        fn set_probed_duration(&self, sec: f64) {
            *self.probed_duration_sec.lock().unwrap() = sec;
        }

        fn set_probed_audio_streams(&self, count: u8) {
            *self.probed_audio_streams.lock().unwrap() = count;
        }

        fn set_probe_failures(&self, count: usize) {
            self.probe_fail_remaining.store(count, Ordering::SeqCst);
        }

        fn probe_attempt_count(&self) -> usize {
            self.probe_attempts.load(Ordering::SeqCst)
        }

        fn set_scripted_file_sizes(&self, sizes: Vec<Option<u64>>) {
            *self.scripted_file_sizes.lock().unwrap() = VecDeque::from(sizes);
        }

        fn set_pubg_settings_ini(&self, path: Option<PathBuf>) {
            *self.pubg_settings_ini.lock().unwrap() = path;
        }

        fn set_behavior(&self, behavior: RoughCutBehavior) {
            *self.behavior.lock().unwrap() = behavior;
        }

        fn rough_cut_count(&self) -> usize {
            self.rough_cut_calls.lock().unwrap().len()
        }
    }

    #[async_trait::async_trait]
    impl SystemEnv for MockSystemEnv {
        fn now_utc_ms(&self) -> i64 {
            self.now_ms.load(Ordering::SeqCst)
        }

        fn is_pubg_running(&self) -> bool {
            self.pubg_running.load(Ordering::SeqCst)
        }

        async fn probe_media_streams(&self, _path: &Path) -> Result<MediaInfo, AppError> {
            self.probe_attempts.fetch_add(1, Ordering::SeqCst);
            let remaining = self.probe_fail_remaining.load(Ordering::SeqCst);
            if remaining > 0 {
                self.probe_fail_remaining.fetch_sub(1, Ordering::SeqCst);
                return Err(AppError::Ffmpeg(
                    "moov atom not found (simulated OBS finalizing MP4)".to_string(),
                ));
            }
            Ok(MediaInfo {
                duration_sec: *self.probed_duration_sec.lock().unwrap(),
                audio_stream_count: *self.probed_audio_streams.lock().unwrap(),
            })
        }

        async fn rough_cut(
            &self,
            input: &Path,
            start: f64,
            end: f64,
            output: &Path,
        ) -> Result<(), AppError> {
            self.rough_cut_calls.lock().unwrap().push((
                input.to_path_buf(),
                start,
                end,
                output.to_path_buf(),
            ));

            let file_name = output
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();

            let behavior = self.behavior.lock().unwrap().clone();
            match behavior {
                RoughCutBehavior::AlwaysSucceed => {
                    fs::write(output, b"valid-mp4-rough-cut-bytes")?;
                    Ok(())
                }
                RoughCutBehavior::FailOnClip(ref target) if file_name == target => Err(
                    AppError::Ffmpeg(format!("simulated ffmpeg failure on {target}")),
                ),
                RoughCutBehavior::ZeroBytesOnClip(ref target) if file_name == target => {
                    fs::write(output, b"")?;
                    Ok(())
                }
                _ => {
                    fs::write(output, b"valid-mp4-rough-cut-bytes")?;
                    Ok(())
                }
            }
        }

        async fn sleep_ms(&self, _ms: u64) {
            self.sleep_calls.fetch_add(1, Ordering::SeqCst);
        }

        fn file_size(&self, path: &Path) -> Option<u64> {
            if let Some(scripted) = self.scripted_file_sizes.lock().unwrap().pop_front() {
                return scripted;
            }
            fs::metadata(path).ok().map(|m| m.len())
        }

        fn pubg_settings_ini_path(&self) -> Option<PathBuf> {
            self.pubg_settings_ini.lock().unwrap().clone()
        }
    }

    fn make_queue(paths: &ResolvedPaths, now_ms: i64) -> Arc<StdMutex<RoughCutQueueStore>> {
        Arc::new(StdMutex::new(RoughCutQueueStore::load_and_recover(
            &paths.cache_dir,
            now_ms,
        )))
    }

    fn write_ue4_json(path: &Path, json_str: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut buf = Vec::new();
        let len = (json_str.len() + 1) as u32;
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(json_str.as_bytes());
        buf.push(0);
        fs::write(path, buf).unwrap();
    }

    fn write_demo_fixture(
        demo_dir: &Path,
        match_id: &str,
        started_at_ms: i64,
        length_ms: i64,
        is_live: bool,
        kills_at_ms: &[(i64, &str, &str)],
    ) {
        fs::create_dir_all(demo_dir.join("events")).unwrap();
        let info = json!({
            "FriendlyName": match_id,
            "Timestamp": started_at_ms,
            "LengthInMS": length_ms,
            "bIsLive": is_live,
            "bIncomplete": false,
            "MapName": "Baltic_Main",
            "Mode": "squad-fpp",
            "RecordUserNickName": "PlayerA",
            "bAllDeadOrWin": false
        });
        write_ue4_json(&demo_dir.join("PUBG.replayinfo"), &info.to_string());

        for (idx, (time_ms, killer, victim)) in kills_at_ms.iter().enumerate() {
            let payload = json!({
                "killerNetId": format!("id_k_{idx}"),
                "killerName": killer,
                "victimNetId": format!("id_v_{idx}"),
                "victimName": victim
            });
            let encoded = STANDARD.encode(payload.to_string().as_bytes());
            let outer = json!({
                "id": format!("kill{idx}"),
                "group": "kill",
                "time1": *time_ms,
                "time2": *time_ms,
                "data": encoded
            });
            write_ue4_json(
                &demo_dir.join("events").join(format!("kill{idx}")),
                &outer.to_string(),
            );
        }
    }

    fn drain_events(rx: &mut broadcast::Receiver<RecorderEvent>) -> Vec<RecorderEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = rx.try_recv() {
            out.push(evt);
        }
        out
    }

    fn make_test_paths(root: &Path) -> ResolvedPaths {
        let cache_dir = root.join("cache");
        let clips_dir = root.join("clips");
        let export_dir = root.join("exports");
        let demos_dir = root.join("demos");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&clips_dir).unwrap();
        fs::create_dir_all(&export_dir).unwrap();
        fs::create_dir_all(&demos_dir).unwrap();
        ResolvedPaths {
            app_root: root.to_path_buf(),
            cache_dir,
            clips_dir,
            export_dir,
            plugins_dir: root.join("plugins"),
            demos_dir: Some(demos_dir),
            watermark_image: None,
        }
    }

    #[tokio::test]
    async fn failed_or_zero_byte_rough_cut_never_deletes_cache_file() {
        // Case A: FFmpeg returns Err on clip_02.mp4 -> cache MUST survive & Error emitted.
        {
            let tmp = tempfile::tempdir().unwrap();
            let paths = make_test_paths(tmp.path());
            let cache_file = paths.cache_dir.join("match_fail.mp4");
            fs::write(&cache_file, b"original-full-match-cache").unwrap();

            let clock = Arc::new(AtomicI64::new(1_000_000));
            let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
            let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 600.0));
            env.set_behavior(RoughCutBehavior::FailOnClip("clip_02.mp4".to_string()));
            let queue = make_queue(&paths, 1_000_000);

            let (tx, mut rx) = broadcast::channel(128);
            let mut coord = RecorderCoordinator::new(
                obs,
                env,
                AppConfig::default(),
                paths.clone(),
                queue.clone(),
                tx,
            );

            // Tick 1: starts recording at t=1000s.
            coord.tick().await.unwrap();
            assert!(matches!(
                coord.current_obs_state(),
                ObsConnectionState::Recording {
                    started_at_utc_ms: 1_000_000
                }
            ));

            // Write a Ready Demo with 2 separate kills (100s and 250s -> clip_01 and clip_02).
            let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_fail");
            write_demo_fixture(
                &demo_dir,
                "match_fail",
                1_050_000,
                400_000,
                false,
                &[
                    (100_000, "PlayerA", "Enemy1"),
                    (250_000, "PlayerA", "Enemy2"),
                ],
            );

            clock.store(1_460_000, Ordering::SeqCst);
            coord.tick().await.unwrap();

            assert!(
                cache_file.exists(),
                "Cache file MUST be preserved when FFmpeg fails mid-batch"
            );
            let events = drain_events(&mut rx);
            assert!(
                events.iter().any(|e| matches!(e, RecorderEvent::Error(_))),
                "Expected RecorderEvent::Error when clip_02 fails"
            );
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))),
                "Should not emit MatchProcessed for a failed batch"
            );
            let jobs = queue.lock().unwrap().list();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].phase, RoughCutPhase::Failed);
            assert_eq!(jobs[0].completed_clips, 1);
            assert_eq!(jobs[0].total_clips, 2);
        }

        // Case B: FFmpeg writes 0 bytes for clip_02.mp4 -> cache MUST survive & Error emitted.
        {
            let tmp = tempfile::tempdir().unwrap();
            let paths = make_test_paths(tmp.path());
            let cache_file = paths.cache_dir.join("match_zero_byte.mp4");
            fs::write(&cache_file, b"original-full-match-cache").unwrap();

            let clock = Arc::new(AtomicI64::new(1_000_000));
            let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
            let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 600.0));
            env.set_behavior(RoughCutBehavior::ZeroBytesOnClip("clip_02.mp4".to_string()));
            let queue = make_queue(&paths, 1_000_000);

            let (tx, mut rx) = broadcast::channel(128);
            let mut coord =
                RecorderCoordinator::new(obs, env, AppConfig::default(), paths.clone(), queue, tx);

            coord.tick().await.unwrap();

            let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_zero_byte");
            write_demo_fixture(
                &demo_dir,
                "match_zero_byte",
                1_050_000,
                400_000,
                false,
                &[
                    (100_000, "PlayerA", "Enemy1"),
                    (250_000, "PlayerA", "Enemy2"),
                ],
            );

            clock.store(1_460_000, Ordering::SeqCst);
            coord.tick().await.unwrap();

            assert!(
                cache_file.exists(),
                "Cache file MUST be preserved when a produced clip is 0 bytes"
            );
            let events = drain_events(&mut rx);
            assert!(
                events.iter().any(|e| matches!(e, RecorderEvent::Error(_))),
                "Expected RecorderEvent::Error when clip_02 is 0 bytes"
            );
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))),
                "Should not emit MatchProcessed for a 0-byte clip batch"
            );
        }
    }

    #[tokio::test]
    async fn out_of_range_clock_skew_keeps_cache_file_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("match_skew.mp4");
        fs::write(&cache_file, b"skewed-recording-cache").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        // Probed video duration is only 60s, while Demo event lands at video_sec = 300s.
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 60.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs,
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        coord.tick().await.unwrap();

        let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_skew");
        write_demo_fixture(
            &demo_dir,
            "match_skew",
            1_100_000,
            400_000,
            false,
            &[(200_000, "PlayerA", "EnemyFar")],
        );

        clock.store(1_510_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(
            cache_file.exists(),
            "Cache file MUST stay intact when events map outside probed video duration"
        );
        assert_eq!(env.rough_cut_count(), 0);
        assert!(list_matches(&paths.clips_dir).unwrap().is_empty());

        let events = drain_events(&mut rx);
        assert!(
            events.iter().any(|e| matches!(e, RecorderEvent::Error(_))),
            "Expected RecorderEvent::Error on out-of-range clock skew"
        );
        assert_eq!(queue.lock().unwrap().list()[0].phase, RoughCutPhase::Failed);
    }

    #[tokio::test]
    async fn partial_out_of_range_events_preserve_cache_file() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("match_partial_skew.mp4");
        fs::write(&cache_file, b"partial-skew-recording-cache").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        // Probed video duration is 200s: kill 1 lands at video_sec=100s (in range),
        // kill 2 lands at video_sec=350s (out of range).
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 200.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs,
            env,
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        coord.tick().await.unwrap();

        let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_partial_skew");
        write_demo_fixture(
            &demo_dir,
            "match_partial_skew",
            1_050_000,
            400_000,
            false,
            &[
                (50_000, "PlayerA", "InRangeEnemy"),
                (300_000, "PlayerA", "OutOfRangeEnemy"),
            ],
        );

        clock.store(1_460_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(
            cache_file.exists(),
            "Cache file MUST stay intact when any event is out of range (incomplete clips)"
        );
        let events = drain_events(&mut rx);
        assert!(
            events.iter().any(|e| matches!(e, RecorderEvent::Error(_))),
            "Expected RecorderEvent::Error when some events fall outside cache video duration"
        );
        assert_eq!(queue.lock().unwrap().list()[0].phase, RoughCutPhase::Failed);
    }

    #[tokio::test]
    async fn preserves_pre_br_tdm_f8_marks_as_manual_match_before_deleting_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("tdm_then_br.mp4");
        fs::write(&cache_file, b"combined-tdm-and-br-recording").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        // Full segment covers t=1000s..2120s (1120s).
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 1120.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env,
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        // Tick 1: PUBG running -> starts recording at t=1000s.
        coord.tick().await.unwrap();
        assert_eq!(obs.start_count(), 1);

        // User presses F8 during TDM warm-up at t=1120s.
        clock.store(1_120_000, Ordering::SeqCst);
        coord.register_manual_mark();

        // BR Demo finishes covering [1500s, 2100s] with 1 kill at 100s into the match (t=1600s).
        let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_erangel_1");
        write_demo_fixture(
            &demo_dir,
            "match_erangel_1",
            1_500_000,
            600_000,
            false,
            &[(100_000, "PlayerA", "EnemyB")],
        );

        clock.store(2_105_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        // Both *_Manual_0K and *_Erangel_1K folders must exist and contain valid clips + events.json.
        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(
            matches.len(),
            2,
            "Expected both Manual and BR match folders"
        );

        let manual = matches
            .iter()
            .find(|m| m.folder_name.ends_with("_Manual_0K"))
            .expect("Expected *_Manual_0K match folder for pre-BR TDM F8 mark");
        assert_eq!(manual.map_name, "Manual");
        assert_eq!(manual.clips.len(), 1);
        assert_eq!(manual.clips[0].events[0].event_type, EventType::Manual);
        assert_eq!(manual.clips[0].audio_track_count, 3);
        let manual_clip_path = paths
            .clips_dir
            .join(&manual.folder_name)
            .join(&manual.clips[0].file);
        assert!(fs::metadata(&manual_clip_path).unwrap().len() > 0);

        let br = matches
            .iter()
            .find(|m| m.folder_name.ends_with("_Erangel_1K"))
            .expect("Expected *_Erangel_1K match folder for BR Demo");
        assert_eq!(br.map_name, "Erangel");
        assert_eq!(br.kills, 1);
        assert_eq!(br.clips.len(), 1);
        assert_eq!(br.clips[0].events[0].event_type, EventType::Kill);
        assert_eq!(br.clips[0].audio_track_count, 3);
        let br_clip_path = paths
            .clips_dir
            .join(&br.folder_name)
            .join(&br.clips[0].file);
        assert!(fs::metadata(&br_clip_path).unwrap().len() > 0);

        // Cache deleted ONLY after both batches verified.
        assert!(
            !cache_file.exists(),
            "Cache file should be deleted after both Manual and BR batches verify"
        );

        // OBS stopped the finished segment and immediately restarted for the next match.
        assert_eq!(obs.stop_count(), 1);
        assert_eq!(obs.start_count(), 2);

        // Verify event order: ManualMarkAdded, MatchProcessed(Manual), MatchProcessed(Erangel), no Error.
        let events = drain_events(&mut rx);
        assert!(events.iter().any(|e| matches!(
            e,
            RecorderEvent::ManualMarkAdded {
                timestamp_ms: 1_120_000
            }
        )));
        let processed_maps: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                RecorderEvent::MatchProcessed(m) => Some(m.map_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(processed_maps, vec!["Manual", "Erangel"]);
        assert!(!events.iter().any(|e| matches!(e, RecorderEvent::Error(_))));
        let jobs = queue.lock().unwrap().list();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].phase, RoughCutPhase::Completed);
        assert_eq!(jobs[0].completed_clips, 2);
        assert_eq!(jobs[0].total_clips, 2);
    }

    #[tokio::test]
    async fn rotates_recording_after_max_cache_segment_min_and_warns_after_15min_no_demo() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("long_segment.mp4");
        fs::write(&cache_file, b"46-min-long-cache-segment").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 46.0 * 60.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env,
            AppConfig::default(), // max_cache_segment_min = 45
            paths.clone(),
            queue,
            tx,
        );

        // T+0m: start recording.
        coord.tick().await.unwrap();
        assert_eq!(obs.start_count(), 1);
        drain_events(&mut rx);

        // T+14m: no warning yet.
        clock.store(1_000_000 + 14 * 60 * 1000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(
            drain_events(&mut rx)
                .iter()
                .all(|e| !matches!(e, RecorderEvent::Warning(_))),
            "Should not warn before 15 minutes"
        );

        // T+16m: emit ONE warning reminding user to confirm PUBG Replay is enabled.
        clock.store(1_000_000 + 16 * 60 * 1000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        let warn_events: Vec<String> = drain_events(&mut rx)
            .into_iter()
            .filter_map(|e| match e {
                RecorderEvent::Warning(msg) => Some(msg),
                _ => None,
            })
            .collect();
        assert_eq!(warn_events.len(), 1);
        assert!(
            warn_events[0].contains("回放") && warn_events[0].contains("PUBG"),
            "Warning should mention PUBG Replay setting: {}",
            warn_events[0]
        );

        // T+20m: warning must NOT repeat in the same session.
        clock.store(1_000_000 + 20 * 60 * 1000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(
            drain_events(&mut rx)
                .iter()
                .all(|e| !matches!(e, RecorderEvent::Warning(_))),
            "15-minute no-Demo warning should fire at most once per PUBG session"
        );

        // T+25m: user presses F8 during long TDM/lobby session.
        clock.store(1_000_000 + 25 * 60 * 1000, Ordering::SeqCst);
        coord.register_manual_mark();

        // T+46m: exceeds max_cache_segment_min (45m) -> StopRecord + Manual rough-cut + cache delete + immediate StartRecord!
        let rotate_ts = 1_000_000 + 46 * 60 * 1000;
        clock.store(rotate_ts, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert_eq!(obs.stop_count(), 1);
        assert_eq!(obs.start_count(), 2);
        assert_eq!(
            coord.current_obs_state(),
            ObsConnectionState::Recording {
                started_at_utc_ms: rotate_ts
            }
        );

        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].folder_name.ends_with("_Manual_0K"));
        assert_eq!(matches[0].clips.len(), 1);
        assert!(
            !cache_file.exists(),
            "Old cache segment should be deleted after verified Manual cut"
        );
    }

    #[tokio::test]
    async fn zero_event_match_respects_delete_zero_event_cache_flag() {
        // Case A: delete_zero_event_cache = true -> cache deleted & no empty match dir.
        {
            let tmp = tempfile::tempdir().unwrap();
            let paths = make_test_paths(tmp.path());
            let cache_file = paths.cache_dir.join("zero_event_delete.mp4");
            fs::write(&cache_file, b"quiet-match-cache").unwrap();

            let clock = Arc::new(AtomicI64::new(1_000_000));
            let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
            let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 400.0));
            let queue = make_queue(&paths, 1_000_000);
            let cfg = AppConfig {
                delete_zero_event_cache: true,
                ..AppConfig::default()
            };

            let (tx, mut rx) = broadcast::channel(128);
            let mut coord = RecorderCoordinator::new(obs, env, cfg, paths.clone(), queue, tx);

            coord.tick().await.unwrap();

            // Demo has only unrelated players' kill -> 0 self events.
            let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_quiet_1");
            write_demo_fixture(
                &demo_dir,
                "match_quiet_1",
                1_020_000,
                300_000,
                false,
                &[(90_000, "OtherA", "OtherB")],
            );

            clock.store(1_350_000, Ordering::SeqCst);
            coord.tick().await.unwrap();

            assert!(
                !cache_file.exists(),
                "Zero-event cache should be deleted when flag is true"
            );
            assert!(list_subdirs_sorted(&paths.clips_dir).is_empty());
            assert!(!drain_events(&mut rx)
                .iter()
                .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))));
        }

        // Case B: delete_zero_event_cache = false -> cache preserved & no empty match dir.
        {
            let tmp = tempfile::tempdir().unwrap();
            let paths = make_test_paths(tmp.path());
            let cache_file = paths.cache_dir.join("zero_event_keep.mp4");
            fs::write(&cache_file, b"quiet-match-cache").unwrap();

            let clock = Arc::new(AtomicI64::new(1_000_000));
            let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
            let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 400.0));
            let queue = make_queue(&paths, 1_000_000);
            let cfg = AppConfig {
                delete_zero_event_cache: false,
                ..AppConfig::default()
            };

            let (tx, mut rx) = broadcast::channel(128);
            let mut coord = RecorderCoordinator::new(obs, env, cfg, paths.clone(), queue, tx);

            coord.tick().await.unwrap();

            let demo_dir = paths.demos_dir.as_ref().unwrap().join("match_quiet_2");
            write_demo_fixture(
                &demo_dir,
                "match_quiet_2",
                1_020_000,
                300_000,
                false,
                &[(90_000, "OtherA", "OtherB")],
            );

            clock.store(1_350_000, Ordering::SeqCst);
            coord.tick().await.unwrap();

            assert!(
                cache_file.exists(),
                "Zero-event cache should be kept when flag is false"
            );
            assert!(list_subdirs_sorted(&paths.clips_dir).is_empty());
            assert!(!drain_events(&mut rx)
                .iter()
                .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))));
        }
    }

    #[tokio::test]
    async fn game_exit_preserves_tail_f8_marks_as_manual_match_and_resets_session() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let tail_cache = paths.cache_dir.join("tail_f8.mp4");
        let empty_cache = paths.cache_dir.join("second_session_empty.mp4");
        fs::write(&tail_cache, b"tail-session-with-f8").unwrap();
        fs::write(&empty_cache, b"second-session-no-events").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(
            clock.clone(),
            vec![tail_cache.clone(), empty_cache.clone()],
        ));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 180.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue,
            tx,
        );

        // Session 1: PUBG starts, user records a tail F8 mark, then exits PUBG.
        coord.tick().await.unwrap();
        assert_eq!(obs.start_count(), 1);
        assert!(coord.is_pubg_running());

        clock.store(1_060_000, Ordering::SeqCst);
        coord.register_manual_mark();

        clock.store(1_120_000, Ordering::SeqCst);
        env.set_pubg_running(false);
        coord.tick().await.unwrap();

        assert_eq!(obs.stop_count(), 1);
        assert_eq!(
            obs.start_count(),
            1,
            "Should NOT restart OBS after PUBG exits"
        );
        assert_eq!(coord.current_obs_state(), ObsConnectionState::Idle);
        assert!(!coord.is_pubg_running());
        assert!(
            coord.has_active_rough_cuts(),
            "Tail recording should stay parked during 15s grace period"
        );
        assert!(
            tail_cache.exists(),
            "Tail cache must remain parked until 15s grace period elapses"
        );

        // Advance past the 15s tail Demo grace window -> falls back to finalize_manual_segment.
        clock.store(1_120_000 + TAIL_DEMO_GRACE_MS, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(
            !tail_cache.exists(),
            "Tail cache should be deleted after verified Manual cut"
        );
        assert!(!coord.has_active_rough_cuts());

        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].folder_name.ends_with("_Manual_0K"));
        assert_eq!(matches[0].clips.len(), 1);

        let events = drain_events(&mut rx);
        assert!(events
            .iter()
            .any(|e| matches!(e, RecorderEvent::MatchProcessed(m) if m.map_name == "Manual")));

        // Session 2: PUBG relaunches later; session timers were reset so no immediate 15-min warning.
        clock.store(5_000_000, Ordering::SeqCst);
        env.set_pubg_running(true);
        coord.tick().await.unwrap();
        assert_eq!(obs.start_count(), 2);
        assert!(drain_events(&mut rx)
            .iter()
            .all(|e| !matches!(e, RecorderEvent::Warning(_))));

        // Exit Session 2 with zero marks -> parked for 15s, then cleaned per delete_zero_event_cache.
        clock.store(5_060_000, Ordering::SeqCst);
        env.set_pubg_running(false);
        coord.tick().await.unwrap();
        assert_eq!(obs.stop_count(), 2);
        assert!(empty_cache.exists());

        clock.store(5_060_000 + TAIL_DEMO_GRACE_MS, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(!empty_cache.exists());
    }

    #[tokio::test]
    async fn snapshots_existing_demos_at_startup_and_retries_not_ready_demos() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let demos_dir = paths.demos_dir.clone().unwrap();

        // Historical Demo created BEFORE RecorderCoordinator::new -> MUST be ignored forever.
        let historical_demo = demos_dir.join("00_historical_match");
        write_demo_fixture(
            &historical_demo,
            "historical",
            500_000,
            300_000,
            false,
            &[(100_000, "PlayerA", "OldEnemy")],
        );

        let cache_file = paths.cache_dir.join("later_ready.mp4");
        fs::write(&cache_file, b"cache-for-later-ready-demo").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 500.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env,
            AppConfig::default(),
            paths.clone(),
            queue,
            tx,
        );

        // Tick 1: starts recording; historical Demo is completely ignored.
        coord.tick().await.unwrap();
        assert_eq!(obs.stop_count(), 0);
        assert!(list_matches(&paths.clips_dir).unwrap().is_empty());

        // Broken non-live Demo (bIsLive=false, LengthInMS=0): stays NotReady for 10 ticks -> skipped with Warning on 10th retry.
        let broken_demo = demos_dir.join("01_broken_non_live");
        write_demo_fixture(&broken_demo, "broken", 1_010_000, 0, false, &[]);

        for i in 1..10 {
            clock.store(1_000_000 + i * 2_000, Ordering::SeqCst);
            coord.tick().await.unwrap();
            assert!(
                drain_events(&mut rx)
                    .iter()
                    .all(|e| !matches!(e, RecorderEvent::Warning(_))),
                "Should not give up on non-live retry {i} before reaching 10"
            );
        }

        // 10th retry emits Warning and marks broken_demo seen.
        clock.store(1_020_000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(
            drain_events(&mut rx)
                .iter()
                .any(|e| matches!(e, RecorderEvent::Warning(_))),
            "Expected Warning after 10 non-live NotReady retries"
        );
        assert_eq!(obs.stop_count(), 0);

        // Live match Demo (bIsLive=true) while PUBG runs: MUST NOT be blacklisted even after 15 ticks (> 10),
        // and MUST process cleanly once PUBG finishes the match and sets bIsLive=false.
        let live_demo = demos_dir.join("02_live_match");
        write_demo_fixture(&live_demo, "live_match", 1_050_000, 0, true, &[]);
        for i in 1..=15 {
            clock.store(1_050_000 + i * 2_000, Ordering::SeqCst);
            coord.tick().await.unwrap();
            assert!(
                drain_events(&mut rx)
                    .iter()
                    .all(|e| !matches!(e, RecorderEvent::Warning(_))),
                "Live demo must not emit skip warning on tick {i} while PUBG is running"
            );
        }
        assert_eq!(obs.stop_count(), 0);

        write_demo_fixture(
            &live_demo,
            "live_match",
            1_050_000,
            300_000,
            false,
            &[(100_000, "PlayerA", "DelayedEnemy")],
        );
        clock.store(1_360_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert_eq!(obs.stop_count(), 1);
        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].match_id, "live_match");
        assert!(!cache_file.exists());
    }

    #[tokio::test]
    async fn abandoned_live_demo_skips_with_warning_after_pubg_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let demos_dir = paths.demos_dir.clone().unwrap();
        let cache_file = paths.cache_dir.join("crashed_match.mp4");
        fs::write(&cache_file, b"cache-before-pubg-crash").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 300.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue,
            tx,
        );

        // Start session and create a live demo while PUBG is running.
        coord.tick().await.unwrap();
        let abandoned_demo = demos_dir.join("01_abandoned_live");
        write_demo_fixture(&abandoned_demo, "abandoned", 1_010_000, 0, true, &[]);

        // Runs 12 ticks live while PUBG is running -> zero warnings, not blacklisted.
        for i in 1..=12 {
            clock.store(1_010_000 + i * 2_000, Ordering::SeqCst);
            coord.tick().await.unwrap();
        }
        assert!(
            drain_events(&mut rx)
                .iter()
                .all(|e| !matches!(e, RecorderEvent::Warning(_))),
            "Active live demo should never warn while PUBG is running"
        );

        // PUBG crashes/exits leaving bIsLive=true behind.
        env.set_pubg_running(false);
        for i in 1..10 {
            clock.store(1_040_000 + i * 2_000, Ordering::SeqCst);
            coord.tick().await.unwrap();
            assert!(
                drain_events(&mut rx)
                    .iter()
                    .all(|e| !matches!(e, RecorderEvent::Warning(_))),
                "Abandoned live demo should wait up to 10 retries after PUBG exits (tick {i})"
            );
        }

        // 10th tick after PUBG exit skips the abandoned live demo with a Warning.
        clock.store(1_060_000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(
            drain_events(&mut rx)
                .iter()
                .any(|e| matches!(e, RecorderEvent::Warning(_))),
            "Abandoned live demo must emit Warning and be marked seen after 10 retries when !pubg_running"
        );

        // Subsequent tick emits no further warning.
        clock.store(1_062_000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(
            drain_events(&mut rx)
                .iter()
                .all(|e| !matches!(e, RecorderEvent::Warning(_))),
            "Abandoned live demo should not warn again once marked seen"
        );
    }

    #[tokio::test]
    async fn toggle_manual_recording_and_update_config_respect_cache_retention() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("manual_toggle.mp4");
        fs::write(&cache_file, b"manual-toggle-recording").unwrap();

        let clock = Arc::new(AtomicI64::new(2_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), false, 120.0));
        env.set_probed_duration(120.0);
        let queue = make_queue(&paths, 2_000_000);

        let (tx, _rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env,
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        // Disable cache deletion via update_config and also verify queue switches cache_dir cleanly.
        let alt_cache_dir = tmp.path().join("cache_v2");
        fs::create_dir_all(&alt_cache_dir).unwrap();
        let mut updated_paths = paths.clone();
        updated_paths.cache_dir = alt_cache_dir.clone();
        let updated_cfg = AppConfig {
            delete_cache_after_rough_cut: false,
            ..AppConfig::default()
        };
        coord.update_config(updated_cfg, updated_paths);
        assert_eq!(queue.lock().unwrap().cache_dir(), alt_cache_dir.as_path());

        // Start manually without PUBG running.
        coord.toggle_manual_recording().await.unwrap();
        assert_eq!(
            coord.current_obs_state(),
            ObsConnectionState::Recording {
                started_at_utc_ms: 2_000_000
            }
        );

        clock.store(2_045_000, Ordering::SeqCst);
        coord.register_manual_mark();

        // Stop manually -> cuts *_Manual_0K and preserves cache because delete_cache_after_rough_cut=false.
        clock.store(2_100_000, Ordering::SeqCst);
        coord.toggle_manual_recording().await.unwrap();

        assert_eq!(coord.current_obs_state(), ObsConnectionState::Idle);
        assert!(
            cache_file.exists(),
            "Cache should be retained when delete_cache_after_rough_cut == false"
        );
        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].folder_name.ends_with("_Manual_0K"));
    }

    #[tokio::test]
    async fn waits_for_moov_finalization_and_pairs_late_demo_within_15s_tail_grace() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("late_demo_tail.mp4");
        fs::write(&cache_file, b"finalizing-mp4-bytes").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 120.0));
        env.set_probed_audio_streams(3);
        // Simulate OBS flushing bytes (growing size 100 -> 200 -> 200) and moov failing twice before attempt 3 succeeds.
        env.set_scripted_file_sizes(vec![Some(100), Some(200), Some(200), Some(200), Some(200)]);
        env.set_probe_failures(2);
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        // Tick 1: PUBG starts -> PubgStatusChanged(true) + OBS starts recording.
        coord.tick().await.unwrap();
        assert!(coord.is_pubg_running());
        assert_eq!(obs.start_count(), 1);

        // Tick 2: PUBG exits BEFORE Demo is Ready -> PubgStatusChanged(false) + parked in pending_tail_recording.
        clock.store(1_100_000, Ordering::SeqCst);
        env.set_pubg_running(false);
        coord.tick().await.unwrap();
        assert!(!coord.is_pubg_running());
        assert_eq!(obs.stop_count(), 1);
        assert_eq!(obs.start_count(), 1);
        assert!(coord.has_active_rough_cuts());
        assert!(cache_file.exists());

        // Tick 3: 5s after PUBG exit (within 15s grace), new Demo becomes Ready with 2 distinct kills.
        let demo_dir = paths.demos_dir.as_ref().unwrap().join("late_erangel");
        write_demo_fixture(
            &demo_dir,
            "late_erangel",
            1_005_000,
            95_000,
            false,
            &[(20_000, "PlayerA", "Enemy1"), (80_000, "PlayerA", "Enemy2")],
        );
        clock.store(1_105_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(!coord.has_active_rough_cuts());
        assert_eq!(
            env.probe_attempt_count(),
            3,
            "Expected 2 moov failures + 1 success"
        );
        assert!(
            !cache_file.exists(),
            "Cache should be deleted after verified late-Demo cut"
        );

        let events = drain_events(&mut rx);

        // Verify PubgStatusChanged(true) then PubgStatusChanged(false).
        let pubg_transitions: Vec<bool> = events
            .iter()
            .filter_map(|e| match e {
                RecorderEvent::PubgStatusChanged(running) => Some(*running),
                _ => None,
            })
            .collect();
        assert_eq!(pubg_transitions, vec![true, false]);

        // Verify RoughCutJobUpdated phase progression: Queued -> WaitingFile -> Parsing -> Cutting (0/2, 1/2, 2/2) -> Completed.
        let job_updates: Vec<(RoughCutPhase, u32, u32)> = events
            .iter()
            .filter_map(|e| match e {
                RecorderEvent::RoughCutJobUpdated(j) => {
                    Some((j.phase, j.completed_clips, j.total_clips))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            job_updates,
            vec![
                (RoughCutPhase::Queued, 0, 0),
                (RoughCutPhase::WaitingFile, 0, 0),
                (RoughCutPhase::Parsing, 0, 0),
                (RoughCutPhase::Cutting, 0, 2),
                (RoughCutPhase::Cutting, 1, 2),
                (RoughCutPhase::Cutting, 2, 2),
                (RoughCutPhase::Completed, 2, 2),
            ]
        );

        // Verify resulting MatchManifest clip metadata records 3 audio tracks and canonical labels.
        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].map_name, "Erangel");
        assert_eq!(matches[0].clips.len(), 2);
        for clip in &matches[0].clips {
            assert_eq!(clip.audio_track_count, 3);
            assert_eq!(
                clip.audio_track_labels,
                vec![
                    "full_mix".to_string(),
                    "desktop_only".to_string(),
                    "mic_only".to_string()
                ]
            );
        }

        let persisted = queue.lock().unwrap().list();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].phase, RoughCutPhase::Completed);
        assert_eq!(persisted[0].completed_clips, 2);
    }

    #[tokio::test]
    async fn post_exit_zero_demo_when_pubg_replay_disabled_records_reason_and_auto_fixes_ini() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("replay_off_match.mp4");
        fs::write(&cache_file, b"full-match-without-demo").unwrap();

        let ini_path = tmp.path().join("GameUserSettings.ini");
        fs::write(
            &ini_path,
            "[/Script/TslGame.TslGameUserSettings]\r\nbUseClientReplay=False\r\n",
        )
        .unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 300.0));
        env.set_pubg_settings_ini(Some(ini_path.clone()));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs,
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        // Tick 1: PUBG runs -> records.
        coord.tick().await.unwrap();

        // Tick 2: PUBG exits -> parked in 15s grace window.
        clock.store(1_100_000, Ordering::SeqCst);
        env.set_pubg_running(false);
        coord.tick().await.unwrap();

        // Tick 3: 10s later (< 15s) -> still parked, INI not touched yet.
        clock.store(1_110_000, Ordering::SeqCst);
        coord.tick().await.unwrap();
        assert!(fs::read_to_string(&ini_path)
            .unwrap()
            .contains("bUseClientReplay=False"));

        // Tick 4: 16s after exit (>= 15s) with 0 new Demos -> records Failed job, preserves cache, auto-fixes INI, emits alert.
        clock.store(1_116_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(
            cache_file.exists(),
            "Raw cache video MUST be preserved when PUBG Replay was disabled"
        );
        let updated_ini = fs::read_to_string(&ini_path).unwrap();
        assert!(
            updated_ini.contains("bUseClientReplay=True"),
            "Expected GameUserSettings.ini to be patched to bUseClientReplay=True, got: {updated_ini}"
        );

        let events = drain_events(&mut rx);
        let failed_job = events
            .iter()
            .find_map(|e| match e {
                RecorderEvent::RoughCutJobUpdated(j) if j.phase == RoughCutPhase::Failed => Some(j),
                _ => None,
            })
            .expect("Expected Failed RoughCutJobUpdated explaining PUBG Replay is disabled");
        assert!(
            failed_job.message.contains("PUBG 回放录制已关闭")
                && failed_job.message.contains("原片已保留在缓存目录"),
            "Unexpected failure message: {}",
            failed_job.message
        );

        let alert = events
            .iter()
            .find_map(|e| match e {
                RecorderEvent::PubgReplayCheckAlert(res) => Some(res),
                _ => None,
            })
            .expect("Expected PubgReplayCheckAlert after post-exit auto-fix");
        assert_eq!(alert.status, PubgReplayCheckStatus::AutoEnabled);

        // Retrying this failed replay-off job (no demo_dir & no manual marks) MUST refuse and preserve cache.
        let retry_res = coord.retry_rough_cut_job(&failed_job.job_id).await;
        assert!(retry_res.is_err());
        assert!(
            cache_file.exists(),
            "Cache must remain preserved after refusing unretryable replay-off job"
        );
    }

    #[tokio::test]
    async fn retry_rough_cut_job_recovers_failed_br_and_manual_jobs_and_validates_cache() {
        // Part 1: Failed BR Demo job persists -> reloaded across restart -> retry succeeds & cleans cache.
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("retry_br.mp4");
        fs::write(&cache_file, b"retryable-br-cache-bytes").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 600.0));
        env.set_probed_audio_streams(4);
        env.set_behavior(RoughCutBehavior::FailOnClip("clip_02.mp4".to_string()));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, _rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        coord.tick().await.unwrap();

        let demo_dir = paths.demos_dir.as_ref().unwrap().join("retry_match");
        write_demo_fixture(
            &demo_dir,
            "retry_match",
            1_050_000,
            400_000,
            false,
            &[
                (100_000, "PlayerA", "Enemy1"),
                (250_000, "PlayerA", "Enemy2"),
            ],
        );

        clock.store(1_460_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(cache_file.exists());
        let failed_id = {
            let jobs = queue.lock().unwrap().list();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].phase, RoughCutPhase::Failed);
            jobs[0].job_id.clone()
        };

        // Simulate app restart reloading persisted _rough_cut_queue.json into a fresh coordinator.
        let reloaded_queue = make_queue(&paths, 1_500_000);
        env.set_behavior(RoughCutBehavior::AlwaysSucceed);
        let (tx2, mut rx2) = broadcast::channel(128);
        let mut coord2 = RecorderCoordinator::new(
            obs,
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            reloaded_queue.clone(),
            tx2,
        );

        coord2.retry_rough_cut_job(&failed_id).await.unwrap();

        assert!(
            !cache_file.exists(),
            "Cache should be deleted once retried BR rough-cut succeeds"
        );
        let matches = list_matches(&paths.clips_dir).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].clips.len(), 2);
        assert_eq!(matches[0].clips[0].audio_track_count, 4);
        assert_eq!(
            matches[0].clips[0].audio_track_labels,
            vec![
                "full_mix".to_string(),
                "desktop_only".to_string(),
                "mic_only".to_string(),
                "game_only".to_string()
            ]
        );
        assert_eq!(
            reloaded_queue
                .lock()
                .unwrap()
                .get(&failed_id)
                .unwrap()
                .phase,
            RoughCutPhase::Completed
        );
        assert!(drain_events(&mut rx2)
            .iter()
            .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))));

        // Part 2: Retrying a manual job with F8 marks succeeds; missing cache returns Err.
        let manual_cache = paths.cache_dir.join("retry_manual.mp4");
        fs::write(&manual_cache, b"retryable-manual-bytes").unwrap();
        let manual_job = RoughCutJobRecord {
            job_id: "manual-retry-1".to_string(),
            label: "Manual".to_string(),
            map_name: "Manual".to_string(),
            phase: RoughCutPhase::Failed,
            completed_clips: 0,
            total_clips: 1,
            message: "上次粗剪中断，可点击重试".to_string(),
            cache_path: manual_cache.to_string_lossy().into_owned(),
            demo_dir: None,
            rec_start_ms: 2_000_000,
            manual_marks_ms: vec![2_040_000],
            created_at_ms: 2_000_000,
            updated_at_ms: 2_050_000,
        };
        reloaded_queue.lock().unwrap().upsert(manual_job).unwrap();

        coord2.retry_rough_cut_job("manual-retry-1").await.unwrap();
        assert!(!manual_cache.exists());
        assert_eq!(
            reloaded_queue
                .lock()
                .unwrap()
                .get("manual-retry-1")
                .unwrap()
                .phase,
            RoughCutPhase::Completed
        );
        assert_eq!(list_matches(&paths.clips_dir).unwrap().len(), 2);

        // Retrying after cache was deleted returns Err without panicking.
        let err = coord2.retry_rough_cut_job("manual-retry-1").await;
        assert!(err.is_err());
    }

    #[tokio::test]
    async fn stop_recording_for_exit_stops_obs_and_preserves_cache_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_file = paths.cache_dir.join("exit_preserve.mp4");
        fs::write(&cache_file, b"active-recording-on-exit").unwrap();

        let clock = Arc::new(AtomicI64::new(3_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_file.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 120.0));
        let queue = make_queue(&paths, 3_000_000);

        let (tx, _rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs.clone(),
            env,
            AppConfig::default(),
            paths.clone(),
            queue,
            tx,
        );

        coord.tick().await.unwrap();
        assert_eq!(obs.start_count(), 1);
        assert!(matches!(
            coord.current_obs_state(),
            ObsConnectionState::Recording { .. }
        ));

        coord.stop_recording_for_exit().await.unwrap();
        assert_eq!(obs.stop_count(), 1);
        assert_eq!(coord.current_obs_state(), ObsConnectionState::Idle);
        assert!(
            cache_file.exists(),
            "stop_recording_for_exit MUST preserve the raw cache MP4 on disk"
        );

        // Idempotent when already idle.
        coord.stop_recording_for_exit().await.unwrap();
        assert_eq!(obs.stop_count(), 1);
    }

    fn write_ready_demo_with_summary_kills_only(
        demo_dir: &Path,
        match_id: &str,
        started_at_ms: i64,
        length_ms: i64,
        kills: u32,
        rank: u32,
    ) {
        write_demo_fixture(
            demo_dir,
            match_id,
            started_at_ms,
            length_ms,
            false,
            &[(100_000, "UnrelatedKiller", "UnrelatedVictim")],
        );
        let summary_payload = json!({
            "numPlayers": 100,
            "numTeams": 25,
            "ranking": rank,
            "numKills": kills,
            "recordUserId": "76561199043431921",
            "playerStateSummaries": [{
                "playerName": "PlayerA",
                "uniqueId": "76561199043431921",
                "ranking": rank,
                "numKills": kills
            }]
        });
        let encoded = STANDARD.encode(summary_payload.to_string().as_bytes());
        let outer = json!({
            "id": "ReplaySummary1",
            "group": "ReplaySummary",
            "time1": length_ms,
            "time2": length_ms,
            "data": encoded
        });
        write_ue4_json(
            &demo_dir.join("events").join("ReplaySummary1"),
            &outer.to_string(),
        );
    }

    #[tokio::test]
    async fn preserves_cache_and_marks_failed_when_summary_has_kills_but_zero_matched_events() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_mp4 = paths.cache_dir.join("kills_zero_events.mp4");
        fs::write(&cache_mp4, b"8-kill-match-raw-cache").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_mp4.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 600.0));
        let queue = make_queue(&paths, 1_000_000);
        let journal = Arc::new(StdMutex::new(SessionJournal::default()));
        let cfg = AppConfig {
            delete_zero_event_cache: true,
            delete_cache_after_rough_cut: true,
            ..AppConfig::default()
        };

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::with_journal(
            obs,
            env,
            cfg,
            paths.clone(),
            queue.clone(),
            journal.clone(),
            tx,
        );

        coord.tick().await.unwrap(); // starts recording

        let demo = paths.demos_dir.as_ref().unwrap().join("match_8k_zero_ev");
        write_ready_demo_with_summary_kills_only(
            &demo,
            "match_8k_zero_ev",
            1_050_000,
            400_000,
            8,
            12,
        );

        clock.store(1_460_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(
            cache_mp4.is_file(),
            "raw cache MP4 MUST NOT be deleted when kills > 0 && events.is_empty()"
        );
        assert!(list_matches(&paths.clips_dir).unwrap().is_empty());

        let expected_msg = "检测到本局摘要有 8 个击杀，但未匹配到战斗事件，已保留缓存原片防止误删，请在设置→关于导出诊断包排查";
        let jobs = queue.lock().unwrap().list();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].phase, RoughCutPhase::Failed);
        assert_eq!(jobs[0].message, expected_msg);

        let events = drain_events(&mut rx);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RecorderEvent::Error(m) if m == expected_msg)),
            "Expected RecorderEvent::Error with exact anti-data-loss message"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, RecorderEvent::MatchProcessed(_))),
            "Must not emit MatchProcessed when kills > 0 && events.is_empty()"
        );

        let guard = journal.lock().unwrap();
        assert_eq!(guard.demo_rough_cuts.len(), 1);
        assert_eq!(
            guard.demo_rough_cuts[0].cache_action,
            "preserved_kills_zero_events"
        );
        assert_eq!(guard.demo_rough_cuts[0].summary_kills, Some(8));
        assert_eq!(guard.recording_segments.len(), 1);
        assert_eq!(guard.recording_segments[0].disposition, "preserved_error");
        assert!(crate::diagnostics::detect_diagnostic_anomalies(&guard)
            .iter()
            .any(|a| a.code == "DEMO_KILLS_ZERO_EVENTS_GUARD_TRIGGERED"));
    }

    #[tokio::test]
    async fn does_not_blacklist_demo_during_4ms_replayinfo_flush_race_while_pubg_running() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_mp4 = paths.cache_dir.join("flush_race_match.mp4");
        fs::write(&cache_mp4, b"flush-race-raw-cache").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_mp4.clone()]));
        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 500.0));
        let queue = make_queue(&paths, 1_000_000);

        let (tx, mut rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::new(
            obs,
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue.clone(),
            tx,
        );

        coord.tick().await.unwrap(); // starts recording while pubg_running == true

        let demo = paths.demos_dir.as_ref().unwrap().join("match_flush_race");
        fs::create_dir_all(&demo).unwrap();

        // 8 ticks with missing PUBG.replayinfo ("does not exist")
        for _ in 0..8 {
            env.advance_ms(2_000);
            coord.tick().await.unwrap();
        }
        // 5 ticks with truncated JSON ("failed to unwrap PUBG.replayinfo")
        fs::write(demo.join("PUBG.replayinfo"), b"{").unwrap();
        for _ in 0..5 {
            env.advance_ms(2_000);
            coord.tick().await.unwrap();
        }
        // 3 ticks with malformed JSON ("failed to parse PUBG.replayinfo") -> 16 ticks total > MAX_DEMO_READINESS_RETRIES (10)
        fs::write(demo.join("PUBG.replayinfo"), b"{not-valid-json}").unwrap();
        for _ in 0..3 {
            env.advance_ms(2_000);
            coord.tick().await.unwrap();
        }

        assert!(
            !coord.seen_demos.contains(&demo),
            "Demo MUST NOT be blacklisted during transient PUBG.replayinfo flush race while PUBG is running"
        );
        assert!(
            drain_events(&mut rx)
                .iter()
                .all(|e| !matches!(e, RecorderEvent::Warning(_))),
            "Should not emit skip warning during transient flush race"
        );

        write_demo_fixture(
            &demo,
            "match_flush_race",
            1_050_000,
            300_000,
            false,
            &[(100_000, "PlayerA", "Enemy1")],
        );
        clock.store(1_360_000, Ordering::SeqCst);
        coord.tick().await.unwrap();

        assert!(coord.seen_demos.contains(&demo));
        let jobs = queue.lock().unwrap().list();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].phase, RoughCutPhase::Completed);
        assert_eq!(list_matches(&paths.clips_dir).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn records_start_30s_periodic_and_stop_obs_stats_deltas_into_session_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = make_test_paths(tmp.path());
        let cache_mp4 = paths.cache_dir.join("stats_segment.mp4");
        fs::write(&cache_mp4, b"obs-stats-segment-bytes").unwrap();

        let clock = Arc::new(AtomicI64::new(1_000_000));
        let obs = Arc::new(MockObsClient::new(clock.clone(), vec![cache_mp4.clone()]));
        obs.set_stats_responses(vec![
            ObsStats {
                active_fps: 60.0,
                avg_frame_render_ms: 1.2,
                render_skipped_frames: 10,
                render_total_frames: 1000,
                output_skipped_frames: 2,
                output_total_frames: 1000,
                cpu_usage: 2.8,
            },
            ObsStats {
                active_fps: 59.8,
                avg_frame_render_ms: 1.5,
                render_skipped_frames: 12,
                render_total_frames: 1800,
                output_skipped_frames: 4,
                output_total_frames: 1800,
                cpu_usage: 3.4,
            },
            ObsStats {
                active_fps: 58.6,
                avg_frame_render_ms: 2.0,
                render_skipped_frames: 25,
                render_total_frames: 2000,
                output_skipped_frames: 7,
                output_total_frames: 2000,
                cpu_usage: 4.1,
            },
        ]);

        let env = Arc::new(MockSystemEnv::new(clock.clone(), true, 40.0));
        let queue = make_queue(&paths, 1_000_000);
        let journal = Arc::new(StdMutex::new(SessionJournal::default()));

        let (tx, _rx) = broadcast::channel(128);
        let mut coord = RecorderCoordinator::with_journal(
            obs,
            env.clone(),
            AppConfig::default(),
            paths.clone(),
            queue,
            journal.clone(),
            tx,
        );
        coord.set_active_encoder(ObsEncoder::JimNvenc);

        // Tick 1: starts recording and records "start" baseline ObsStats.
        coord.tick().await.unwrap();

        // Advance +30s: triggers "periodic" ObsStats sample.
        env.advance_ms(STATS_SAMPLE_INTERVAL_MS);
        coord.tick().await.unwrap();

        // Advance +10s (< 30s): should NOT trigger another periodic sample.
        env.advance_ms(10_000);
        coord.tick().await.unwrap();

        // Stop recording: records "stop" ObsStats and computes per-segment lag delta.
        coord.toggle_manual_recording().await.unwrap();

        let guard = journal.lock().unwrap();
        assert_eq!(guard.obs_stats_samples.len(), 3);
        assert_eq!(guard.obs_stats_samples[0].phase, "start");
        assert_eq!(guard.obs_stats_samples[1].phase, "periodic");
        assert_eq!(guard.obs_stats_samples[2].phase, "stop");

        assert_eq!(guard.recording_segments.len(), 1);
        let seg = &guard.recording_segments[0];
        assert_eq!(seg.trigger_source, "auto_pubg");
        assert_eq!(seg.stop_reason, "manual_stop");
        assert_eq!(seg.encoder, ObsEncoder::JimNvenc);
        assert!((seg.wall_duration_sec - 40.0).abs() < 1e-6);
        assert_eq!(
            (seg.render_skipped_delta, seg.render_total_delta),
            (15, 1000)
        );
        assert!((seg.render_lag_pct - 1.5).abs() < 1e-6);
        assert_eq!(
            (seg.output_skipped_delta, seg.output_total_delta),
            (5, 1000)
        );
        assert!((seg.encode_lag_pct - 0.5).abs() < 1e-6);
        assert_eq!(seg.disposition, "deleted_zero_event");
        assert!(crate::diagnostics::detect_diagnostic_anomalies(&guard)
            .iter()
            .any(|a| a.code == "HIGH_RENDER_OR_ENCODE_LAG"));
    }
}
