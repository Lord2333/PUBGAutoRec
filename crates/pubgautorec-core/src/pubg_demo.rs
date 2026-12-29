use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use chrono::{Local, TimeZone, Utc};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::AppError;

/// Classification of a PUBG highlight/fail event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    Knockout,
    Kill,
    Knocked,
    Death,
    Manual,
}

/// Result of inspecting a PUBG `Demos/<match>` directory to see whether the replay
/// has finished flushing and is safe to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemoReadiness {
    Ready,
    NotReady(String),
}

/// A single self-relevant event extracted from a PUBG replay directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawDemoEvent {
    pub event_type: EventType,
    pub match_time_sec: f64,
    pub actor: String,
    pub target: String,
    pub self_inflicted: bool,
}

/// Metadata and extracted self-relevant events for a completed PUBG match replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedDemo {
    pub match_id: String,
    pub started_at_ms: i64,
    pub match_duration_sec: f64,
    pub map_raw: String,
    pub map_name: String,
    pub mode: String,
    pub player_name: String,
    pub kills: u32,
    #[serde(default)]
    pub summary_kills: Option<u32>,
    pub rank: Option<u32>,
    #[serde(default)]
    pub identity_tier: Option<String>,
    pub events: Vec<RawDemoEvent>,
}

#[derive(Debug, Deserialize)]
struct ReplayInfo {
    #[serde(rename = "FriendlyName", default)]
    friendly_name: String,
    #[serde(rename = "Timestamp", default)]
    timestamp: i64,
    #[serde(rename = "LengthInMS", default)]
    length_in_ms: i64,
    #[serde(rename = "bIsLive", default)]
    is_live: bool,
    #[serde(rename = "bIncomplete", default)]
    is_incomplete: bool,
    #[serde(rename = "MapName", default)]
    map_name: String,
    #[serde(rename = "Mode", default)]
    mode: String,
    #[serde(rename = "RecordUserNickName", default)]
    record_user_nick_name: String,
    #[serde(rename = "RecordUserId", default)]
    record_user_id: String,
    #[serde(rename = "bAllDeadOrWin", default)]
    all_dead_or_win: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventFileKind {
    Groggy,
    Kill,
    ReplaySummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdentityTier {
    NetId,
    Md5NetId,
    Nickname,
}

impl IdentityTier {
    fn as_str(self) -> &'static str {
        match self {
            IdentityTier::NetId => "net_id",
            IdentityTier::Md5NetId => "md5_net_id",
            IdentityTier::Nickname => "nickname",
        }
    }

    fn priority(self) -> u8 {
        match self {
            IdentityTier::NetId => 3,
            IdentityTier::Md5NetId => 2,
            IdentityTier::Nickname => 1,
        }
    }
}

#[derive(Debug, Clone)]
struct PlayerIdentity {
    net_id: Option<String>,
    record_user_id_md5: Option<String>,
    nicknames: Vec<String>,
}

impl PlayerIdentity {
    fn new(
        net_id: Option<String>,
        record_user_id_md5: Option<String>,
        nicknames: Vec<String>,
    ) -> Self {
        let net_id = net_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            net_id,
            record_user_id_md5,
            nicknames,
        }
    }

    fn is_empty(&self) -> bool {
        self.net_id.is_none() && self.record_user_id_md5.is_none() && self.nicknames.is_empty()
    }

    fn matches(&self, event_net_id: &str, event_name: &str) -> (bool, Option<IdentityTier>) {
        let clean_net_id = event_net_id.trim();

        // Tier 1: authoritative NetId match (never falls through to nickname on mismatch).
        if let Some(ref my_net_id) = self.net_id {
            if !clean_net_id.is_empty() {
                return (clean_net_id == my_net_id, Some(IdentityTier::NetId));
            }
        }

        // Tier 2: MD5(NetId) fallback when Pass 1 did not yield a plaintext NetId.
        if self.net_id.is_none() {
            if let Some(ref my_md5) = self.record_user_id_md5 {
                if !clean_net_id.is_empty() {
                    let digest = format!("{:x}", Md5::digest(clean_net_id.as_bytes()));
                    return (digest == *my_md5, Some(IdentityTier::Md5NetId));
                }
            }
        }

        // Tier 3: clan-tag-stripped & raw nickname comparison when NetId cannot decide.
        if name_matches_candidates(event_name, &self.nicknames) {
            (true, Some(IdentityTier::Nickname))
        } else {
            (false, None)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EventParticipants {
    actor_net_id: String,
    actor_name: String,
    target_net_id: String,
    target_name: String,
}

#[derive(Debug, Clone)]
struct SummaryCandidate {
    is_populated: bool,
    time1_ms: i64,
    numeric_suffix: Option<u64>,
    kills: Option<u32>,
    rank: Option<u32>,
    record_user_net_id: Option<String>,
}

struct ParsedEventFile {
    file_name: String,
    outer: Map<String, Value>,
}

/// Strips a leading PUBG clan tag of the form `[TAG] ` (non-empty brackets followed by
/// one or more whitespace characters) from a player name without allocating.
///
/// Names without whitespace after the closing bracket (such as `"[NoSpace]Nick"`) are
/// returned unchanged (trimmed).
pub fn strip_clan_tag(name: &str) -> &str {
    let trimmed = name.trim();
    let Some(rest_after_open) = trimmed.strip_prefix('[') else {
        return trimmed;
    };
    let Some(close_idx) = rest_after_open.find(']') else {
        return trimmed;
    };
    if close_idx == 0 {
        return trimmed;
    }
    let after_close = &rest_after_open[close_idx + 1..];
    let stripped = after_close.trim_start();
    if stripped.len() < after_close.len() && !stripped.is_empty() {
        stripped
    } else {
        trimmed
    }
}

/// Checks whether a PUBG replay directory has finished recording and writing `PUBG.replayinfo`.
///
/// Returns `DemoReadiness::Ready` only when `PUBG.replayinfo` exists, parses cleanly,
/// and reports `bIsLive == false && bIncomplete == false && LengthInMS > 0`.
pub fn check_demo_readiness(demo_dir: &Path) -> DemoReadiness {
    let info_path = match find_child_ci(demo_dir, "PUBG.replayinfo") {
        Some(p) => p,
        None => return DemoReadiness::NotReady("PUBG.replayinfo does not exist".to_string()),
    };

    let bytes = match fs::read(&info_path) {
        Ok(b) => b,
        Err(e) => {
            return DemoReadiness::NotReady(format!("failed to read PUBG.replayinfo: {e}"));
        }
    };

    let json_slice = match extract_json_slice(&bytes) {
        Ok(s) => s,
        Err(e) => {
            return DemoReadiness::NotReady(format!("failed to unwrap PUBG.replayinfo JSON: {e}"));
        }
    };

    let info: ReplayInfo = match serde_json::from_str(json_slice) {
        Ok(v) => v,
        Err(e) => {
            return DemoReadiness::NotReady(format!("failed to parse PUBG.replayinfo JSON: {e}"));
        }
    };

    if info.is_live {
        return DemoReadiness::NotReady("replay is still live (bIsLive=true)".to_string());
    }
    if info.is_incomplete {
        return DemoReadiness::NotReady("replay is incomplete (bIncomplete=true)".to_string());
    }
    if info.length_in_ms <= 0 {
        return DemoReadiness::NotReady(format!(
            "replay has non-positive duration (LengthInMS={})",
            info.length_in_ms
        ));
    }

    DemoReadiness::Ready
}

/// Parses a completed PUBG `Demos/<match>` directory into structured match metadata and events.
pub fn parse_demo_dir(
    demo_dir: &Path,
    nickname_override: Option<&str>,
) -> Result<ParsedDemo, AppError> {
    let info_path = find_child_ci(demo_dir, "PUBG.replayinfo").ok_or_else(|| {
        AppError::Parse(format!(
            "PUBG.replayinfo not found in {}",
            demo_dir.display()
        ))
    })?;

    let info_bytes = fs::read(&info_path)?;
    let info_json = extract_json_slice(&info_bytes)?;
    let replay_info: ReplayInfo = serde_json::from_str(info_json)?;

    let match_id = {
        let friendly = replay_info.friendly_name.trim();
        if !friendly.is_empty() {
            friendly.to_string()
        } else {
            demo_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string()
        }
    };

    let map_raw = replay_info.map_name.trim().to_string();
    let map_name = map_codename_to_display(&map_raw);
    let mode = replay_info.mode.trim().to_string();
    let match_duration_sec = (replay_info.length_in_ms.max(0) as f64) / 1000.0;

    // Strictly preserve Option (a): use RecordUserNickName when non-empty; ONLY fall back
    // to nickname_override when RecordUserNickName is empty.
    let player_name = {
        let recorded = replay_info.record_user_nick_name.trim();
        if !recorded.is_empty() {
            recorded.to_string()
        } else {
            nickname_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("")
                .to_string()
        }
    };
    let record_user_id_md5 = normalize_md5_hex(&replay_info.record_user_id);
    let me_nicknames = build_nickname_candidates(&player_name);

    let events_dir = find_child_ci(demo_dir, "events").filter(|p| p.is_dir());
    let data_dir = find_child_ci(demo_dir, "data").filter(|p| p.is_dir());

    let mut parsed_event_files: Vec<ParsedEventFile> = Vec::new();
    if let Some(ref ev_dir) = events_dir {
        for path in list_files_natural_sorted(ev_dir) {
            let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(json_str) = extract_json_slice(&bytes) else {
                continue;
            };
            let Ok(outer) = serde_json::from_str::<Map<String, Value>>(json_str) else {
                continue;
            };
            parsed_event_files.push(ParsedEventFile {
                file_name: file_name.to_string(),
                outer,
            });
        }
    }

    // Pass 1: Aggregate all ReplaySummary* snapshots and choose the best final populated snapshot.
    let mut summary_candidates: Vec<SummaryCandidate> = Vec::new();
    for ev in &parsed_event_files {
        if classify_event_file(&ev.file_name, &ev.outer) != Some(EventFileKind::ReplaySummary) {
            continue;
        }
        if let Ok(summary_val) = load_summary_payload(&ev.outer, &ev.file_name, data_dir.as_deref())
        {
            let time1_ms = extract_event_time_ms(&ev.outer);
            let numeric_suffix = natural_numeric_suffix(&ev.file_name);
            if let Some(cand) = extract_summary_candidate(
                &summary_val,
                &me_nicknames,
                record_user_id_md5.as_deref(),
                time1_ms,
                numeric_suffix,
            ) {
                summary_candidates.push(cand);
            }
        }
    }

    // Fallback scan `data/ReplaySummary*` when `events/ReplaySummary*` yielded no populated candidate.
    if !summary_candidates.iter().any(|c| c.is_populated) {
        if let Some(ref d_dir) = data_dir {
            for path in list_files_natural_sorted(d_dir) {
                let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !file_name.to_ascii_lowercase().starts_with("replaysummary") {
                    continue;
                }
                if let Ok(summary_val) = read_legacy_json_value(&path) {
                    let numeric_suffix = natural_numeric_suffix(file_name);
                    if let Some(cand) = extract_summary_candidate(
                        &summary_val,
                        &me_nicknames,
                        record_user_id_md5.as_deref(),
                        0,
                        numeric_suffix,
                    ) {
                        summary_candidates.push(cand);
                    }
                }
            }
        }
    }

    let best_summary = summary_candidates
        .iter()
        .max_by_key(|c| (c.is_populated, c.time1_ms, c.numeric_suffix));
    let summary_kills = best_summary.and_then(|c| if c.is_populated { c.kills } else { None });
    let summary_rank = best_summary.and_then(|c| if c.is_populated { c.rank } else { None });
    let record_user_net_id = best_summary
        .and_then(|c| c.record_user_net_id.clone())
        .or_else(|| {
            summary_candidates
                .iter()
                .filter(|c| c.record_user_net_id.is_some())
                .max_by_key(|c| (c.is_populated, c.time1_ms, c.numeric_suffix))
                .and_then(|c| c.record_user_net_id.clone())
        });

    let identity = PlayerIdentity::new(record_user_net_id, record_user_id_md5, me_nicknames);

    // Pass 2: Parse combat events (DBNO* / groggy* / kill* / inner bDBNO:true) using 3-tier identity.
    let mut events: Vec<RawDemoEvent> = Vec::new();
    let mut matched_tier: Option<IdentityTier> = None;

    for ev in &parsed_event_files {
        if identity.is_empty() {
            continue;
        }

        let (kind, participants) = match classify_event_file(&ev.file_name, &ev.outer) {
            Some(EventFileKind::ReplaySummary) => continue,
            Some(kind @ (EventFileKind::Groggy | EventFileKind::Kill)) => {
                let Ok(p) = parse_event_payload(&ev.outer, &ev.file_name, data_dir.as_deref())
                else {
                    continue;
                };
                (kind, p)
            }
            None => {
                let Ok(inner_map) =
                    load_event_inner_map(&ev.outer, &ev.file_name, data_dir.as_deref())
                else {
                    continue;
                };
                if !has_bool_true_ci(&inner_map, "bDBNO") {
                    continue;
                }
                let Ok(p) = extract_event_participants(&inner_map) else {
                    continue;
                };
                (EventFileKind::Groggy, p)
            }
        };

        let match_time_sec = extract_event_time_sec(&ev.outer);
        if let Some((demo_ev, tier)) =
            classify_self_event(kind, match_time_sec, &identity, participants)
        {
            matched_tier = pick_higher_tier(matched_tier, tier);
            events.push(demo_ev);
        }
    }

    events.sort_by(|a, b| a.match_time_sec.total_cmp(&b.match_time_sec));

    let kill_event_count = events
        .iter()
        .filter(|e| e.event_type == EventType::Kill)
        .count() as u32;
    let has_self_death = events.iter().any(|e| e.event_type == EventType::Death);

    let kills = summary_kills.unwrap_or(kill_event_count);
    let rank = summary_rank.or(
        if replay_info.all_dead_or_win
            && is_solo_mode(&mode)
            && !events.is_empty()
            && !has_self_death
        {
            Some(1)
        } else {
            None
        },
    );

    Ok(ParsedDemo {
        match_id,
        started_at_ms: replay_info.timestamp,
        match_duration_sec,
        map_raw,
        map_name,
        mode,
        player_name,
        kills,
        summary_kills,
        rank,
        identity_tier: matched_tier.map(|t| t.as_str().to_string()),
        events,
    })
}

/// Maps a PUBG internal map codename (e.g. `Baltic_Main`) to a human-readable map name.
///
/// Unknown codenames have any trailing `_Main` suffix stripped and Windows-illegal
/// characters sanitized.
pub fn map_codename_to_display(map_raw: &str) -> String {
    let trimmed = map_raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "baltic_main" | "baltic" | "erangel_main" | "erangel" => return "Erangel".to_string(),
        "desert_main" | "desert" => return "Miramar".to_string(),
        "savage_main" | "savage" => return "Sanhok".to_string(),
        "dihorotok_main" | "dihorotok" => return "Vikendi".to_string(),
        "tiger_main" | "tiger" => return "Taego".to_string(),
        "kiki_main" | "kiki" => return "Deston".to_string(),
        "neon_main" | "neon" => return "Rondo".to_string(),
        "chimera_main" | "chimera" => return "Paramo".to_string(),
        "summerland_main" | "summerland" => return "Karakin".to_string(),
        "heaven_main" | "heaven" => return "Haven".to_string(),
        _ => {}
    }

    let without_main = if trimmed.len() >= 5
        && trimmed.as_bytes()[trimmed.len() - 5..].eq_ignore_ascii_case(b"_main")
    {
        &trimmed[..trimmed.len() - 5]
    } else {
        trimmed
    };

    if without_main.trim().is_empty() {
        return "Unknown".to_string();
    }

    let sanitized = sanitize_windows_name(without_main);
    if sanitized.is_empty() || sanitized == "_" {
        "Unknown".to_string()
    } else {
        sanitized
    }
}

/// Replaces Windows-illegal path characters (`/ \ : * ? " < > |` and control characters)
/// with `_`, strips trailing spaces/dots, and guards against reserved Windows device names.
pub fn sanitize_windows_name(input: &str) -> String {
    let replaced: String = input
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();

    let trimmed = replaced.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return "_".to_string();
    }

    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if is_windows_reserved_device_name(stem) {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

/// Formats a match archive folder name as `YYYY-MM-DD_HH-MM-SS_<MapName>_<Kills>K[_#Rank]`
/// using the local timezone and Windows-safe naming.
pub fn format_match_folder_name(
    started_at_ms: i64,
    map_name: &str,
    kills: u32,
    rank: Option<u32>,
) -> String {
    let timestamp_part = Utc
        .timestamp_millis_opt(started_at_ms)
        .single()
        .map(|utc_dt| {
            utc_dt
                .with_timezone(&Local)
                .format("%Y-%m-%d_%H-%M-%S")
                .to_string()
        })
        .unwrap_or_else(|| "1970-01-01_00-00-00".to_string());

    let safe_map = {
        let trimmed = map_name.trim();
        if trimmed.is_empty() {
            "Unknown".to_string()
        } else {
            sanitize_windows_name(trimmed)
        }
    };

    match rank {
        Some(r) if r > 0 => format!("{timestamp_part}_{safe_map}_{kills}K_#{r}"),
        _ => format!("{timestamp_part}_{safe_map}_{kills}K"),
    }
}

/// Extracts the inner `{...}` JSON slice from a UE4-wrapped buffer.
///
/// Tolerates a 4-byte little-endian UE4 length prefix (even when a length byte happens to
/// equal `0x7B` `'{'`), trailing `\0` terminators, and arbitrary leading/trailing junk bytes.
fn extract_json_slice(bytes: &[u8]) -> Result<&str, AppError> {
    if bytes.len() >= 4 {
        let declared_len = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if declared_len > 0 && (declared_len as usize) <= bytes.len() - 4 {
            let sub = &bytes[4..4 + declared_len as usize];
            let trimmed = trim_nul_and_ascii_ws(sub);
            if trimmed.first() == Some(&b'{') && trimmed.last() == Some(&b'}') {
                if let Ok(text) = std::str::from_utf8(trimmed) {
                    return Ok(text);
                }
            }
        }
    }

    let start = bytes
        .iter()
        .position(|&b| b == b'{')
        .ok_or_else(|| AppError::Parse("no opening '{' found in JSON payload".to_string()))?;
    let end = bytes
        .iter()
        .rposition(|&b| b == b'}')
        .ok_or_else(|| AppError::Parse("no closing '}' found in JSON payload".to_string()))?;

    if start > end {
        return Err(AppError::Parse(
            "closing '}' appears before opening '{' in JSON payload".to_string(),
        ));
    }

    std::str::from_utf8(&bytes[start..=end])
        .map_err(|e| AppError::Parse(format!("invalid UTF-8 in JSON payload: {e}")))
}

/// Deobfuscates a legacy PUBG `data/<id>` file:
/// skips a valid 4-byte LE length prefix, strips trailing `\0`, shifts each byte by `+1`
/// modulo 256, and extracts the `{...}` JSON object.
fn deobfuscate_legacy_data(bytes: &[u8]) -> Result<String, AppError> {
    if bytes.len() >= 4 {
        let declared_len = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if declared_len > 0 && (declared_len as usize) <= bytes.len() - 4 {
            if let Ok(candidate) = deobfuscate_slice(&bytes[4..4 + declared_len as usize]) {
                if serde_json::from_str::<Value>(&candidate).is_ok() {
                    return Ok(candidate);
                }
            }
        }
    }

    deobfuscate_slice(bytes)
}

fn deobfuscate_slice(mut payload: &[u8]) -> Result<String, AppError> {
    while payload.last() == Some(&0) {
        payload = &payload[..payload.len() - 1];
    }
    let shifted: Vec<u8> = payload.iter().map(|&b| b.wrapping_add(1)).collect();
    let json_slice = extract_json_slice(&shifted)?;
    Ok(json_slice.to_string())
}

fn trim_nul_and_ascii_ws(mut slice: &[u8]) -> &[u8] {
    while let Some(&first) = slice.first() {
        if first == 0 || first.is_ascii_whitespace() {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = slice.last() {
        if last == 0 || last.is_ascii_whitespace() {
            slice = &slice[..slice.len() - 1];
        } else {
            break;
        }
    }
    slice
}

fn decode_base64_str(raw: &str) -> Result<Vec<u8>, AppError> {
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Err(AppError::Parse("empty base64 payload".to_string()));
    }
    STANDARD
        .decode(&cleaned)
        .or_else(|_| {
            let unpadded = cleaned.trim_end_matches('=');
            STANDARD_NO_PAD.decode(unpadded)
        })
        .map_err(|e| AppError::Parse(format!("base64 decode failed: {e}")))
}

fn decode_json_map_plain_or_shifted(bytes: &[u8]) -> Option<Map<String, Value>> {
    if let Ok(json_str) = extract_json_slice(bytes) {
        if let Ok(map) = serde_json::from_str::<Map<String, Value>>(json_str) {
            return Some(map);
        }
    }
    if let Ok(deobf) = deobfuscate_legacy_data(bytes) {
        if let Ok(map) = serde_json::from_str::<Map<String, Value>>(&deobf) {
            return Some(map);
        }
    }
    None
}

fn decode_outer_data_to_map(outer: &Map<String, Value>) -> Option<Map<String, Value>> {
    let data_val = outer.get("data").or_else(|| outer.get("Data"))?;
    match data_val {
        Value::Object(map) if !map.is_empty() => Some(map.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Ok(decoded) = decode_base64_str(trimmed) {
                if let Some(map) = decode_json_map_plain_or_shifted(&decoded) {
                    return Some(map);
                }
            }
            if trimmed.starts_with('{') {
                if let Ok(map) = serde_json::from_str::<Map<String, Value>>(trimmed) {
                    return Some(map);
                }
            }
            None
        }
        _ => None,
    }
}

fn read_legacy_json_map(path: &Path) -> Result<Map<String, Value>, AppError> {
    let bytes = fs::read(path)?;
    if let Ok(deobf) = deobfuscate_legacy_data(&bytes) {
        if let Ok(map) = serde_json::from_str::<Map<String, Value>>(&deobf) {
            return Ok(map);
        }
    }
    let plain = extract_json_slice(&bytes)?;
    serde_json::from_str::<Map<String, Value>>(plain).map_err(AppError::Json)
}

fn read_legacy_json_value(path: &Path) -> Result<Value, AppError> {
    let bytes = fs::read(path)?;
    if let Ok(deobf) = deobfuscate_legacy_data(&bytes) {
        if let Ok(val) = serde_json::from_str::<Value>(&deobf) {
            return Ok(val);
        }
    }
    let plain = extract_json_slice(&bytes)?;
    serde_json::from_str::<Value>(plain).map_err(AppError::Json)
}

fn find_legacy_data_file(
    outer: &Map<String, Value>,
    file_name: &str,
    data_dir: Option<&Path>,
) -> Option<PathBuf> {
    let dir = data_dir?;
    if let Some(p) = find_child_ci(dir, file_name) {
        return Some(p);
    }
    if let Some(id) = outer
        .get("id")
        .or_else(|| outer.get("Id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(file_name))
    {
        return find_child_ci(dir, id);
    }
    None
}

fn load_event_inner_map(
    outer: &Map<String, Value>,
    file_name: &str,
    data_dir: Option<&Path>,
) -> Result<Map<String, Value>, AppError> {
    if let Some(m) = decode_outer_data_to_map(outer) {
        return Ok(m);
    }
    let legacy_path = find_legacy_data_file(outer, file_name, data_dir).ok_or_else(|| {
        AppError::Parse(format!(
            "event '{file_name}' has no decodable data field or legacy data file"
        ))
    })?;
    read_legacy_json_map(&legacy_path)
}

/// Decodes a `DBNO*`/`groggy*`/`kill*` event payload into participant NetIds and names.
///
/// Prefers Base64 `data` inside the outer event JSON (plain JSON with `+1` byte-shifted
/// fallback), falling back to legacy `data/<id>` deobfuscation. Within the ordered JSON
/// object (`preserve_order`), resolves known keys first and falls back to positional
/// values `[0]`..`[3]` when all participant keys were renamed.
fn parse_event_payload(
    outer: &Map<String, Value>,
    file_name: &str,
    data_dir: Option<&Path>,
) -> Result<EventParticipants, AppError> {
    let inner_map = load_event_inner_map(outer, file_name, data_dir)?;
    extract_event_participants(&inner_map)
}

fn extract_event_participants(map: &Map<String, Value>) -> Result<EventParticipants, AppError> {
    let named_actor_net_id =
        find_string_by_keys(map, &["instigatorNetId", "killerNetId", "attackerNetId"]);
    let named_actor_name =
        find_string_by_keys(map, &["instigatorName", "killerName", "attackerName"]);
    let named_target_net_id = find_string_by_keys(map, &["victimNetId"]);
    let named_target_name = find_string_by_keys(map, &["victimName"]);

    let has_any_known_key = named_actor_net_id.is_some()
        || named_actor_name.is_some()
        || named_target_net_id.is_some()
        || named_target_name.is_some();

    if has_any_known_key {
        return Ok(EventParticipants {
            actor_net_id: named_actor_net_id.unwrap_or_default(),
            actor_name: named_actor_name.unwrap_or_default(),
            target_net_id: named_target_net_id.unwrap_or_default(),
            target_name: named_target_name.unwrap_or_default(),
        });
    }

    let actor_net_id = positional_string(map, 0).unwrap_or_default();
    let actor_name = positional_string(map, 1);
    let target_net_id = positional_string(map, 2).unwrap_or_default();
    let target_name = positional_string(map, 3);

    match (actor_name, target_name) {
        (Some(a), Some(t)) => Ok(EventParticipants {
            actor_net_id,
            actor_name: a,
            target_net_id,
            target_name: t,
        }),
        _ => Err(AppError::Parse(
            "event payload missing actor/target keys and positional fallback [0..3]".to_string(),
        )),
    }
}

fn has_bool_true_ci(map: &Map<String, Value>, key: &str) -> bool {
    if let Some(val) = map.get(key) {
        if val.as_bool() == Some(true) {
            return true;
        }
    }
    map.iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(key) && v.as_bool() == Some(true))
}

fn load_summary_payload(
    outer: &Map<String, Value>,
    file_name: &str,
    data_dir: Option<&Path>,
) -> Result<Value, AppError> {
    if let Some(map) = decode_outer_data_to_map(outer) {
        return Ok(Value::Object(map));
    }

    // Some fixtures or formats place summary fields directly in the outer JSON.
    let has_direct_summary = outer.contains_key("playerStateSummaries")
        || outer.contains_key("PlayerStateSummaries")
        || outer.contains_key("ranking")
        || outer.contains_key("Ranking")
        || outer.contains_key("numKills")
        || outer.contains_key("NumKills")
        || outer.contains_key("numPlayers")
        || outer.contains_key("NumPlayers");
    if has_direct_summary {
        return Ok(Value::Object(outer.clone()));
    }

    if let Some(legacy_path) = find_legacy_data_file(outer, file_name, data_dir) {
        return read_legacy_json_value(&legacy_path);
    }

    Err(AppError::Parse(format!(
        "ReplaySummary '{file_name}' has no decodable payload"
    )))
}

fn extract_summary_candidate(
    value: &Value,
    me_nicknames: &[String],
    record_user_id_md5: Option<&str>,
    time1_ms: i64,
    numeric_suffix: Option<u64>,
) -> Option<SummaryCandidate> {
    let obj = value.as_object()?;

    let num_players = find_u32_by_keys(obj, &["numPlayers", "NumPlayers"]).unwrap_or(0);
    let num_teams = find_u32_by_keys(obj, &["numTeams", "NumTeams"]).unwrap_or(0);
    let top_record_user_id =
        find_string_by_keys(obj, &["recordUserId", "RecordUserId"]).filter(|s| !s.is_empty());

    let summaries_array = obj
        .get("playerStateSummaries")
        .or_else(|| obj.get("PlayerStateSummaries"))
        .or_else(|| obj.get("players"))
        .and_then(Value::as_array);

    let (kills, rank, record_user_net_id) = if let Some(entries) = summaries_array {
        let find_entry_net_id = |entry: &Map<String, Value>| {
            find_string_by_keys(
                entry,
                &[
                    "uniqueId",
                    "UniqueId",
                    "accountId",
                    "AccountId",
                    "netId",
                    "NetId",
                ],
            )
            .filter(|s| !s.is_empty())
        };
        let find_entry_name = |entry: &Map<String, Value>| {
            find_string_by_keys(
                entry,
                &[
                    "playerName",
                    "PlayerName",
                    "nickName",
                    "NickName",
                    "name",
                    "Name",
                ],
            )
        };

        let matched = top_record_user_id
            .as_deref()
            .and_then(|top_id| {
                entries
                    .iter()
                    .filter_map(Value::as_object)
                    .find(|entry| find_entry_net_id(entry).as_deref() == Some(top_id))
            })
            .or_else(|| {
                record_user_id_md5.and_then(|md5_hex| {
                    entries.iter().filter_map(Value::as_object).find(|entry| {
                        find_entry_net_id(entry).is_some_and(|id| {
                            format!("{:x}", Md5::digest(id.as_bytes())) == md5_hex
                        })
                    })
                })
            })
            .or_else(|| {
                if me_nicknames.is_empty() {
                    None
                } else {
                    entries
                        .iter()
                        .filter_map(Value::as_object)
                        .find(|entry| {
                            find_entry_name(entry).is_some_and(|n| me_nicknames.contains(&n))
                        })
                        .or_else(|| {
                            entries.iter().filter_map(Value::as_object).find(|entry| {
                                find_entry_name(entry)
                                    .is_some_and(|n| name_matches_candidates(&n, me_nicknames))
                            })
                        })
                }
            })
            .or_else(|| {
                if entries.len() == 1 {
                    let single = entries[0].as_object()?;
                    let single_name_empty = find_entry_name(single)
                        .map(|n| n.is_empty())
                        .unwrap_or(true);
                    if me_nicknames.is_empty() || single_name_empty {
                        Some(single)
                    } else {
                        None
                    }
                } else {
                    None
                }
            });

        let entry_net_id = matched.and_then(find_entry_net_id).or_else(|| {
            if entries.len() == 1 {
                entries[0].as_object().and_then(find_entry_net_id)
            } else {
                None
            }
        });
        let net_id = top_record_user_id.or(entry_net_id);

        if let Some(entry) = matched {
            let kills = find_u32_by_keys(entry, &["numKills", "NumKills", "kills", "Kills"])
                .or_else(|| find_u32_by_keys(obj, &["numKills", "NumKills", "kills", "Kills"]));
            let ranking = find_u32_by_keys(
                entry,
                &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
            )
            .filter(|&r| r > 0)
            .or_else(|| {
                find_u32_by_keys(
                    obj,
                    &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
                )
                .filter(|&r| r > 0)
            });
            (kills, ranking, net_id)
        } else if entries.is_empty() {
            let kills = find_u32_by_keys(obj, &["numKills", "NumKills", "kills", "Kills"]);
            let ranking = find_u32_by_keys(
                obj,
                &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
            )
            .filter(|&r| r > 0);
            (kills, ranking, net_id)
        } else {
            (None, None, net_id)
        }
    } else {
        let direct_net_id = top_record_user_id.or_else(|| {
            find_string_by_keys(obj, &["uniqueId", "UniqueId", "accountId", "AccountId"])
                .filter(|s| !s.is_empty())
        });
        let direct_name_mismatch = find_string_by_keys(
            obj,
            &[
                "playerName",
                "PlayerName",
                "nickName",
                "NickName",
                "name",
                "Name",
            ],
        )
        .is_some_and(|entry_name| {
            !entry_name.is_empty()
                && !me_nicknames.is_empty()
                && !name_matches_candidates(&entry_name, me_nicknames)
        });
        let md5_matches_direct = match (direct_net_id.as_deref(), record_user_id_md5) {
            (Some(id), Some(md5_hex)) => format!("{:x}", Md5::digest(id.as_bytes())) == md5_hex,
            _ => false,
        };
        if direct_name_mismatch && !md5_matches_direct {
            (None, None, None)
        } else {
            let kills = find_u32_by_keys(obj, &["numKills", "NumKills", "kills", "Kills"]);
            let ranking = find_u32_by_keys(
                obj,
                &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
            )
            .filter(|&r| r > 0);
            (kills, ranking, direct_net_id)
        }
    };

    let is_populated =
        num_players > 0 || num_teams > 0 || rank.unwrap_or(0) > 0 || kills.unwrap_or(0) > 0;

    Some(SummaryCandidate {
        is_populated,
        time1_ms,
        numeric_suffix,
        kills,
        rank,
        record_user_net_id,
    })
}

fn classify_event_file(file_name: &str, outer: &Map<String, Value>) -> Option<EventFileKind> {
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.starts_with("groggy") || lower_name.starts_with("dbno") {
        return Some(EventFileKind::Groggy);
    }
    if lower_name.starts_with("kill") {
        return Some(EventFileKind::Kill);
    }
    if lower_name.starts_with("replaysummary") {
        return Some(EventFileKind::ReplaySummary);
    }

    let group = outer
        .get("group")
        .or_else(|| outer.get("Group"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())?;

    match group.as_str() {
        "groggy" | "dbno" => Some(EventFileKind::Groggy),
        "kill" => Some(EventFileKind::Kill),
        "replaysummary" => Some(EventFileKind::ReplaySummary),
        _ => None,
    }
}

fn extract_event_time_ms(outer: &Map<String, Value>) -> i64 {
    let time1 = outer
        .get("time1")
        .or_else(|| outer.get("Time1"))
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)));
    let time2 = outer
        .get("time2")
        .or_else(|| outer.get("Time2"))
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)));

    match (time1, time2) {
        (Some(t1), Some(t2)) if t1 <= 0 && t2 > 0 => t2,
        (Some(t1), _) => t1,
        (None, Some(t2)) => t2,
        (None, None) => 0,
    }
}

fn extract_event_time_sec(outer: &Map<String, Value>) -> f64 {
    let time1 = outer
        .get("time1")
        .or_else(|| outer.get("Time1"))
        .and_then(Value::as_f64);
    let time2 = outer
        .get("time2")
        .or_else(|| outer.get("Time2"))
        .and_then(Value::as_f64);

    let time_ms = match (time1, time2) {
        (Some(t1), Some(t2)) if t1 <= 0.0 && t2 > 0.0 => t2,
        (Some(t1), _) => t1,
        (None, Some(t2)) => t2,
        (None, None) => 0.0,
    };

    (time_ms / 1000.0).max(0.0)
}

fn classify_self_event(
    kind: EventFileKind,
    match_time_sec: f64,
    identity: &PlayerIdentity,
    participants: EventParticipants,
) -> Option<(RawDemoEvent, Option<IdentityTier>)> {
    let (actor_is_me, actor_tier) =
        identity.matches(&participants.actor_net_id, &participants.actor_name);
    let (target_is_me, target_tier) =
        identity.matches(&participants.target_net_id, &participants.target_name);

    let matched_tier = match (actor_is_me, target_is_me) {
        (true, true) => pick_higher_tier(actor_tier, target_tier),
        (true, false) => actor_tier,
        (false, true) => target_tier,
        (false, false) => return None,
    };

    match kind {
        EventFileKind::Groggy => {
            if actor_is_me && !target_is_me {
                Some((
                    RawDemoEvent {
                        event_type: EventType::Knockout,
                        match_time_sec,
                        actor: participants.actor_name,
                        target: participants.target_name,
                        self_inflicted: false,
                    },
                    matched_tier,
                ))
            } else if target_is_me {
                let self_inflicted = participants.actor_name.is_empty() || actor_is_me;
                Some((
                    RawDemoEvent {
                        event_type: EventType::Knocked,
                        match_time_sec,
                        actor: participants.actor_name,
                        target: participants.target_name,
                        self_inflicted,
                    },
                    matched_tier,
                ))
            } else {
                None
            }
        }
        EventFileKind::Kill => {
            if actor_is_me && !target_is_me {
                Some((
                    RawDemoEvent {
                        event_type: EventType::Kill,
                        match_time_sec,
                        actor: participants.actor_name,
                        target: participants.target_name,
                        self_inflicted: false,
                    },
                    matched_tier,
                ))
            } else if target_is_me {
                let self_inflicted = participants.actor_name.is_empty() || actor_is_me;
                Some((
                    RawDemoEvent {
                        event_type: EventType::Death,
                        match_time_sec,
                        actor: participants.actor_name,
                        target: participants.target_name,
                        self_inflicted,
                    },
                    matched_tier,
                ))
            } else {
                None
            }
        }
        EventFileKind::ReplaySummary => None,
    }
}

fn pick_higher_tier(a: Option<IdentityTier>, b: Option<IdentityTier>) -> Option<IdentityTier> {
    match (a, b) {
        (Some(x), Some(y)) => {
            if x.priority() >= y.priority() {
                Some(x)
            } else {
                Some(y)
            }
        }
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn normalize_md5_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn build_nickname_candidates(player_name: &str) -> Vec<String> {
    let trimmed = player_name.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![trimmed.to_string()];
    let stripped = strip_clan_tag(trimmed);
    if !stripped.is_empty() && stripped != trimmed {
        out.push(stripped.to_string());
    }
    out
}

fn name_matches_candidates(name: &str, candidates: &[String]) -> bool {
    let clean = name.trim();
    if clean.is_empty() || candidates.is_empty() {
        return false;
    }
    let stripped = strip_clan_tag(clean);
    candidates
        .iter()
        .any(|cand| clean.eq_ignore_ascii_case(cand) || stripped.eq_ignore_ascii_case(cand))
}

fn is_solo_mode(mode: &str) -> bool {
    mode.trim().to_ascii_lowercase().starts_with("solo")
}

fn find_string_by_keys(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = map.get(*key) {
            if let Some(s) = value_as_opt_name(val) {
                return Some(s);
            }
        }
    }
    for key in keys {
        let target_lower = key.to_ascii_lowercase();
        for (k, val) in map {
            if k.to_ascii_lowercase() == target_lower {
                if let Some(s) = value_as_opt_name(val) {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn positional_string(map: &Map<String, Value>, index: usize) -> Option<String> {
    map.values().nth(index).and_then(value_as_opt_name)
}

fn value_as_opt_name(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn find_u32_by_keys(map: &Map<String, Value>, keys: &[&str]) -> Option<u32> {
    for key in keys {
        if let Some(val) = map.get(*key) {
            if let Some(n) = value_as_u32(val) {
                return Some(n);
            }
        }
    }
    for key in keys {
        let target_lower = key.to_ascii_lowercase();
        for (k, val) in map {
            if k.to_ascii_lowercase() == target_lower {
                if let Some(n) = value_as_u32(val) {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn value_as_u32(val: &Value) -> Option<u32> {
    if let Some(n) = val.as_u64() {
        u32::try_from(n).ok()
    } else if let Some(n) = val.as_i64() {
        u32::try_from(n).ok()
    } else if let Some(s) = val.as_str() {
        s.trim().parse::<u32>().ok()
    } else {
        None
    }
}

fn find_child_ci(dir: &Path, expected_name: &str) -> Option<PathBuf> {
    let direct = dir.join(expected_name);
    if direct.exists() {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if name.eq_ignore_ascii_case(expected_name) {
                return Some(entry.path());
            }
        }
    }
    None
}

fn natural_sort_key(name: &str) -> (String, Option<u64>, String) {
    let digit_start = name
        .rfind(|c: char| !c.is_ascii_digit())
        .map(|idx| idx + name[idx..].chars().next().map_or(0, char::len_utf8))
        .unwrap_or(0);
    let (prefix, digits) = name.split_at(digit_start);
    let suffix = if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    };
    (prefix.to_ascii_lowercase(), suffix, name.to_string())
}

fn natural_numeric_suffix(name: &str) -> Option<u64> {
    natural_sort_key(name).1
}

fn list_files_natural_sorted(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect(),
        Err(_) => return Vec::new(),
    };
    files.sort_by_cached_key(|p| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        natural_sort_key(&name)
    });
    files
}

fn is_windows_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_ue4_json(path: &Path, json_str: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let len = (json_str.len() + 1) as u32;
        let mut buf = Vec::with_capacity(4 + json_str.len() + 1);
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(json_str.as_bytes());
        buf.push(0);
        fs::write(path, buf).unwrap();
    }

    fn write_legacy_obfuscated(path: &Path, json_str: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let len = (json_str.len() + 1) as u32;
        let mut buf = Vec::with_capacity(4 + json_str.len() + 1);
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend(json_str.as_bytes().iter().map(|&b| b.wrapping_sub(1)));
        buf.push(0);
        fs::write(path, buf).unwrap();
    }

    fn write_b64_event(path: &Path, id: &str, group: &str, time1_ms: i64, payload_json: &str) {
        let encoded = STANDARD.encode(payload_json.as_bytes());
        let outer = serde_json::json!({
            "id": id,
            "group": group,
            "meta": "",
            "time1": time1_ms,
            "time2": time1_ms,
            "data": encoded,
        });
        write_ue4_json(path, &outer.to_string());
    }

    fn write_shifted_b64_event(
        path: &Path,
        id: &str,
        group: &str,
        time1_ms: i64,
        payload_json: &str,
    ) {
        let len = (payload_json.len() + 1) as u32;
        let mut shifted = Vec::with_capacity(4 + payload_json.len() + 1);
        shifted.extend_from_slice(&len.to_le_bytes());
        shifted.extend(payload_json.as_bytes().iter().map(|&b| b.wrapping_sub(1)));
        shifted.push(0);
        let encoded = STANDARD.encode(&shifted);
        let outer = serde_json::json!({
            "id": id,
            "group": group,
            "meta": "",
            "time1": time1_ms,
            "time2": time1_ms,
            "data": encoded,
        });
        write_ue4_json(path, &outer.to_string());
    }

    #[test]
    fn live_or_zero_length_demo_reports_not_ready() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            check_demo_readiness(tmp.path()),
            DemoReadiness::NotReady(_)
        ));

        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"m1","Timestamp":1798460130000,"LengthInMS":0,"bIsLive":true,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );
        assert!(matches!(
            check_demo_readiness(tmp.path()),
            DemoReadiness::NotReady(_)
        ));

        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"m1","Timestamp":1798460130000,"LengthInMS":1200000,"bIsLive":false,"bIncomplete":true,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );
        assert!(matches!(
            check_demo_readiness(tmp.path()),
            DemoReadiness::NotReady(_)
        ));

        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"m1","Timestamp":1798460130000,"LengthInMS":0,"bIsLive":false,"bIncomplete":false,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );
        assert!(matches!(
            check_demo_readiness(tmp.path()),
            DemoReadiness::NotReady(_)
        ));

        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"m1","Timestamp":1798460130000,"LengthInMS":1660000,"bIsLive":false,"bIncomplete":false,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );
        assert_eq!(check_demo_readiness(tmp.path()), DemoReadiness::Ready);
    }

    #[test]
    fn parses_renamed_base64_keys_self_inflicted_events_and_summary_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"match.bro.test.1","Timestamp":1798460130000,"LengthInMS":1660000,"bIsLive":false,"bIncomplete":false,"bAllDeadOrWin":false,"MapName":"Baltic_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );

        let ev_dir = tmp.path().join("events");
        write_b64_event(
            &ev_dir.join("groggy0"),
            "groggy0",
            "groggy",
            100_000,
            r#"{"k0":"id1","k1":"PlayerA","k2":"id2","k3":"EnemyB"}"#,
        );
        write_b64_event(
            &ev_dir.join("kill0"),
            "kill0",
            "kill",
            118_000,
            r#"{"a":"id1","b":"PlayerA","c":"id2","d":"EnemyB"}"#,
        );
        write_b64_event(
            &ev_dir.join("groggy1"),
            "groggy1",
            "groggy",
            200_000,
            r#"{"k0":"","k1":"","k2":"id1","k3":"PlayerA"}"#,
        );
        write_b64_event(
            &ev_dir.join("kill1"),
            "kill1",
            "kill",
            215_000,
            r#"{"k0":"id1","k1":"PlayerA","k2":"id1","k3":"PlayerA"}"#,
        );
        write_b64_event(
            &ev_dir.join("kill2"),
            "kill2",
            "kill",
            150_000,
            r#"{"k0":"id3","k1":"EnemyX","k2":"id4","k3":"EnemyY"}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(parsed.match_id, "match.bro.test.1");
        assert_eq!(parsed.started_at_ms, 1798460130000);
        assert!((parsed.match_duration_sec - 1660.0).abs() < 1e-6);
        assert_eq!(parsed.map_raw, "Baltic_Main");
        assert_eq!(parsed.map_name, "Erangel");
        assert_eq!(parsed.mode, "squad-fpp");
        assert_eq!(parsed.player_name, "PlayerA");
        assert_eq!(parsed.kills, 1);
        assert_eq!(parsed.rank, None);
        assert_eq!(parsed.events.len(), 4);

        assert_eq!(parsed.events[0].event_type, EventType::Knockout);
        assert_eq!(parsed.events[0].actor, "PlayerA");
        assert_eq!(parsed.events[0].target, "EnemyB");
        assert!(!parsed.events[0].self_inflicted);
        assert!((parsed.events[0].match_time_sec - 100.0).abs() < 1e-6);

        assert_eq!(parsed.events[1].event_type, EventType::Kill);
        assert!(!parsed.events[1].self_inflicted);
        assert!((parsed.events[1].match_time_sec - 118.0).abs() < 1e-6);

        assert_eq!(parsed.events[2].event_type, EventType::Knocked);
        assert!(parsed.events[2].self_inflicted);
        assert_eq!(parsed.events[2].actor, "");
        assert_eq!(parsed.events[2].target, "PlayerA");

        assert_eq!(parsed.events[3].event_type, EventType::Death);
        assert!(parsed.events[3].self_inflicted);
        assert_eq!(parsed.events[3].actor, "PlayerA");
        assert_eq!(parsed.events[3].target, "PlayerA");
    }

    #[test]
    fn parses_legacy_data_shift_and_replay_summary_rank() {
        let tmp = tempfile::tempdir().unwrap();
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"match.legacy.1","Timestamp":1798460130000,"LengthInMS":1500000,"bIsLive":false,"bIncomplete":false,"MapName":"Desert_Main","Mode":"duo-fpp","RecordUserNickName":"PlayerA"}"#,
        );

        // Outer event files without `data` -> must fall back to legacy `data/<id>` (+1 shift).
        write_ue4_json(
            &tmp.path().join("events/ReplaySummary"),
            r#"{"id":"ReplaySummary","group":"ReplaySummary","meta":"","time1":0,"time2":0}"#,
        );
        write_legacy_obfuscated(
            &tmp.path().join("data/ReplaySummary"),
            r#"{"matchId":"match.legacy.1","playerStateSummaries":[{"playerName":"OtherGuy","ranking":12,"numKills":0},{"playerName":"PlayerA","ranking":3,"numKills":4}]}"#,
        );

        // Legacy kill event with only `time2` populated.
        write_ue4_json(
            &tmp.path().join("events/kill0"),
            r#"{"id":"kill0","group":"kill","time2":345000}"#,
        );
        write_legacy_obfuscated(
            &tmp.path().join("data/kill0"),
            r#"{"killerNetId":"acc.1","killerName":"PlayerA","victimNetId":"acc.2","victimName":"EnemyZ"}"#,
        );

        // Enemy knocks PlayerA -> Knocked with self_inflicted == false.
        write_ue4_json(
            &tmp.path().join("events/groggy0"),
            r#"{"id":"groggy0","group":"groggy","time1":400000}"#,
        );
        write_legacy_obfuscated(
            &tmp.path().join("data/groggy0"),
            r#"{"instigatorNetId":"acc.3","instigatorName":"EnemyW","victimNetId":"acc.1","victimName":"PlayerA"}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(parsed.map_name, "Miramar");
        assert_eq!(parsed.kills, 4);
        assert_eq!(parsed.rank, Some(3));
        assert_eq!(parsed.events.len(), 2);
        assert_eq!(parsed.events[0].event_type, EventType::Kill);
        assert!((parsed.events[0].match_time_sec - 345.0).abs() < 1e-6);
        assert_eq!(parsed.events[1].event_type, EventType::Knocked);
        assert!(!parsed.events[1].self_inflicted);
        assert_eq!(parsed.events[1].actor, "EnemyW");
    }

    #[test]
    fn map_codenames_and_windows_safe_folder_names() {
        assert_eq!(map_codename_to_display("Baltic_Main"), "Erangel");
        assert_eq!(map_codename_to_display("Erangel_Main"), "Erangel");
        assert_eq!(map_codename_to_display("Desert_Main"), "Miramar");
        assert_eq!(map_codename_to_display("Savage_Main"), "Sanhok");
        assert_eq!(map_codename_to_display("DihorOtok_Main"), "Vikendi");
        assert_eq!(map_codename_to_display("Tiger_Main"), "Taego");
        assert_eq!(map_codename_to_display("Kiki_Main"), "Deston");
        assert_eq!(map_codename_to_display("Neon_Main"), "Rondo");
        assert_eq!(map_codename_to_display("Chimera_Main"), "Paramo");
        assert_eq!(map_codename_to_display("Summerland_Main"), "Karakin");
        assert_eq!(map_codename_to_display("Heaven_Main"), "Haven");
        assert_eq!(map_codename_to_display("Custom:Map/2_Main"), "Custom_Map_2");
        assert_eq!(map_codename_to_display("自定义地图"), "自定义地图");
        assert_eq!(map_codename_to_display("自定义地图_Main"), "自定义地图");

        let with_rank = format_match_folder_name(1798460130000, "Erangel", 4, Some(3));
        assert!(with_rank.ends_with("_Erangel_4K_#3"));
        assert!(!with_rank.chars().any(|c| r#"/\:*?"<>|"#.contains(c)));

        let no_rank = format_match_folder_name(1798460130000, "Rondo", 0, None);
        assert!(no_rank.ends_with("_Rondo_0K"));
        assert!(!no_rank.contains("#"));
    }

    #[test]
    fn all_dead_or_win_rank_one_fallback_requires_no_self_death() {
        // Case 1: bAllDeadOrWin == true and player did NOT die -> rank falls back to Some(1).
        let win_dir = tempfile::tempdir().unwrap();
        write_ue4_json(
            &win_dir.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"win1","Timestamp":1798460130000,"LengthInMS":1800000,"bIsLive":false,"bIncomplete":false,"bAllDeadOrWin":true,"MapName":"Tiger_Main","Mode":"solo-fpp","RecordUserNickName":"Winner"}"#,
        );
        write_b64_event(
            &win_dir.path().join("events/kill0"),
            "kill0",
            "kill",
            500_000,
            r#"{"killerNetId":"1","killerName":"Winner","victimNetId":"2","victimName":"FinalEnemy"}"#,
        );
        let parsed_win = parse_demo_dir(win_dir.path(), None).unwrap();
        assert_eq!(parsed_win.map_name, "Taego");
        assert_eq!(parsed_win.kills, 1);
        assert_eq!(parsed_win.rank, Some(1));

        // Case 2: bAllDeadOrWin == true but player HAS a self death -> rank stays None.
        let dead_dir = tempfile::tempdir().unwrap();
        write_ue4_json(
            &dead_dir.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"dead1","Timestamp":1798460130000,"LengthInMS":1800000,"bIsLive":false,"bIncomplete":false,"bAllDeadOrWin":true,"MapName":"Tiger_Main","Mode":"squad-fpp","RecordUserNickName":"Spectator"}"#,
        );
        write_b64_event(
            &dead_dir.path().join("events/kill0"),
            "kill0",
            "kill",
            400_000,
            r#"{"killerNetId":"1","killerName":"Spectator","victimNetId":"2","victimName":"Enemy1"}"#,
        );
        write_b64_event(
            &dead_dir.path().join("events/kill1"),
            "kill1",
            "kill",
            600_000,
            r#"{"killerNetId":"3","killerName":"Enemy2","victimNetId":"1","victimName":"Spectator"}"#,
        );
        let parsed_dead = parse_demo_dir(dead_dir.path(), None).unwrap();
        assert_eq!(parsed_dead.kills, 1);
        assert_eq!(parsed_dead.rank, None);
    }

    #[test]
    fn nickname_override_applies_only_when_replayinfo_nickname_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"nick1","Timestamp":1798460130000,"LengthInMS":900000,"bIsLive":false,"bIncomplete":false,"MapName":"Kiki_Main","Mode":"squad-tpp","RecordUserNickName":""}"#,
        );
        write_b64_event(
            &tmp.path().join("events/kill0"),
            "kill0",
            "kill",
            250_000,
            r#"{"killerNetId":"1","killerName":"OverrideHero","victimNetId":"2","victimName":"Target1"}"#,
        );
        write_b64_event(
            &tmp.path().join("events/kill1"),
            "kill1",
            "kill",
            260_000,
            r#"{"killerNetId":"","killerName":"","victimNetId":"3","victimName":"ZoneVictim"}"#,
        );

        // Without override and empty RecordUserNickName: must not falsely match empty actor.
        let no_nick = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(no_nick.player_name, "");
        assert!(no_nick.events.is_empty());

        // With override: resolves OverrideHero's kill.
        let with_override = parse_demo_dir(tmp.path(), Some("OverrideHero")).unwrap();
        assert_eq!(with_override.player_name, "OverrideHero");
        assert_eq!(with_override.kills, 1);
        assert_eq!(with_override.events.len(), 1);
        assert_eq!(with_override.events[0].event_type, EventType::Kill);

        // When RecordUserNickName IS populated, override must not clobber it.
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"nick2","Timestamp":1798460130000,"LengthInMS":900000,"bIsLive":false,"bIncomplete":false,"MapName":"Kiki_Main","Mode":"squad-tpp","RecordUserNickName":"RealRecordedUser"}"#,
        );
        let real_nick = parse_demo_dir(tmp.path(), Some("OverrideHero")).unwrap();
        assert_eq!(real_nick.player_name, "RealRecordedUser");
        assert!(real_nick.events.is_empty());
    }

    #[test]
    fn sanitizes_trailing_slashes_reserved_chars_and_windows_device_names() {
        assert_eq!(sanitize_windows_name("Erangel/"), "Erangel_");
        assert_eq!(sanitize_windows_name(r"Miramar\"), "Miramar_");
        assert_eq!(
            sanitize_windows_name(r#"a/b\c:d*e?f"g<h>i|j"#),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(sanitize_windows_name("  MapName...  "), "MapName");
        assert_eq!(sanitize_windows_name("..."), "_");
        assert_eq!(sanitize_windows_name(""), "_");
        assert_eq!(sanitize_windows_name("CON"), "_CON");
        assert_eq!(sanitize_windows_name("nul"), "_nul");
        assert_eq!(sanitize_windows_name("COM1"), "_COM1");
        assert_eq!(sanitize_windows_name("aux.txt"), "_aux.txt");

        let folder = format_match_folder_name(1798460130000, "Bad:Map/Name/", 2, Some(5));
        assert!(folder.ends_with("_Bad_Map_Name__2K_#5"));
        assert!(!folder.chars().any(|c| r#"/\:*?"<>|"#.contains(c)));
    }

    #[test]
    fn ue4_unwrapper_handles_random_junk_and_123_byte_prefix() {
        // Random leading/trailing junk without a valid UE4 header.
        let junk_wrapped = b"\xff\xfeJUNK{\"a\":1,\"b\":\"ok\"}TRAIL\x00\x01";
        assert_eq!(
            extract_json_slice(junk_wrapped).unwrap(),
            r#"{"a":1,"b":"ok"}"#
        );

        // Construct a 122-byte JSON string so (len + 1) == 123 == 0x7B == b'{' in the LE header!
        let pad_len = 122 - r#"{"p":""}"#.len();
        let json_122 = format!(r#"{{"p":"{}"}}"#, "x".repeat(pad_len));
        assert_eq!(json_122.len(), 122);
        let mut buf = Vec::new();
        buf.extend_from_slice(&(123u32).to_le_bytes()); // first byte is 0x7B ('{')
        buf.extend_from_slice(json_122.as_bytes());
        buf.push(0);
        assert_eq!(buf[0], b'{');
        assert_eq!(extract_json_slice(&buf).unwrap(), json_122);
    }

    #[test]
    fn parses_base64_replay_summary_direct_fields_and_uuid_grouped_events() {
        let tmp = tempfile::tempdir().unwrap();
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"match.b64summary","Timestamp":1798460130000,"LengthInMS":1200000,"bIsLive":false,"bIncomplete":false,"MapName":"Neon_Main","Mode":"squad-fpp","RecordUserNickName":"PlayerA"}"#,
        );

        // UUID-named event classified via `group` field.
        write_b64_event(
            &tmp.path().join("events/8F4A21BC99"),
            "8F4A21BC99",
            "kill",
            120_000,
            r#"{"killerNetId":"1","killerName":"PlayerA","victimNetId":"2","victimName":"Foe1"}"#,
        );

        // Base64 ReplaySummary with direct `ranking` and `numKills` fields.
        write_b64_event(
            &tmp.path().join("events/ReplaySummary0"),
            "ReplaySummary0",
            "ReplaySummary",
            0,
            r#"{"ranking":2,"numKills":7}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(parsed.map_name, "Rondo");
        assert_eq!(parsed.kills, 7);
        assert_eq!(parsed.rank, Some(2));
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.events[0].event_type, EventType::Kill);
    }

    #[test]
    fn parses_pubg_2612_fixture_with_clan_tags_dbno_shifted_summaries_and_plans_clips() {
        let tmp = tempfile::tempdir().unwrap();
        let net_id = "76561199043431921";
        let md5_hex = format!("{:x}", Md5::digest(net_id.as_bytes()));
        assert_eq!(md5_hex, "59946ce74e5ec06ced3fa5a6636dae46");

        let replay_info = serde_json::json!({
            "FriendlyName": "match.bro.airoyale.pc-2018-44.steam.squad.as.2026.12.29.fixture",
            "Timestamp": 1_798_524_000_000i64,
            "LengthInMS": 971_257i64,
            "bIsLive": false,
            "bIncomplete": false,
            "bAllDeadOrWin": true,
            "MapName": "Baltic_Main",
            "Mode": "squad",
            "RecordUserNickName": "TestPlayer",
            "RecordUserId": md5_hex,
        });
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            &replay_info.to_string(),
        );

        let ev_dir = tmp.path().join("events");
        // ReplaySummary0: opening zero-value stub (must NOT lock kills=0).
        write_shifted_b64_event(
            &ev_dir.join("ReplaySummary0"),
            "ReplaySummary0",
            "ReplaySummary",
            0,
            r#"{"numPlayers":0,"numTeams":0,"ranking":0,"numKills":0,"playerStateSummaries":[]}"#,
        );
        // ReplaySummary1 & ReplaySummary2: populated final summaries encoded with -1 byte shift.
        let final_summary = serde_json::json!({
            "numPlayers": 100,
            "numTeams": 28,
            "recordUserId": net_id,
            "playerStateSummaries": [
                {
                    "uniqueId": "76561198000000999",
                    "playerName": "SquadMate",
                    "ranking": 12,
                    "numKills": 1
                },
                {
                    "uniqueId": net_id,
                    "playerName": "TestPlayer",
                    "ranking": 12,
                    "numKills": 8
                }
            ]
        })
        .to_string();
        write_shifted_b64_event(
            &ev_dir.join("ReplaySummary1"),
            "ReplaySummary1",
            "ReplaySummary",
            971_257,
            &final_summary,
        );
        write_shifted_b64_event(
            &ev_dir.join("ReplaySummary2"),
            "ReplaySummary2",
            "ReplaySummary",
            86_400_000,
            &final_summary,
        );

        let write_dbno = |idx: usize, time_sec: i64, victim_id: &str, victim_name: &str| {
            let id = format!("DBNO{idx}");
            let payload = serde_json::json!({
                "instigatorNetId": net_id,
                "instigatorName": "[NEXT] TestPlayer",
                "victimNetId": victim_id,
                "victimName": victim_name,
                "bDBNO": true,
            });
            write_b64_event(
                &ev_dir.join(&id),
                &id,
                "DBNO",
                time_sec * 1000,
                &payload.to_string(),
            );
        };
        let write_kill = |idx: usize, time_sec: i64, victim_id: &str, victim_name: &str| {
            let id = format!("kill{idx}");
            let payload = serde_json::json!({
                "killerNetId": net_id,
                "killerName": "[NEXT] TestPlayer",
                "victimNetId": victim_id,
                "victimName": victim_name,
            });
            write_b64_event(
                &ev_dir.join(&id),
                &id,
                "kill",
                time_sec * 1000,
                &payload.to_string(),
            );
        };

        // 16 self-relevant events across 6 clusters (>70s apart under default 65s merge span):
        // C1
        write_dbno(0, 120, "e1", "[ABC] Enemy1");
        write_kill(0, 125, "e1", "[ABC] Enemy1");
        write_dbno(1, 130, "e2", "[ABC] Enemy2");
        write_kill(1, 135, "e2", "[ABC] Enemy2");
        // C2
        write_dbno(2, 300, "e3", "[DEF] Enemy3");
        write_kill(2, 305, "e3", "[DEF] Enemy3");
        write_dbno(3, 310, "e4", "[DEF] Enemy4");
        write_kill(3, 315, "e4", "[DEF] Enemy4");
        // C3
        write_dbno(4, 500, "e5", "Enemy5");
        write_kill(4, 505, "e5", "Enemy5");
        // C4
        write_dbno(5, 680, "e6", "Enemy6");
        write_kill(5, 685, "e6", "Enemy6");
        // C5
        write_dbno(6, 850, "e7", "Enemy7");
        write_kill(6, 855, "e7", "Enemy7");
        write_kill(7, 860, "e8", "Enemy8");
        // C6: bluezone self-death for net_id
        let death_payload = serde_json::json!({
            "killerNetId": "",
            "killerName": "",
            "victimNetId": net_id,
            "victimName": "[NEXT] TestPlayer",
        });
        write_b64_event(
            &ev_dir.join("kill8"),
            "kill8",
            "kill",
            965_000,
            &death_payload.to_string(),
        );

        // Unrelated impostor with matching bare nickname under different clan tag & NetId:
        // Tier 1 NetId MUST reject definitively without falling through to Tier 3 nickname!
        write_b64_event(
            &ev_dir.join("kill9"),
            "kill9",
            "kill",
            400_000,
            r#"{"killerNetId":"other1","killerName":"[OTHER] TestPlayer","victimNetId":"other2","victimName":"OtherVictim"}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(
            (parsed.kills, parsed.summary_kills, parsed.rank),
            (8, Some(8), Some(12))
        );
        assert_eq!(parsed.identity_tier.as_deref(), Some("net_id"));
        assert_eq!(parsed.events.len(), 16);
        assert_eq!(
            parsed
                .events
                .iter()
                .filter(|e| e.event_type == EventType::Knockout)
                .count(),
            7
        );
        assert_eq!(
            parsed
                .events
                .iter()
                .filter(|e| e.event_type == EventType::Kill)
                .count(),
            8
        );
        let deaths: Vec<&RawDemoEvent> = parsed
            .events
            .iter()
            .filter(|e| e.event_type == EventType::Death)
            .collect();
        assert_eq!(deaths.len(), 1);
        assert!(deaths[0].self_inflicted);

        let plan = crate::planner::build_rough_cut_plan(crate::planner::PlanInput {
            match_started_at_ms: parsed.started_at_ms,
            match_duration_sec: parsed.match_duration_sec,
            recording_start_utc_ms: parsed.started_at_ms - 5_000,
            video_duration_sec: Some(980.0),
            demo_events: &parsed.events,
            manual_marks_ms: &[],
            config: &crate::config::AppConfig::default(),
        });
        assert_eq!(plan.clips.len(), 6);
    }

    #[test]
    fn matches_md5_tier2_with_empty_nickname_and_blocks_squad_all_dead_or_win_false_rank_one() {
        let tmp = tempfile::tempdir().unwrap();
        let net_id = "76561199043431921";
        let md5_hex = format!("{:x}", Md5::digest(net_id.as_bytes()));

        let replay_info = serde_json::json!({
            "FriendlyName": "match.md5.tier2",
            "Timestamp": 1_798_524_000_000i64,
            "LengthInMS": 1_200_000i64,
            "bIsLive": false,
            "bIncomplete": false,
            "bAllDeadOrWin": true,
            "MapName": "Baltic_Main",
            "Mode": "squad-fpp",
            "RecordUserNickName": "",
            "RecordUserId": md5_hex,
        });
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            &replay_info.to_string(),
        );

        let ev_dir = tmp.path().join("events");
        // UUID-named event with unknown group and inner `"bDBNO": true` matching net_id via MD5.
        let matching_payload = serde_json::json!({
            "bDBNO": true,
            "instigatorNetId": net_id,
            "instigatorName": "[CLAN] HiddenNick",
            "victimNetId": "enemy_99",
            "victimName": "Enemy99",
        });
        write_b64_event(
            &ev_dir.join("9A7B22F011"),
            "9A7B22F011",
            "custom_future_group",
            220_000,
            &matching_payload.to_string(),
        );
        // Unrelated event with different NetId must not match MD5 Tier 2.
        write_b64_event(
            &ev_dir.join("9A7B22F012"),
            "9A7B22F012",
            "custom_future_group",
            230_000,
            r#"{"bDBNO":true,"instigatorNetId":"76561198999999999","instigatorName":"Other","victimNetId":"enemy_98","victimName":"Enemy98"}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.events[0].event_type, EventType::Knockout);
        assert_eq!(parsed.identity_tier.as_deref(), Some("md5_net_id"));
        assert_eq!(parsed.summary_kills, None);
        // Squad mode with bAllDeadOrWin=true and no ReplaySummary must NOT falsely infer rank #1.
        assert_eq!(parsed.rank, None);
    }

    #[test]
    fn natural_sort_orders_summary10_after_summary2_and_strips_clan_tag_on_tier3() {
        assert_eq!(strip_clan_tag("[NEXT] 91_MrDeng"), "91_MrDeng");
        assert_eq!(strip_clan_tag("[AB-1] Player"), "Player");
        assert_eq!(strip_clan_tag("[NoSpace]Nick"), "[NoSpace]Nick");
        assert_eq!(strip_clan_tag("[] Empty"), "[] Empty");

        let tmp = tempfile::tempdir().unwrap();
        write_ue4_json(
            &tmp.path().join("PUBG.replayinfo"),
            r#"{"FriendlyName":"match.natsort","Timestamp":1798524000000,"LengthInMS":900000,"bIsLive":false,"bIncomplete":false,"bAllDeadOrWin":false,"MapName":"Tiger_Main","Mode":"duo-fpp","RecordUserNickName":"Hero"}"#,
        );

        let ev_dir = tmp.path().join("events");
        write_shifted_b64_event(
            &ev_dir.join("ReplaySummary2"),
            "ReplaySummary2",
            "ReplaySummary",
            500_000,
            r#"{"numPlayers":100,"ranking":5,"numKills":2}"#,
        );
        write_shifted_b64_event(
            &ev_dir.join("ReplaySummary10"),
            "ReplaySummary10",
            "ReplaySummary",
            500_000,
            r#"{"numPlayers":100,"ranking":3,"numKills":6}"#,
        );
        write_b64_event(
            &ev_dir.join("DBNO0"),
            "DBNO0",
            "DBNO",
            180_000,
            r#"{"instigatorNetId":"","instigatorName":"[PRO] Hero","victimNetId":"","victimName":"Enemy1","bDBNO":true}"#,
        );

        let parsed = parse_demo_dir(tmp.path(), None).unwrap();
        assert_eq!(
            (parsed.kills, parsed.rank, parsed.events.len()),
            (6, Some(3), 1)
        );
        assert_eq!(parsed.summary_kills, Some(6));
        assert_eq!(parsed.events[0].event_type, EventType::Knockout);
        assert_eq!(parsed.identity_tier.as_deref(), Some("nickname"));
    }
}
