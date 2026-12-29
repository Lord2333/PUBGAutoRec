use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::AppError;

pub const ROUGH_CUT_QUEUE_FILE: &str = "_rough_cut_queue.json";
pub const MAX_QUEUE_RECORDS: usize = 20;

const INTERRUPTED_RETRYABLE_MESSAGE: &str = "上次粗剪中断，可点击重试";
const INTERRUPTED_MISSING_CACHE_MESSAGE: &str = "上次粗剪中断，且缓存原片已不存在，无法重试";
const MISSING_CACHE_ONLY_MESSAGE: &str = "缓存原片已不存在，无法重试";
const MISSING_CACHE_MARKER: &str = "缓存原片已不存在";

/// Lifecycle phase of a persisted post-match rough-cut job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoughCutPhase {
    Queued,
    WaitingFile,
    Parsing,
    Cutting,
    Completed,
    Failed,
}

impl RoughCutPhase {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Queued | Self::WaitingFile | Self::Parsing | Self::Cutting
        )
    }
}

/// Disk-persisted record for a rough-cut job, including full context required to retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoughCutJobRecord {
    pub job_id: String,
    pub label: String,
    pub map_name: String,
    pub phase: RoughCutPhase,
    pub completed_clips: u32,
    pub total_clips: u32,
    pub message: String,
    pub cache_path: String,
    #[serde(default)]
    pub demo_dir: Option<String>,
    pub rec_start_ms: i64,
    #[serde(default)]
    pub manual_marks_ms: Vec<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Deserialize)]
struct PersistedQueueEnvelope {
    jobs: Vec<RoughCutJobRecord>,
}

/// Disk-persisted store managing up to [`MAX_QUEUE_RECORDS`] rough-cut jobs in
/// `<cache_dir>/_rough_cut_queue.json`.
#[derive(Debug, Clone)]
pub struct RoughCutQueueStore {
    cache_dir: PathBuf,
    jobs: Vec<RoughCutJobRecord>,
}

impl RoughCutQueueStore {
    /// Loads `<cache_dir>/_rough_cut_queue.json` and recovers any interrupted jobs.
    ///
    /// - Missing or corrupt queue files are tolerated gracefully (starting empty).
    /// - Any persisted active job (`Queued | WaitingFile | Parsing | Cutting`) is converted into
    ///   [`RoughCutPhase::Failed`] with `updated_at_ms = now_ms` and a clear retry/unretryable
    ///   message depending on whether `cache_path` still exists on disk.
    /// - Already-failed jobs whose `cache_path` no longer exists are annotated clearly without
    ///   losing their original failure message.
    /// - If recovery or normalization modifies the loaded state and `cache_dir` exists, the
    ///   updated queue is persisted atomically.
    pub fn load_and_recover(cache_dir: &Path, now_ms: i64) -> Self {
        let queue_path = cache_dir.join(ROUGH_CUT_QUEUE_FILE);
        let bytes = match fs::read(&queue_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                if err.kind() != ErrorKind::NotFound {
                    warn!(
                        "Failed to read rough-cut queue at {}: {err}",
                        queue_path.display()
                    );
                }
                return Self {
                    cache_dir: cache_dir.to_path_buf(),
                    jobs: Vec::new(),
                };
            }
        };

        let original_jobs = match parse_persisted_jobs(&bytes) {
            Ok(jobs) => jobs,
            Err(err) => {
                warn!(
                    "Corrupt rough-cut queue file at {}, starting empty: {err}",
                    queue_path.display()
                );
                return Self {
                    cache_dir: cache_dir.to_path_buf(),
                    jobs: Vec::new(),
                };
            }
        };

        let mut jobs = deduplicate_jobs(original_jobs.clone());
        for job in &mut jobs {
            if job.phase.is_active() {
                job.phase = RoughCutPhase::Failed;
                job.updated_at_ms = now_ms;
                job.message = if cache_file_exists(&job.cache_path) {
                    INTERRUPTED_RETRYABLE_MESSAGE.to_string()
                } else {
                    INTERRUPTED_MISSING_CACHE_MESSAGE.to_string()
                };
            } else if job.phase == RoughCutPhase::Failed && !cache_file_exists(&job.cache_path) {
                annotate_missing_cache_message(&mut job.message);
            }
        }

        enforce_capacity(&mut jobs);
        sort_jobs(&mut jobs);

        if jobs != original_jobs && cache_dir.is_dir() {
            if let Err(err) = write_queue_atomic(cache_dir, &jobs) {
                warn!(
                    "Failed to persist recovered rough-cut queue at {}: {err}",
                    queue_path.display()
                );
            }
        }

        Self {
            cache_dir: cache_dir.to_path_buf(),
            jobs,
        }
    }

    /// Reloads and recovers the queue when the user switches `cache_dir` in Settings.
    ///
    /// If `cache_dir` matches the currently active directory, this is a no-op so in-flight
    /// active jobs are not spuriously marked as interrupted.
    pub fn switch_cache_dir(&mut self, cache_dir: &Path, now_ms: i64) {
        if self.cache_dir == cache_dir {
            return;
        }
        *self = Self::load_and_recover(cache_dir, now_ms);
    }

    /// Inserts or updates a job record by `job_id`, enforces [`MAX_QUEUE_RECORDS`] (preferring
    /// to retain active and failed jobs over oldest completed jobs), sorts newest `updated_at_ms`
    /// first, and atomically persists to `<cache_dir>/_rough_cut_queue.json`.
    pub fn upsert(&mut self, job: RoughCutJobRecord) -> Result<(), AppError> {
        if job.job_id.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Rough-cut job_id cannot be empty".to_string(),
            ));
        }

        let mut next_jobs = self.jobs.clone();
        if let Some(existing) = next_jobs.iter_mut().find(|item| item.job_id == job.job_id) {
            *existing = job;
        } else {
            next_jobs.push(job);
        }

        enforce_capacity(&mut next_jobs);
        sort_jobs(&mut next_jobs);

        write_queue_atomic(&self.cache_dir, &next_jobs)?;
        self.jobs = next_jobs;
        Ok(())
    }

    /// Dismisses a non-active (`Completed` or `Failed`) job record and persists atomically.
    ///
    /// Returns `Ok(true)` if removed, `Ok(false)` if `job_id` was not found, or
    /// `Err(AppError::InvalidInput)` if the job is currently active.
    pub fn dismiss(&mut self, job_id: &str) -> Result<bool, AppError> {
        let Some(idx) = self.jobs.iter().position(|item| item.job_id == job_id) else {
            return Ok(false);
        };

        if self.jobs[idx].phase.is_active() {
            return Err(AppError::InvalidInput(format!(
                "Cannot dismiss active rough-cut job '{job_id}'"
            )));
        }

        let mut next_jobs = self.jobs.clone();
        next_jobs.remove(idx);

        write_queue_atomic(&self.cache_dir, &next_jobs)?;
        self.jobs = next_jobs;
        Ok(true)
    }

    pub fn get(&self, job_id: &str) -> Option<&RoughCutJobRecord> {
        self.jobs.iter().find(|job| job.job_id == job_id)
    }

    pub fn list(&self) -> Vec<RoughCutJobRecord> {
        self.jobs.clone()
    }

    pub fn has_active(&self) -> bool {
        self.jobs.iter().any(|job| job.phase.is_active())
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }
}

fn cache_file_exists(cache_path: &str) -> bool {
    !cache_path.trim().is_empty() && Path::new(cache_path).is_file()
}

fn annotate_missing_cache_message(message: &mut String) {
    if message.contains(MISSING_CACHE_MARKER) {
        return;
    }
    let trimmed = message.trim();
    if trimmed.is_empty() {
        *message = MISSING_CACHE_ONLY_MESSAGE.to_string();
    } else if trimmed == INTERRUPTED_RETRYABLE_MESSAGE {
        *message = INTERRUPTED_MISSING_CACHE_MESSAGE.to_string();
    } else {
        *message = format!("{trimmed}（{MISSING_CACHE_ONLY_MESSAGE}）");
    }
}

fn parse_persisted_jobs(bytes: &[u8]) -> Result<Vec<RoughCutJobRecord>, serde_json::Error> {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match serde_json::from_slice::<Vec<RoughCutJobRecord>>(trimmed) {
        Ok(jobs) => Ok(jobs),
        Err(array_err) => match serde_json::from_slice::<PersistedQueueEnvelope>(trimmed) {
            Ok(envelope) => Ok(envelope.jobs),
            Err(_) => Err(array_err),
        },
    }
}

fn deduplicate_jobs(jobs: Vec<RoughCutJobRecord>) -> Vec<RoughCutJobRecord> {
    let mut by_id: HashMap<String, RoughCutJobRecord> = HashMap::with_capacity(jobs.len());
    for job in jobs {
        if job.job_id.trim().is_empty() {
            continue;
        }
        let keep_existing = by_id
            .get(&job.job_id)
            .is_some_and(|existing| existing.updated_at_ms > job.updated_at_ms);
        if !keep_existing {
            by_id.insert(job.job_id.clone(), job);
        }
    }
    by_id.into_values().collect()
}

/// Retention priority: active (2) > failed (1) > completed (0).
/// Lower rank is evicted first when exceeding [`MAX_QUEUE_RECORDS`].
fn retention_rank(phase: RoughCutPhase) -> u8 {
    if phase.is_active() {
        2
    } else if phase == RoughCutPhase::Failed {
        1
    } else {
        0
    }
}

fn enforce_capacity(jobs: &mut Vec<RoughCutJobRecord>) {
    while jobs.len() > MAX_QUEUE_RECORDS {
        let victim_idx = jobs
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                retention_rank(a.phase)
                    .cmp(&retention_rank(b.phase))
                    .then_with(|| a.updated_at_ms.cmp(&b.updated_at_ms))
                    .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                    .then_with(|| a.job_id.cmp(&b.job_id))
            })
            .map(|(idx, _)| idx);
        let Some(idx) = victim_idx else {
            break;
        };
        jobs.swap_remove(idx);
    }
}

fn sort_jobs(jobs: &mut [RoughCutJobRecord]) {
    jobs.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
            .then_with(|| a.job_id.cmp(&b.job_id))
    });
}

fn write_queue_atomic(cache_dir: &Path, jobs: &[RoughCutJobRecord]) -> Result<(), AppError> {
    fs::create_dir_all(cache_dir)?;
    let target_path = cache_dir.join(ROUGH_CUT_QUEUE_FILE);
    let tmp_path = cache_dir.join(format!("{ROUGH_CUT_QUEUE_FILE}.tmp"));
    let payload = serde_json::to_vec_pretty(jobs)?;

    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }

    if let Err(err) = fs::rename(&tmp_path, &target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(
        job_id: &str,
        phase: RoughCutPhase,
        cache_path: PathBuf,
        updated_at_ms: i64,
    ) -> RoughCutJobRecord {
        RoughCutJobRecord {
            job_id: job_id.to_string(),
            label: format!("对局 {job_id}"),
            map_name: "艾伦格".to_string(),
            phase,
            completed_clips: 1,
            total_clips: 4,
            message: "处理中".to_string(),
            cache_path: cache_path.to_string_lossy().into_owned(),
            demo_dir: Some("C:/Demos/match.demo".to_string()),
            rec_start_ms: 100_000,
            manual_marks_ms: vec![110_000, 120_000],
            created_at_ms: updated_at_ms.saturating_sub(500),
            updated_at_ms,
        }
    }

    #[test]
    fn queue_persists_max_20_and_recovers_interrupted_jobs_as_failed_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1_000);
        assert!(store.list().is_empty());
        assert!(!store.has_active());

        // Insert 22 completed jobs to verify the 20-record cap keeps newest entries.
        for i in 0..22_i64 {
            let mut completed = sample_job(
                &format!("done-{i:02}"),
                RoughCutPhase::Completed,
                dir.path().join(format!("done_{i:02}.mp4")),
                1_000 + i * 10,
            );
            completed.completed_clips = 4;
            completed.message = "已完成粗剪".to_string();
            store.upsert(completed).unwrap();
        }
        assert_eq!(store.list().len(), MAX_QUEUE_RECORDS);
        assert!(store.get("done-00").is_none());
        assert!(store.get("done-01").is_none());
        assert!(store.get("done-21").is_some());

        // Upsert an active cutting job whose raw cache file exists on disk.
        let cache_file = dir.path().join("raw.mp4");
        fs::write(&cache_file, b"mp4bytes").unwrap();
        let mut interrupted = sample_job("job-1", RoughCutPhase::Cutting, cache_file, 1_500);
        interrupted.rec_start_ms = 123_456;
        interrupted.manual_marks_ms = vec![130_000];
        store.upsert(interrupted).unwrap();
        assert_eq!(store.list().len(), MAX_QUEUE_RECORDS);
        assert!(store.has_active());
        assert!(!dir
            .path()
            .join(format!("{ROUGH_CUT_QUEUE_FILE}.tmp"))
            .exists());

        // Simulate app restart and crash recovery.
        let recovered = RoughCutQueueStore::load_and_recover(dir.path(), 2_000);
        assert!(!recovered.has_active());
        assert_eq!(recovered.list().len(), MAX_QUEUE_RECORDS);
        let rec = recovered.get("job-1").unwrap();
        assert_eq!(rec.phase, RoughCutPhase::Failed);
        assert_eq!(rec.updated_at_ms, 2_000);
        assert_eq!(rec.rec_start_ms, 123_456);
        assert_eq!(rec.manual_marks_ms, vec![130_000]);
        assert_eq!(rec.demo_dir.as_deref(), Some("C:/Demos/match.demo"));
        assert_eq!(rec.message, "上次粗剪中断，可点击重试");
        assert!(rec.message.contains("中断"));
        // Recovered job has newest updated_at_ms so it appears first.
        assert_eq!(recovered.list()[0].job_id, "job-1");

        // Verify recovered state was persisted back to disk.
        let persisted_raw = fs::read_to_string(dir.path().join(ROUGH_CUT_QUEUE_FILE)).unwrap();
        let persisted: Vec<RoughCutJobRecord> = serde_json::from_str(&persisted_raw).unwrap();
        let persisted_job = persisted.iter().find(|j| j.job_id == "job-1").unwrap();
        assert_eq!(persisted_job.phase, RoughCutPhase::Failed);
        assert_eq!(persisted_job.updated_at_ms, 2_000);
    }

    #[test]
    fn eviction_prefers_retaining_active_and_failed_over_old_completed() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1_000);

        // Old active and failed jobs with much older timestamps than subsequent completed jobs.
        let active_job = sample_job(
            "active-old",
            RoughCutPhase::WaitingFile,
            dir.path().join("active.mp4"),
            100,
        );
        let mut failed_job = sample_job(
            "failed-old",
            RoughCutPhase::Failed,
            dir.path().join("failed.mp4"),
            200,
        );
        failed_job.message = "FFmpeg 报错".to_string();
        store.upsert(active_job).unwrap();
        store.upsert(failed_job).unwrap();

        // Add 20 newer completed jobs (total inserted = 22).
        for i in 0..20_i64 {
            let mut job = sample_job(
                &format!("completed-{i:02}"),
                RoughCutPhase::Completed,
                dir.path().join(format!("c_{i:02}.mp4")),
                10_000 + i * 100,
            );
            job.message = "完成".to_string();
            store.upsert(job).unwrap();
        }

        let list = store.list();
        assert_eq!(list.len(), MAX_QUEUE_RECORDS);
        assert!(store.get("active-old").is_some());
        assert!(store.get("failed-old").is_some());
        // The two oldest completed jobs must be evicted first.
        assert!(store.get("completed-00").is_none());
        assert!(store.get("completed-01").is_none());
        assert!(store.get("completed-02").is_some());
        assert!(store.get("completed-19").is_some());
        // List stays sorted newest updated_at_ms first.
        assert_eq!(list[0].job_id, "completed-19");
        assert_eq!(list.last().unwrap().job_id, "active-old");

        // When queue is filled solely with failed + active jobs, oldest failed is evicted before active.
        let dir2 = tempfile::tempdir().unwrap();
        let mut store2 = RoughCutQueueStore::load_and_recover(dir2.path(), 1_000);
        store2
            .upsert(sample_job(
                "still-cutting",
                RoughCutPhase::Cutting,
                dir2.path().join("run.mp4"),
                50,
            ))
            .unwrap();
        for i in 0..20_i64 {
            store2
                .upsert(sample_job(
                    &format!("fail-{i:02}"),
                    RoughCutPhase::Failed,
                    dir2.path().join(format!("f_{i:02}.mp4")),
                    5_000 + i * 10,
                ))
                .unwrap();
        }
        assert_eq!(store2.list().len(), MAX_QUEUE_RECORDS);
        assert!(store2.get("still-cutting").is_some());
        assert!(store2.get("fail-00").is_none());
        assert!(store2.get("fail-01").is_some());
    }

    #[test]
    fn missing_cache_file_marks_recovered_job_unretryable_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1_000);

        // 1. Active job whose cache file is missing on disk.
        let missing_active = sample_job(
            "active-missing",
            RoughCutPhase::Parsing,
            dir.path().join("gone_active.mp4"),
            1_100,
        );
        store.upsert(missing_active).unwrap();

        // 2. Already-failed job whose cache file was deleted later.
        let mut failed_missing = sample_job(
            "failed-missing",
            RoughCutPhase::Failed,
            dir.path().join("gone_failed.mp4"),
            1_050,
        );
        failed_missing.message = "FFmpeg 粗剪退出码 1".to_string();
        store.upsert(failed_missing).unwrap();

        // 3. Completed job whose cache file was normally cleaned up (must stay untouched).
        let mut completed_cleaned = sample_job(
            "completed-cleaned",
            RoughCutPhase::Completed,
            dir.path().join("cleaned.mp4"),
            1_020,
        );
        completed_cleaned.message = "已完成 3 段粗剪".to_string();
        store.upsert(completed_cleaned).unwrap();

        let recovered = RoughCutQueueStore::load_and_recover(dir.path(), 3_000);

        let r_active = recovered.get("active-missing").unwrap();
        assert_eq!(r_active.phase, RoughCutPhase::Failed);
        assert_eq!(r_active.updated_at_ms, 3_000);
        assert_eq!(
            r_active.message,
            "上次粗剪中断，且缓存原片已不存在，无法重试"
        );

        let r_failed = recovered.get("failed-missing").unwrap();
        assert_eq!(r_failed.phase, RoughCutPhase::Failed);
        assert!(r_failed.message.contains("FFmpeg 粗剪退出码 1"));
        assert!(r_failed.message.contains("缓存原片已不存在"));
        assert!(r_failed.message.contains("无法重试"));

        let r_done = recovered.get("completed-cleaned").unwrap();
        assert_eq!(r_done.phase, RoughCutPhase::Completed);
        assert_eq!(r_done.message, "已完成 3 段粗剪");

        // Second recovery must be idempotent (no duplicate annotation).
        let recovered_again = RoughCutQueueStore::load_and_recover(dir.path(), 4_000);
        assert_eq!(
            recovered_again.get("failed-missing").unwrap().message,
            r_failed.message
        );
        assert_eq!(
            recovered_again.get("active-missing").unwrap().message,
            r_active.message
        );
    }

    #[test]
    fn dismiss_removes_record_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1_000);

        let active = sample_job(
            "job-active",
            RoughCutPhase::Queued,
            dir.path().join("a.mp4"),
            1_300,
        );
        let failed = sample_job(
            "job-failed",
            RoughCutPhase::Failed,
            dir.path().join("f.mp4"),
            1_200,
        );
        let done = sample_job(
            "job-done",
            RoughCutPhase::Completed,
            dir.path().join("d.mp4"),
            1_100,
        );
        store.upsert(active).unwrap();
        store.upsert(failed).unwrap();
        store.upsert(done).unwrap();

        // Active job cannot be dismissed.
        let active_err = store.dismiss("job-active").unwrap_err();
        assert!(matches!(active_err, AppError::InvalidInput(_)));
        assert!(store.get("job-active").is_some());

        // Non-existent job returns Ok(false).
        assert!(!store.dismiss("missing-id").unwrap());

        // Completed & failed jobs can be dismissed and persist across reload.
        assert!(store.dismiss("job-done").unwrap());
        assert!(store.get("job-done").is_none());
        assert!(store.dismiss("job-failed").unwrap());
        assert!(store.get("job-failed").is_none());

        let reloaded = RoughCutQueueStore::load_and_recover(dir.path(), 2_000);
        assert!(reloaded.get("job-done").is_none());
        assert!(reloaded.get("job-failed").is_none());
        assert!(reloaded.get("job-active").is_some());
    }

    #[test]
    fn corrupt_queue_json_falls_back_to_empty_without_panic() {
        let dir = tempfile::tempdir().unwrap();

        // Missing directory & missing file fallback cleanly without creating files.
        let nonexistent = dir.path().join("does_not_exist");
        let empty_store = RoughCutQueueStore::load_and_recover(&nonexistent, 1_000);
        assert!(empty_store.list().is_empty());
        assert!(!nonexistent.exists());

        // Corrupt JSON content falls back to empty without panicking.
        let queue_path = dir.path().join(ROUGH_CUT_QUEUE_FILE);
        fs::write(&queue_path, b"{corrupt json [").unwrap();

        let mut store = RoughCutQueueStore::load_and_recover(dir.path(), 1_500);
        assert!(store.list().is_empty());
        assert!(!store.has_active());

        // Subsequent upsert atomically overwrites the corrupt file with valid JSON.
        store
            .upsert(sample_job(
                "fresh-job",
                RoughCutPhase::Completed,
                dir.path().join("fresh.mp4"),
                1_600,
            ))
            .unwrap();
        let reloaded = RoughCutQueueStore::load_and_recover(dir.path(), 1_700);
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(
            reloaded.get("fresh-job").unwrap().phase,
            RoughCutPhase::Completed
        );
    }

    #[test]
    fn switch_cache_dir_reloads_new_dir_and_preserves_active_jobs_on_same_dir() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        // Populate dir_b with an interrupted job on disk.
        let cache_b = dir_b.path().join("b_raw.mp4");
        fs::write(&cache_b, b"video").unwrap();
        {
            let mut store_b = RoughCutQueueStore::load_and_recover(dir_b.path(), 1_000);
            store_b
                .upsert(sample_job("job-b", RoughCutPhase::Cutting, cache_b, 1_100))
                .unwrap();
        }

        // Start in dir_a with an active in-memory job.
        let mut store = RoughCutQueueStore::load_and_recover(dir_a.path(), 2_000);
        store
            .upsert(sample_job(
                "job-a",
                RoughCutPhase::Cutting,
                dir_a.path().join("a_raw.mp4"),
                2_100,
            ))
            .unwrap();

        // Calling switch_cache_dir with the same directory must NOT interrupt active job-a.
        store.switch_cache_dir(dir_a.path(), 2_200);
        assert_eq!(store.get("job-a").unwrap().phase, RoughCutPhase::Cutting);
        assert!(store.has_active());

        // Switching to dir_b reloads and recovers job-b.
        store.switch_cache_dir(dir_b.path(), 2_500);
        assert_eq!(store.cache_dir(), dir_b.path());
        assert!(store.get("job-a").is_none());
        let job_b = store.get("job-b").unwrap();
        assert_eq!(job_b.phase, RoughCutPhase::Failed);
        assert_eq!(job_b.updated_at_ms, 2_500);
        assert_eq!(job_b.message, "上次粗剪中断，可点击重试");
    }

    #[test]
    fn phase_serde_and_is_active_and_record_defaults_match_spec() {
        assert!(RoughCutPhase::Queued.is_active());
        assert!(RoughCutPhase::WaitingFile.is_active());
        assert!(RoughCutPhase::Parsing.is_active());
        assert!(RoughCutPhase::Cutting.is_active());
        assert!(!RoughCutPhase::Completed.is_active());
        assert!(!RoughCutPhase::Failed.is_active());

        assert_eq!(
            serde_json::to_string(&RoughCutPhase::WaitingFile).unwrap(),
            "\"waiting_file\""
        );
        assert_eq!(
            serde_json::from_str::<RoughCutPhase>("\"cutting\"").unwrap(),
            RoughCutPhase::Cutting
        );

        let minimal_json = r#"{
            "job_id": "j-min",
            "label": "艾伦格 5杀",
            "map_name": "艾伦格",
            "phase": "queued",
            "completed_clips": 0,
            "total_clips": 3,
            "message": "排队中",
            "cache_path": "C:/cache/raw.mp4",
            "rec_start_ms": 1000,
            "created_at_ms": 1000,
            "updated_at_ms": 1000
        }"#;
        let record: RoughCutJobRecord = serde_json::from_str(minimal_json).unwrap();
        assert_eq!(record.demo_dir, None);
        assert!(record.manual_marks_ms.is_empty());
        assert_eq!(record.phase, RoughCutPhase::Queued);
    }
}
