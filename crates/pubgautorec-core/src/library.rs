use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::planner::{compute_default_trim, PlannedClip, PlannedEvent};
use crate::pubg_demo::{sanitize_windows_name, EventType};
use crate::AppError;

const EVENTS_FILE_NAME: &str = "events.json";
const MONTAGE_DRAFT_FILE_NAME: &str = "_montage_draft.json";
const EXPORT_META_FILE_NAME: &str = "_export_meta.json";
const MAX_EXPORT_META_ENTRIES: usize = 200;
const MIN_TRIM_SPAN_SEC: f64 = 0.1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipEvent {
    pub id: String,
    pub event_type: EventType,
    pub match_time_sec: f64,
    pub offset_in_clip_sec: f64,
    pub actor: String,
    pub target: String,
    pub self_inflicted: bool,
}

fn default_audio_track_count() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchClip {
    pub id: String,
    pub file: String,
    pub match_start_sec: f64,
    pub match_end_sec: f64,
    pub duration_sec: f64,
    pub trim_start_sec: f64,
    pub trim_end_sec: f64,
    pub selected: bool,
    pub favorite: bool,
    pub events: Vec<ClipEvent>,
    #[serde(default = "default_audio_track_count")]
    pub audio_track_count: u8,
    #[serde(default)]
    pub audio_track_labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchManifest {
    pub schema_version: u32,
    pub match_id: String,
    pub folder_name: String,
    pub started_at_ms: i64,
    pub map_raw: String,
    pub map_name: String,
    pub mode: String,
    pub player_name: String,
    pub kills: u32,
    pub rank: Option<u32>,
    pub match_duration_sec: f64,
    pub clips: Vec<MatchClip>,
}

impl From<PlannedEvent> for ClipEvent {
    fn from(event: PlannedEvent) -> Self {
        Self {
            id: event.id,
            event_type: event.event_type,
            match_time_sec: event.match_time_sec,
            offset_in_clip_sec: event.offset_in_clip_sec,
            actor: event.actor,
            target: event.target,
            self_inflicted: event.self_inflicted,
        }
    }
}

impl From<&ClipEvent> for PlannedEvent {
    fn from(event: &ClipEvent) -> Self {
        Self {
            id: event.id.clone(),
            event_type: event.event_type,
            match_time_sec: event.match_time_sec,
            offset_in_clip_sec: event.offset_in_clip_sec,
            actor: event.actor.clone(),
            target: event.target.clone(),
            self_inflicted: event.self_inflicted,
        }
    }
}

impl From<PlannedClip> for MatchClip {
    fn from(clip: PlannedClip) -> Self {
        Self {
            id: clip.id,
            file: clip.file,
            match_start_sec: clip.match_start_sec,
            match_end_sec: clip.match_end_sec,
            duration_sec: clip.duration_sec,
            trim_start_sec: clip.trim_start_sec,
            trim_end_sec: clip.trim_end_sec,
            selected: true,
            favorite: false,
            events: clip.events.into_iter().map(ClipEvent::from).collect(),
            audio_track_count: default_audio_track_count(),
            audio_track_labels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MontageItem {
    pub id: String,
    pub match_folder: String,
    pub clip_id: String,
    pub trim_start_sec: f64,
    pub trim_end_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MontageDraft {
    pub schema_version: u32,
    pub items: Vec<MontageItem>,
}

impl Default for MontageDraft {
    fn default() -> Self {
        Self {
            schema_version: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedVideoInfo {
    pub file_name: String,
    pub full_path: String,
    pub size_bytes: u64,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportMetaRecord {
    pub file_name: String,
    pub map_name: Option<String>,
    pub kills: Option<u32>,
    pub rank: Option<u32>,
    pub label: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StorageStats {
    pub cache_bytes: u64,
    pub clips_bytes: u64,
    pub exports_bytes: u64,
}

/// Validates that a single folder or file name cannot escape its parent directory.
pub fn validate_safe_folder_name(name: &str) -> Result<(), AppError> {
    if name.is_empty()
        || name.trim().is_empty()
        || name == "."
        || name == ".."
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
    {
        return Err(AppError::InvalidInput(format!(
            "Unsafe folder name: {name:?}"
        )));
    }

    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(AppError::InvalidInput(format!(
            "Unsafe folder name: {name:?}"
        ))),
    }
}

fn write_json_atomic<T: Serialize>(
    dir: &Path,
    file_name: &str,
    value: &T,
) -> Result<(), AppError> {
    fs::create_dir_all(dir)?;
    let target_path = dir.join(file_name);
    let tmp_path = dir.join(format!("{file_name}.tmp"));
    let payload = serde_json::to_vec_pretty(value)?;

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

fn read_match_manifest(match_dir: &Path) -> Result<MatchManifest, AppError> {
    let manifest_path = match_dir.join(EVENTS_FILE_NAME);
    let bytes = fs::read(&manifest_path)?;
    let mut manifest: MatchManifest = serde_json::from_slice(&bytes)?;
    if manifest.folder_name.is_empty() {
        if let Some(dir_name) = match_dir.file_name().and_then(|s| s.to_str()) {
            manifest.folder_name = dir_name.to_string();
        }
    }
    Ok(manifest)
}

/// Clamps `[start, end]` into `[0.0, duration_sec]` while enforcing `start < end`
/// whenever `duration_sec > 0.0`.
fn clamp_trim_bounds(start: f64, end: f64, duration_sec: f64, prefer_end_fixed: bool) -> (f64, f64) {
    if !duration_sec.is_finite() || duration_sec <= 0.0 {
        return (0.0, 0.0);
    }

    let mut s = if start.is_finite() {
        start.clamp(0.0, duration_sec)
    } else {
        0.0
    };
    let mut e = if end.is_finite() {
        end.clamp(0.0, duration_sec)
    } else {
        duration_sec
    };

    let min_span = MIN_TRIM_SPAN_SEC.min(duration_sec);
    if s >= e {
        if prefer_end_fixed {
            s = (e - min_span).max(0.0);
            if s >= e {
                e = (s + min_span).min(duration_sec);
            }
        } else {
            e = (s + min_span).min(duration_sec);
            if s >= e {
                s = (e - min_span).max(0.0);
            }
        }
    }

    (s, e)
}

pub fn write_match_manifest(match_dir: &Path, manifest: &MatchManifest) -> Result<(), AppError> {
    write_json_atomic(match_dir, EVENTS_FILE_NAME, manifest)
}

pub fn list_matches(clips_dir: &Path) -> Result<Vec<MatchManifest>, AppError> {
    if !clips_dir.exists() {
        return Ok(Vec::new());
    }

    let mut matches = Vec::new();
    for entry_res in fs::read_dir(clips_dir)? {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                warn!("Failed to read entry in clips dir: {err}");
                continue;
            }
        };

        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        match read_match_manifest(&path) {
            Ok(manifest) => matches.push(manifest),
            Err(err) => {
                warn!("Skipping match directory {}: {err}", path.display());
            }
        }
    }

    matches.sort_by(|a, b| {
        b.started_at_ms
            .cmp(&a.started_at_ms)
            .then_with(|| b.folder_name.cmp(&a.folder_name))
    });
    Ok(matches)
}

pub fn update_clip_state(
    clips_dir: &Path,
    match_folder: &str,
    clip_id: &str,
    trim_start_sec: Option<f64>,
    trim_end_sec: Option<f64>,
    selected: Option<bool>,
    favorite: Option<bool>,
) -> Result<MatchManifest, AppError> {
    validate_safe_folder_name(match_folder)?;
    let match_dir = clips_dir.join(match_folder);
    let mut manifest = read_match_manifest(&match_dir)?;

    let clip = manifest
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Clip '{clip_id}' not found in match '{match_folder}'"
            ))
        })?;

    if trim_start_sec.is_some() || trim_end_sec.is_some() {
        let next_start = trim_start_sec.unwrap_or(clip.trim_start_sec);
        let next_end = trim_end_sec.unwrap_or(clip.trim_end_sec);
        let prefer_end_fixed = trim_start_sec.is_some() && trim_end_sec.is_none();
        let (clamped_start, clamped_end) =
            clamp_trim_bounds(next_start, next_end, clip.duration_sec, prefer_end_fixed);
        clip.trim_start_sec = clamped_start;
        clip.trim_end_sec = clamped_end;
    }

    if let Some(sel) = selected {
        clip.selected = sel;
    }
    if let Some(fav) = favorite {
        clip.favorite = fav;
    }

    write_match_manifest(&match_dir, &manifest)?;
    Ok(manifest)
}

pub fn apply_match_retain_window(
    clips_dir: &Path,
    match_folder: &str,
    pre_sec: f64,
    post_sec: f64,
) -> Result<MatchManifest, AppError> {
    validate_safe_folder_name(match_folder)?;
    if !pre_sec.is_finite() || !post_sec.is_finite() {
        return Err(AppError::InvalidInput(
            "Retain window seconds must be finite numbers".to_string(),
        ));
    }

    let pre = pre_sec.max(0.0);
    let post = post_sec.max(0.0);
    let match_dir = clips_dir.join(match_folder);
    let mut manifest = read_match_manifest(&match_dir)?;

    for clip in &mut manifest.clips {
        let planned_events: Vec<PlannedEvent> = clip.events.iter().map(PlannedEvent::from).collect();
        let (raw_start, raw_end) = compute_default_trim(clip.duration_sec, &planned_events, pre, post);
        let (clamped_start, clamped_end) =
            clamp_trim_bounds(raw_start, raw_end, clip.duration_sec, false);
        clip.trim_start_sec = clamped_start;
        clip.trim_end_sec = clamped_end;
    }

    write_match_manifest(&match_dir, &manifest)?;
    Ok(manifest)
}

pub fn delete_clip(
    clips_dir: &Path,
    match_folder: &str,
    clip_id: &str,
) -> Result<Option<MatchManifest>, AppError> {
    validate_safe_folder_name(match_folder)?;
    let match_dir = clips_dir.join(match_folder);
    let mut manifest = read_match_manifest(&match_dir)?;

    let idx = manifest
        .clips
        .iter()
        .position(|c| c.id == clip_id)
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Clip '{clip_id}' not found in match '{match_folder}'"
            ))
        })?;

    let removed = manifest.clips.remove(idx);
    validate_safe_folder_name(&removed.file)?;
    let clip_file_path = match_dir.join(&removed.file);
    match fs::remove_file(&clip_file_path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }

    if manifest.clips.is_empty() {
        match fs::remove_dir_all(&match_dir) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        Ok(None)
    } else {
        write_match_manifest(&match_dir, &manifest)?;
        Ok(Some(manifest))
    }
}

pub fn delete_match(clips_dir: &Path, match_folder: &str) -> Result<(), AppError> {
    validate_safe_folder_name(match_folder)?;
    let match_dir = clips_dir.join(match_folder);
    match fs::remove_dir_all(&match_dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn index_available_clips(clips_dir: &Path) -> HashMap<(String, String), MatchClip> {
    let mut index = HashMap::new();
    let Ok(entries) = fs::read_dir(clips_dir) else {
        return index;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(manifest) = read_match_manifest(&path) else {
            continue;
        };
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        for clip in manifest.clips {
            if !manifest.folder_name.is_empty() && manifest.folder_name != dir_name {
                index.insert((manifest.folder_name.clone(), clip.id.clone()), clip.clone());
            }
            index.insert((dir_name.clone(), clip.id.clone()), clip);
        }
    }
    index
}

pub fn load_montage_draft(clips_dir: &Path) -> Result<MontageDraft, AppError> {
    let draft_path = clips_dir.join(MONTAGE_DRAFT_FILE_NAME);
    if !draft_path.exists() {
        return Ok(MontageDraft::default());
    }

    let bytes = match fs::read(&draft_path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(MontageDraft::default()),
        Err(err) => return Err(err.into()),
    };

    let mut draft: MontageDraft = match serde_json::from_slice(&bytes) {
        Ok(draft) => draft,
        Err(err) => {
            warn!(
                "Corrupt montage draft at {}, falling back to empty draft: {err}",
                draft_path.display()
            );
            return Ok(MontageDraft::default());
        }
    };

    if draft.schema_version == 0 {
        draft.schema_version = 1;
    }

    let available_clips = index_available_clips(clips_dir);
    let mut pruned_items = Vec::with_capacity(draft.items.len());
    for mut item in draft.items {
        if validate_safe_folder_name(&item.match_folder).is_err() {
            continue;
        }
        if let Some(source_clip) = available_clips.get(&(item.match_folder.clone(), item.clip_id.clone())) {
            let (clamped_start, clamped_end) = clamp_trim_bounds(
                item.trim_start_sec,
                item.trim_end_sec,
                source_clip.duration_sec,
                false,
            );
            item.trim_start_sec = clamped_start;
            item.trim_end_sec = clamped_end;
            pruned_items.push(item);
        }
    }
    draft.items = pruned_items;
    Ok(draft)
}

pub fn save_montage_draft(clips_dir: &Path, draft: &MontageDraft) -> Result<(), AppError> {
    for item in &draft.items {
        validate_safe_folder_name(&item.match_folder)?;
    }
    write_json_atomic(clips_dir, MONTAGE_DRAFT_FILE_NAME, draft)
}

fn system_time_to_millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(dur) => dur.as_millis().min(i64::MAX as u128) as i64,
        Err(err) => -(err.duration().as_millis().min(i64::MAX as u128) as i64),
    }
}

pub fn list_exported_videos(export_dir: &Path) -> Result<Vec<ExportedVideoInfo>, AppError> {
    if !export_dir.exists() {
        return Ok(Vec::new());
    }

    let mut videos = Vec::new();
    for entry_res in fs::read_dir(export_dir)? {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                warn!("Failed to read entry in export dir: {err}");
                continue;
            }
        };

        let path = entry.path();
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) => {
                warn!("Failed to read metadata for {}: {err}", path.display());
                continue;
            }
        };

        if !meta.is_file() {
            continue;
        }

        let is_mp4 = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("mp4"))
            .unwrap_or(false);
        if !is_mp4 {
            continue;
        }

        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.to_ascii_lowercase().ends_with(".tmp.mp4") {
            continue;
        }

        let modified_ms = meta
            .modified()
            .map(system_time_to_millis)
            .unwrap_or(0);

        videos.push(ExportedVideoInfo {
            file_name,
            full_path: path.to_string_lossy().into_owned(),
            size_bytes: meta.len(),
            modified_ms,
        });
    }

    videos.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    Ok(videos)
}

pub fn next_unique_export_path(export_dir: &Path, label: &str, now_ms: i64) -> PathBuf {
    let dt = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Local::now);
    let ts = dt.format("%Y-%m-%d_%H-%M-%S");

    let raw_sanitized = sanitize_windows_name(label);
    let cleaned: String = raw_sanitized
        .trim()
        .trim_matches('.')
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let final_label = if cleaned.trim_matches('_').trim().is_empty() {
        "Highlight".to_string()
    } else {
        cleaned
    };

    let base = format!("PUBGAutoRec_{ts}_{final_label}");
    let first = export_dir.join(format!("{base}.mp4"));
    if !first.exists() {
        return first;
    }

    let mut suffix: u32 = 2;
    loop {
        let candidate = export_dir.join(format!("{base}_{suffix}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

fn dir_size_bytes(root: &Path) -> u64 {
    if !root.exists() {
        return 0;
    }

    let mut total: u64 = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                if let Ok(meta) = entry.metadata() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

pub fn compute_storage_stats(
    cache_dir: &Path,
    clips_dir: &Path,
    export_dir: &Path,
) -> StorageStats {
    StorageStats {
        cache_bytes: dir_size_bytes(cache_dir),
        clips_bytes: dir_size_bytes(clips_dir),
        exports_bytes: dir_size_bytes(export_dir),
    }
}

pub fn resolve_clip_paths(
    clips_dir: &Path,
    items: &[(String, String, f64, f64)],
) -> Result<Vec<(PathBuf, f64, f64)>, AppError> {
    if items.is_empty() {
        return Err(AppError::InvalidInput(
            "Export clip list cannot be empty".to_string(),
        ));
    }

    let mut manifest_cache: HashMap<String, MatchManifest> = HashMap::new();
    let mut resolved = Vec::with_capacity(items.len());

    for (match_folder, clip_id, trim_start, trim_end) in items {
        validate_safe_folder_name(match_folder)?;

        if !trim_start.is_finite() || !trim_end.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "Trim bounds must be finite for '{match_folder}/{clip_id}'"
            )));
        }
        if *trim_start < 0.0 || *trim_start >= *trim_end {
            return Err(AppError::InvalidInput(format!(
                "Invalid trim bounds [{trim_start}, {trim_end}] for '{match_folder}/{clip_id}'"
            )));
        }

        if !manifest_cache.contains_key(match_folder) {
            let match_dir = clips_dir.join(match_folder);
            let manifest = read_match_manifest(&match_dir).map_err(|_| {
                AppError::InvalidInput(format!("Match '{match_folder}' not found"))
            })?;
            manifest_cache.insert(match_folder.clone(), manifest);
        }

        let manifest = manifest_cache.get(match_folder).expect("inserted above");
        let clip = manifest
            .clips
            .iter()
            .find(|c| c.id == *clip_id)
            .ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "Clip '{clip_id}' not found in match '{match_folder}'"
                ))
            })?;

        validate_safe_folder_name(&clip.file)?;
        let clip_path = clips_dir.join(match_folder).join(&clip.file);
        if !clip_path.is_file() {
            return Err(AppError::InvalidInput(format!(
                "Clip file missing: {}",
                clip_path.display()
            )));
        }

        let effective_end = if clip.duration_sec.is_finite() && clip.duration_sec > 0.0 {
            trim_end.min(clip.duration_sec)
        } else {
            *trim_end
        };
        if *trim_start >= effective_end {
            return Err(AppError::InvalidInput(format!(
                "Trim range [{trim_start}, {trim_end}] exceeds clip duration {} for '{match_folder}/{clip_id}'",
                clip.duration_sec
            )));
        }

        resolved.push((clip_path, *trim_start, effective_end));
    }

    Ok(resolved)
}

fn extract_export_file_name(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let from_path = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed);
    from_path
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
}

fn load_export_meta_entries(export_dir: &Path) -> Vec<ExportMetaRecord> {
    let meta_path = export_dir.join(EXPORT_META_FILE_NAME);
    let bytes = match fs::read(&meta_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            if err.kind() != ErrorKind::NotFound {
                warn!("Failed to read export meta at {}: {err}", meta_path.display());
            }
            return Vec::new();
        }
    };

    match serde_json::from_slice::<Vec<ExportMetaRecord>>(&bytes) {
        Ok(entries) => entries,
        Err(err) => {
            warn!(
                "Corrupt export meta sidecar at {}, ignoring existing entries: {err}",
                meta_path.display()
            );
            Vec::new()
        }
    }
}

/// Atomically records export metadata into `<export_dir>/_export_meta.json`,
/// deduplicating by `file_name` (newest first) and capping at the newest 200 entries.
pub fn record_export_meta(export_dir: &Path, mut entry: ExportMetaRecord) -> Result<(), AppError> {
    let normalized_name = extract_export_file_name(&entry.file_name)
        .ok_or_else(|| {
            AppError::InvalidInput("Export metadata file_name cannot be empty".to_string())
        })?
        .to_string();
    entry.file_name = normalized_name;

    let mut entries = load_export_meta_entries(export_dir);
    entries.retain(|existing| existing.file_name != entry.file_name);
    entries.insert(0, entry);
    entries.truncate(MAX_EXPORT_META_ENTRIES);

    write_json_atomic(export_dir, EXPORT_META_FILE_NAME, &entries)
}

/// Looks up recorded export metadata by bare file name or full path.
/// Tolerant of missing or corrupt `_export_meta.json`.
pub fn find_export_meta(export_dir: &Path, file_name: &str) -> Option<ExportMetaRecord> {
    let target = extract_export_file_name(file_name)?;
    load_export_meta_entries(export_dir)
        .into_iter()
        .find(|entry| entry.file_name == target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample_event(id: &str, event_type: EventType, match_time_sec: f64, offset: f64) -> ClipEvent {
        ClipEvent {
            id: id.to_string(),
            event_type,
            match_time_sec,
            offset_in_clip_sec: offset,
            actor: "PlayerA".to_string(),
            target: "EnemyB".to_string(),
            self_inflicted: false,
        }
    }

    fn sample_clip(id: &str, match_start: f64, duration: f64, events: Vec<ClipEvent>) -> MatchClip {
        MatchClip {
            id: id.to_string(),
            file: format!("{id}.mp4"),
            match_start_sec: match_start,
            match_end_sec: match_start + duration,
            duration_sec: duration,
            trim_start_sec: 5.0_f64.min(duration / 4.0),
            trim_end_sec: (duration - 5.0).max(duration / 2.0),
            selected: true,
            favorite: false,
            events,
            audio_track_count: default_audio_track_count(),
            audio_track_labels: Vec::new(),
        }
    }

    fn sample_manifest(folder_name: &str, started_at_ms: i64, clips: Vec<MatchClip>) -> MatchManifest {
        MatchManifest {
            schema_version: 1,
            match_id: format!("match-{started_at_ms}"),
            folder_name: folder_name.to_string(),
            started_at_ms,
            map_raw: "Baltic_Main".to_string(),
            map_name: "Erangel".to_string(),
            mode: "squad-fpp".to_string(),
            player_name: "PlayerA".to_string(),
            kills: 4,
            rank: Some(3),
            match_duration_sec: 1660.0,
            clips,
        }
    }

    #[test]
    fn atomic_write_and_list_matches_sorts_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();

        let older = sample_manifest(
            "2026-12-28_18-00-00_Erangel_2K",
            1_000,
            vec![sample_clip(
                "clip_01",
                100.0,
                40.0,
                vec![sample_event("evt_1", EventType::Kill, 120.0, 20.0)],
            )],
        );
        let newer = sample_manifest(
            "2026-12-28_20-15-30_Erangel_4K_#3",
            2_000,
            vec![sample_clip(
                "clip_01",
                270.0,
                58.0,
                vec![sample_event("evt_1", EventType::Knockout, 300.0, 30.0)],
            )],
        );

        let older_dir = clips_dir.join(&older.folder_name);
        let newer_dir = clips_dir.join(&newer.folder_name);
        write_match_manifest(&older_dir, &older).unwrap();
        write_match_manifest(&newer_dir, &newer).unwrap();

        // Ensure atomic write leaves no .tmp artifact behind
        assert!(older_dir.join(EVENTS_FILE_NAME).is_file());
        assert!(!older_dir.join("events.json.tmp").exists());

        // Add corrupt directory, empty directory, and non-directory file
        let corrupt_dir = clips_dir.join("corrupt_match");
        fs::create_dir_all(&corrupt_dir).unwrap();
        fs::write(corrupt_dir.join(EVENTS_FILE_NAME), b"{not valid json").unwrap();
        fs::create_dir_all(clips_dir.join("empty_dir")).unwrap();
        fs::write(clips_dir.join("notes.txt"), b"ignore me").unwrap();

        let listed = list_matches(clips_dir).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].started_at_ms, 2_000);
        assert_eq!(listed[0].folder_name, newer.folder_name);
        assert_eq!(listed[1].started_at_ms, 1_000);
        assert_eq!(listed[1].folder_name, older.folder_name);
    }

    #[test]
    fn update_clip_clamps_trim_and_persists_favorite() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();
        let folder = "2026-12-28_20-15-30_Erangel_4K_#3";
        let manifest = sample_manifest(
            folder,
            1_798_460_130_000,
            vec![sample_clip(
                "clip_01",
                270.0,
                58.0,
                vec![sample_event("evt_1", EventType::Knockout, 300.0, 30.0)],
            )],
        );
        write_match_manifest(&clips_dir.join(folder), &manifest).unwrap();

        // Out-of-bounds trim values should clamp to [0, duration_sec]
        let updated = update_clip_state(
            clips_dir,
            folder,
            "clip_01",
            Some(-10.0),
            Some(120.0),
            Some(false),
            Some(true),
        )
        .unwrap();
        let c = &updated.clips[0];
        assert_eq!(c.trim_start_sec, 0.0);
        assert_eq!(c.trim_end_sec, 58.0);
        assert!(!c.selected);
        assert!(c.favorite);

        // Inverted bounds must still satisfy 0 <= trim_start < trim_end <= duration_sec
        let inverted = update_clip_state(
            clips_dir,
            folder,
            "clip_01",
            Some(50.0),
            Some(20.0),
            None,
            None,
        )
        .unwrap();
        let c2 = &inverted.clips[0];
        assert!(c2.trim_start_sec >= 0.0);
        assert!(c2.trim_start_sec < c2.trim_end_sec);
        assert!(c2.trim_end_sec <= c2.duration_sec);

        // Dragging only start past end preserves valid non-empty span
        let start_past_end = update_clip_state(
            clips_dir,
            folder,
            "clip_01",
            Some(58.0),
            None,
            None,
            None,
        )
        .unwrap();
        let c3 = &start_past_end.clips[0];
        assert!(c3.trim_start_sec >= 0.0);
        assert!(c3.trim_start_sec < c3.trim_end_sec);
        assert!(c3.trim_end_sec <= c3.duration_sec);

        // Verify persisted on disk
        let reloaded = list_matches(clips_dir).unwrap();
        assert!(reloaded[0].clips[0].favorite);
        assert!(!reloaded[0].clips[0].selected);
        assert_eq!(reloaded[0].clips[0].trim_start_sec, c3.trim_start_sec);
        assert_eq!(reloaded[0].clips[0].trim_end_sec, c3.trim_end_sec);
    }

    #[test]
    fn apply_match_retain_window_recomputes_all_clips() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();
        let folder = "2026-12-28_20-15-30_Erangel_4K_#3";
        let clip1 = sample_clip(
            "clip_01",
            270.0,
            58.0,
            vec![
                sample_event("evt_1", EventType::Knockout, 300.0, 30.0),
                sample_event("evt_2", EventType::Kill, 318.0, 48.0),
            ],
        );
        let clip2 = sample_clip(
            "clip_02",
            500.0,
            20.0,
            vec![sample_event("evt_3", EventType::Death, 505.0, 5.0)],
        );
        let manifest = sample_manifest(folder, 1_798_460_130_000, vec![clip1, clip2]);
        write_match_manifest(&clips_dir.join(folder), &manifest).unwrap();

        let updated = apply_match_retain_window(clips_dir, folder, 10.0, 4.0).unwrap();
        assert_eq!(updated.clips.len(), 2);

        // clip_01: first offset 30 - 10 = 20, last offset 48 + 4 = 52 (within 0..58)
        assert!((updated.clips[0].trim_start_sec - 20.0).abs() < 1e-6);
        assert!((updated.clips[0].trim_end_sec - 52.0).abs() < 1e-6);

        // clip_02: first offset 5 - 10 -> clamped to 0, last offset 5 + 4 = 9 (within 0..20)
        assert!((updated.clips[1].trim_start_sec - 0.0).abs() < 1e-6);
        assert!((updated.clips[1].trim_end_sec - 9.0).abs() < 1e-6);

        // Persisted to disk
        let reloaded = list_matches(clips_dir).unwrap();
        assert_eq!(reloaded[0].clips[0].trim_start_sec, updated.clips[0].trim_start_sec);
        assert_eq!(reloaded[0].clips[1].trim_end_sec, updated.clips[1].trim_end_sec);
    }

    #[test]
    fn montage_draft_prunes_deleted_clips_and_keeps_local_trims() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();
        let folder = "2026-12-28_20-15-30_Erangel_4K_#3";
        let match_dir = clips_dir.join(folder);

        let mut clip1 = sample_clip(
            "clip_01",
            100.0,
            40.0,
            vec![sample_event("evt_1", EventType::Knockout, 120.0, 20.0)],
        );
        clip1.trim_start_sec = 5.0;
        clip1.trim_end_sec = 30.0;

        let mut clip2 = sample_clip(
            "clip_02",
            270.0,
            58.0,
            vec![sample_event("evt_2", EventType::Kill, 300.0, 30.0)],
        );
        clip2.trim_start_sec = 15.0;
        clip2.trim_end_sec = 53.0;

        let manifest = sample_manifest(folder, 1_798_460_130_000, vec![clip1, clip2]);
        write_match_manifest(&match_dir, &manifest).unwrap();
        fs::write(match_dir.join("clip_01.mp4"), b"mp4-1").unwrap();
        fs::write(match_dir.join("clip_02.mp4"), b"mp4-2").unwrap();

        let draft = MontageDraft {
            schema_version: 1,
            items: vec![
                MontageItem {
                    id: "m_1".to_string(),
                    match_folder: folder.to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 2.0,
                    trim_end_sec: 25.0,
                },
                MontageItem {
                    id: "m_2".to_string(),
                    match_folder: folder.to_string(),
                    clip_id: "clip_02".to_string(),
                    trim_start_sec: 12.0,
                    trim_end_sec: 50.0,
                },
                MontageItem {
                    id: "m_3".to_string(),
                    match_folder: "deleted_match_folder".to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 0.0,
                    trim_end_sec: 10.0,
                },
                MontageItem {
                    id: "m_4".to_string(),
                    match_folder: folder.to_string(),
                    clip_id: "clip_02".to_string(),
                    trim_start_sec: -3.0,
                    trim_end_sec: 200.0,
                },
            ],
        };
        save_montage_draft(clips_dir, &draft).unwrap();
        assert!(!clips_dir.join("_montage_draft.json.tmp").exists());

        // Delete clip_01 from source match
        let after_del = delete_clip(clips_dir, folder, "clip_01").unwrap();
        assert!(after_del.is_some());
        assert!(!match_dir.join("clip_01.mp4").exists());

        // Reload montage draft: m_1 (deleted clip) & m_3 (missing match) pruned;
        // m_2 retains its montage-local trim 12..50 independently of events.json (15..53);
        // m_4 out-of-bounds trim is clamped to 0..58.
        let loaded = load_montage_draft(clips_dir).unwrap();
        assert_eq!(loaded.schema_version, 1);
        assert_eq!(loaded.items.len(), 2);
        assert_eq!(loaded.items[0].id, "m_2");
        assert_eq!(loaded.items[0].trim_start_sec, 12.0);
        assert_eq!(loaded.items[0].trim_end_sec, 50.0);
        assert_eq!(loaded.items[1].id, "m_4");
        assert_eq!(loaded.items[1].trim_start_sec, 0.0);
        assert_eq!(loaded.items[1].trim_end_sec, 58.0);

        // Source events.json clip_02 trim remains untouched at 15..53
        let matches = list_matches(clips_dir).unwrap();
        assert_eq!(matches[0].clips.len(), 1);
        assert_eq!(matches[0].clips[0].trim_start_sec, 15.0);
        assert_eq!(matches[0].clips[0].trim_end_sec, 53.0);
    }

    #[test]
    fn unique_export_path_appends_incrementing_suffix() {
        let tmp = tempfile::tempdir().unwrap();
        let export_dir = tmp.path();
        let now_ms = 1_798_460_130_000;
        let label = r#"Erangel: 吃鸡/高光*?"<>|"#;

        let p1 = next_unique_export_path(export_dir, label, now_ms);
        let name1 = p1.file_name().unwrap().to_str().unwrap();
        assert!(name1.starts_with("PUBGAutoRec_"));
        assert!(name1.ends_with(".mp4"));
        assert!(!name1.chars().any(|c| r#"/\:*?"<>|"#.contains(c)));

        fs::write(&p1, b"video-1").unwrap();

        let p2 = next_unique_export_path(export_dir, label, now_ms);
        let name2 = p2.file_name().unwrap().to_str().unwrap();
        assert!(name2.ends_with("_2.mp4"));
        assert!(!name2.chars().any(|c| r#"/\:*?"<>|"#.contains(c)));

        fs::write(&p2, b"video-2").unwrap();

        let p3 = next_unique_export_path(export_dir, label, now_ms);
        let name3 = p3.file_name().unwrap().to_str().unwrap();
        assert!(name3.ends_with("_3.mp4"));

        // Empty / all-illegal label falls back cleanly
        let p_empty = next_unique_export_path(export_dir, ":::***", now_ms);
        let name_empty = p_empty.file_name().unwrap().to_str().unwrap();
        assert!(name_empty.ends_with("_Highlight.mp4"));
    }

    #[test]
    fn delete_last_clip_removes_match_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();
        let folder = "2026-12-28_20-15-30_Erangel_2K";
        let match_dir = clips_dir.join(folder);

        let manifest = sample_manifest(
            folder,
            1_798_460_130_000,
            vec![
                sample_clip(
                    "clip_01",
                    100.0,
                    30.0,
                    vec![sample_event("evt_1", EventType::Kill, 115.0, 15.0)],
                ),
                sample_clip(
                    "clip_02",
                    200.0,
                    30.0,
                    vec![sample_event("evt_2", EventType::Kill, 215.0, 15.0)],
                ),
            ],
        );
        write_match_manifest(&match_dir, &manifest).unwrap();
        fs::write(match_dir.join("clip_01.mp4"), b"mp4-1").unwrap();
        fs::write(match_dir.join("clip_02.mp4"), b"mp4-2").unwrap();

        let remaining = delete_clip(clips_dir, folder, "clip_01").unwrap();
        assert!(remaining.is_some());
        assert_eq!(remaining.unwrap().clips.len(), 1);
        assert!(match_dir.is_dir());
        assert!(!match_dir.join("clip_01.mp4").exists());

        // Removing last clip deletes entire match directory and returns None
        let after_last = delete_clip(clips_dir, folder, "clip_02").unwrap();
        assert!(after_last.is_none());
        assert!(!match_dir.exists());

        // delete_match removes full directory and is idempotent if already gone
        let folder2 = "2026-12-28_21-00-00_Rondo_1K";
        let match_dir2 = clips_dir.join(folder2);
        write_match_manifest(&match_dir2, &sample_manifest(folder2, 1_798_463_000_000, vec![])).unwrap();
        assert!(match_dir2.is_dir());
        delete_match(clips_dir, folder2).unwrap();
        assert!(!match_dir2.exists());
        delete_match(clips_dir, folder2).unwrap();
    }

    #[test]
    fn resolve_clip_paths_validates_files_and_bounds() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();
        let folder = "2026-12-28_20-15-30_Erangel_4K_#3";
        let match_dir = clips_dir.join(folder);

        let manifest = sample_manifest(
            folder,
            1_798_460_130_000,
            vec![
                sample_clip(
                    "clip_01",
                    270.0,
                    58.0,
                    vec![sample_event("evt_1", EventType::Knockout, 300.0, 30.0)],
                ),
                sample_clip(
                    "clip_02",
                    400.0,
                    30.0,
                    vec![sample_event("evt_2", EventType::Kill, 415.0, 15.0)],
                ),
            ],
        );
        write_match_manifest(&match_dir, &manifest).unwrap();
        // Create clip_01.mp4 but deliberately omit clip_02.mp4
        fs::write(match_dir.join("clip_01.mp4"), b"fake-mp4-bytes").unwrap();

        // Happy path
        let ok = resolve_clip_paths(
            clips_dir,
            &[(folder.to_string(), "clip_01".to_string(), 10.0, 50.0)],
        )
        .unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].0, match_dir.join("clip_01.mp4"));
        assert_eq!(ok[0].1, 10.0);
        assert_eq!(ok[0].2, 50.0);

        // Empty list rejected
        assert!(matches!(
            resolve_clip_paths(clips_dir, &[]),
            Err(AppError::InvalidInput(_))
        ));

        // Path traversal rejected
        assert!(matches!(
            resolve_clip_paths(
                clips_dir,
                &[("../escape".to_string(), "clip_01".to_string(), 0.0, 10.0)]
            ),
            Err(AppError::InvalidInput(_))
        ));

        // Unknown match rejected
        assert!(matches!(
            resolve_clip_paths(
                clips_dir,
                &[("no_such_match".to_string(), "clip_01".to_string(), 0.0, 10.0)]
            ),
            Err(AppError::InvalidInput(_))
        ));

        // Unknown clip rejected
        assert!(matches!(
            resolve_clip_paths(
                clips_dir,
                &[(folder.to_string(), "clip_99".to_string(), 0.0, 10.0)]
            ),
            Err(AppError::InvalidInput(_))
        ));

        // Missing MP4 file rejected
        assert!(matches!(
            resolve_clip_paths(
                clips_dir,
                &[(folder.to_string(), "clip_02".to_string(), 0.0, 10.0)]
            ),
            Err(AppError::InvalidInput(_))
        ));

        // Invalid trim bounds rejected: negative, equal, inverted, NaN, past duration
        for (s, e) in [
            (-1.0, 10.0),
            (10.0, 10.0),
            (20.0, 10.0),
            (f64::NAN, 10.0),
            (60.0, 70.0),
        ] {
            assert!(
                matches!(
                    resolve_clip_paths(
                        clips_dir,
                        &[(folder.to_string(), "clip_01".to_string(), s, e)]
                    ),
                    Err(AppError::InvalidInput(_))
                ),
                "expected InvalidInput for ({s}, {e})"
            );
        }
    }

    #[test]
    fn path_traversal_rejected_across_library_operations() {
        let tmp = tempfile::tempdir().unwrap();
        let clips_dir = tmp.path();

        for bad in ["", "   ", ".", "..", "../etc", "a/b", r"a\b", "C:match", "foo..bar"] {
            assert!(
                matches!(validate_safe_folder_name(bad), Err(AppError::InvalidInput(_))),
                "expected rejection for {bad:?}"
            );
            assert!(matches!(
                update_clip_state(clips_dir, bad, "clip_01", None, None, None, None),
                Err(AppError::InvalidInput(_))
            ));
            assert!(matches!(
                apply_match_retain_window(clips_dir, bad, 10.0, 5.0),
                Err(AppError::InvalidInput(_))
            ));
            assert!(matches!(
                delete_clip(clips_dir, bad, "clip_01"),
                Err(AppError::InvalidInput(_))
            ));
            assert!(matches!(
                delete_match(clips_dir, bad),
                Err(AppError::InvalidInput(_))
            ));
            let bad_draft = MontageDraft {
                schema_version: 1,
                items: vec![MontageItem {
                    id: "m_bad".to_string(),
                    match_folder: bad.to_string(),
                    clip_id: "clip_01".to_string(),
                    trim_start_sec: 0.0,
                    trim_end_sec: 5.0,
                }],
            };
            assert!(matches!(
                save_montage_draft(clips_dir, &bad_draft),
                Err(AppError::InvalidInput(_))
            ));
        }

        assert!(validate_safe_folder_name("2026-12-28_20-15-30_Erangel_4K_#3").is_ok());
        assert!(validate_safe_folder_name("clip_01.mp4").is_ok());
    }

    #[test]
    fn list_exported_videos_and_storage_stats() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_dir = tmp.path().join("cache");
        let clips_dir = tmp.path().join("clips");
        let export_dir = tmp.path().join("exports");

        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(clips_dir.join("match_a")).unwrap();
        fs::create_dir_all(&export_dir).unwrap();

        fs::write(cache_dir.join("raw.mp4"), vec![0u8; 100]).unwrap();
        fs::write(clips_dir.join("match_a/clip_01.mp4"), vec![0u8; 250]).unwrap();
        fs::write(clips_dir.join("match_a/events.json"), vec![0u8; 50]).unwrap();

        let older_path = export_dir.join("PUBGAutoRec_older.mp4");
        let newer_path = export_dir.join("PUBGAutoRec_newer.mp4");
        let temp_path = export_dir.join("PUBGAutoRec_wip.tmp.mp4");
        let ignored_path = export_dir.join("readme.txt");

        let f_old = File::create(&older_path).unwrap();
        f_old.set_len(400).unwrap();
        f_old
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();

        let f_new = File::create(&newer_path).unwrap();
        f_new.set_len(600).unwrap();
        f_new
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_500))
            .unwrap();

        fs::write(&temp_path, vec![0u8; 30]).unwrap();
        fs::write(&ignored_path, vec![0u8; 20]).unwrap();

        let videos = list_exported_videos(&export_dir).unwrap();
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].file_name, "PUBGAutoRec_newer.mp4");
        assert_eq!(videos[0].size_bytes, 600);
        assert_eq!(videos[0].modified_ms, 1_700_000_500_000);
        assert_eq!(videos[1].file_name, "PUBGAutoRec_older.mp4");
        assert_eq!(videos[1].size_bytes, 400);
        assert_eq!(videos[1].modified_ms, 1_700_000_000_000);

        let stats = compute_storage_stats(&cache_dir, &clips_dir, &export_dir);
        assert_eq!(stats.cache_bytes, 100);
        assert_eq!(stats.clips_bytes, 300);
        assert_eq!(stats.exports_bytes, 1050);

        // Missing dirs yield zeros without error
        let missing = tmp.path().join("does_not_exist");
        let empty_stats = compute_storage_stats(&missing, &missing, &missing);
        assert_eq!(empty_stats, StorageStats::default());
        assert!(list_exported_videos(&missing).unwrap().is_empty());
        assert!(list_matches(&missing).unwrap().is_empty());
        assert_eq!(load_montage_draft(&missing).unwrap(), MontageDraft::default());
    }

    #[test]
    fn planned_clip_converts_to_match_clip_with_default_flags() {
        let planned = PlannedClip {
            id: "clip_01".to_string(),
            file: "clip_01.mp4".to_string(),
            match_start_sec: 270.0,
            match_end_sec: 328.0,
            video_start_sec: 370.0,
            video_end_sec: 428.0,
            duration_sec: 58.0,
            trim_start_sec: 15.0,
            trim_end_sec: 53.0,
            events: vec![PlannedEvent {
                id: "evt_1".to_string(),
                event_type: EventType::Knockout,
                match_time_sec: 300.0,
                offset_in_clip_sec: 30.0,
                actor: "PlayerA".to_string(),
                target: "EnemyB".to_string(),
                self_inflicted: false,
            }],
        };

        let clip = MatchClip::from(planned);
        assert_eq!(clip.id, "clip_01");
        assert_eq!(clip.file, "clip_01.mp4");
        assert_eq!(clip.duration_sec, 58.0);
        assert_eq!(clip.trim_start_sec, 15.0);
        assert_eq!(clip.trim_end_sec, 53.0);
        assert!(clip.selected);
        assert!(!clip.favorite);
        assert_eq!(clip.events.len(), 1);
        assert_eq!(clip.events[0].event_type, EventType::Knockout);

        let default_draft = MontageDraft::default();
        assert_eq!(default_draft.schema_version, 1);
        assert!(default_draft.items.is_empty());
    }

    #[test]
    fn export_meta_roundtrips_and_caps_at_200_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let export_dir = tmp.path().join("exports");

        // Missing dir/file returns None cleanly
        assert_eq!(find_export_meta(&export_dir, "missing.mp4"), None);

        for i in 1..=205_u32 {
            let entry = ExportMetaRecord {
                file_name: format!("PUBGAutoRec_export_{i:03}.mp4"),
                map_name: Some(format!("Map_{i}")),
                kills: Some(i % 20),
                rank: Some((i % 10) + 1),
                label: format!("Label_{i}"),
                created_at_ms: 1_798_460_000_000 + i64::from(i) * 1_000,
            };
            record_export_meta(&export_dir, entry).unwrap();
        }

        // Atomic write should not leave a temp file behind
        assert!(export_dir.join(EXPORT_META_FILE_NAME).is_file());
        assert!(!export_dir.join("_export_meta.json.tmp").exists());

        // Entry 205 is present and queryable via bare name, Unix path, and Windows path
        let found_bare = find_export_meta(&export_dir, "PUBGAutoRec_export_205.mp4").unwrap();
        assert_eq!(found_bare.map_name.as_deref(), Some("Map_205"));
        assert_eq!(found_bare.kills, Some(5));
        assert_eq!(found_bare.rank, Some(6));
        assert_eq!(found_bare.label, "Label_205");

        let full_unix = export_dir.join("PUBGAutoRec_export_205.mp4");
        assert_eq!(
            find_export_meta(&export_dir, full_unix.to_str().unwrap()),
            Some(found_bare.clone())
        );
        assert_eq!(
            find_export_meta(&export_dir, r"D:\PUBGAutoRec\exports\PUBGAutoRec_export_205.mp4"),
            Some(found_bare)
        );

        // Oldest 5 entries evicted; entry 6 retained at cap boundary (200 entries total)
        assert_eq!(find_export_meta(&export_dir, "PUBGAutoRec_export_001.mp4"), None);
        assert_eq!(find_export_meta(&export_dir, "PUBGAutoRec_export_005.mp4"), None);
        assert!(find_export_meta(&export_dir, "PUBGAutoRec_export_006.mp4").is_some());
        assert_eq!(load_export_meta_entries(&export_dir).len(), 200);

        // Deduplicates by file_name, moving updated record to newest slot without exceeding 200
        let updated_200 = ExportMetaRecord {
            file_name: "PUBGAutoRec_export_200.mp4".to_string(),
            map_name: Some("Erangel".to_string()),
            kills: Some(12),
            rank: Some(1),
            label: "ChickenDinner".to_string(),
            created_at_ms: 1_798_500_000_000,
        };
        record_export_meta(&export_dir, updated_200.clone()).unwrap();
        let all = load_export_meta_entries(&export_dir);
        assert_eq!(all.len(), 200);
        assert_eq!(all[0], updated_200);
        assert_eq!(
            find_export_meta(&export_dir, "PUBGAutoRec_export_200.mp4"),
            Some(updated_200)
        );

        // Corrupt _export_meta.json returns None gracefully and recovers on next write
        fs::write(export_dir.join(EXPORT_META_FILE_NAME), b"{corrupt").unwrap();
        assert_eq!(find_export_meta(&export_dir, "PUBGAutoRec_export_205.mp4"), None);
        let recovered = ExportMetaRecord {
            file_name: "PUBGAutoRec_recovered.mp4".to_string(),
            map_name: Some("Miramar".to_string()),
            kills: Some(7),
            rank: Some(2),
            label: "Miramar".to_string(),
            created_at_ms: 1_798_500_100_000,
        };
        record_export_meta(&export_dir, recovered.clone()).unwrap();
        assert_eq!(
            find_export_meta(&export_dir, "PUBGAutoRec_recovered.mp4"),
            Some(recovered)
        );
    }

    #[test]
    fn legacy_match_clip_without_audio_track_fields_defaults_to_single_track() {
        let raw = r#"{
            "id": "clip_01", "file": "clip_01.mp4",
            "match_start_sec": 10.0, "match_end_sec": 50.0,
            "duration_sec": 40.0, "trim_start_sec": 5.0, "trim_end_sec": 35.0,
            "selected": true, "favorite": false, "events": []
        }"#;
        let clip: MatchClip = serde_json::from_str(raw).unwrap();
        assert_eq!(clip.audio_track_count, 1);
        assert!(clip.audio_track_labels.is_empty());
    }
}
