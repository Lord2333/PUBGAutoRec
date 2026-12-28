use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use chrono::{Local, TimeZone, Utc};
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
    pub rank: Option<u32>,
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
    #[serde(rename = "bAllDeadOrWin", default)]
    all_dead_or_win: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventFileKind {
    Groggy,
    Kill,
    ReplaySummary,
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

    let events_dir = find_child_ci(demo_dir, "events").filter(|p| p.is_dir());
    let data_dir = find_child_ci(demo_dir, "data").filter(|p| p.is_dir());

    let mut events: Vec<RawDemoEvent> = Vec::new();
    let mut summary_kills: Option<u32> = None;
    let mut summary_rank: Option<u32> = None;

    if let Some(ref ev_dir) = events_dir {
        for path in list_files_sorted(ev_dir) {
            let file_name = match path.file_name().and_then(|s| s.to_str()) {
                Some(name) => name.to_string(),
                None => continue,
            };

            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(_) => continue,
            };
            let json_str = match extract_json_slice(&bytes) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let outer: Map<String, Value> = match serde_json::from_str(json_str) {
                Ok(m) => m,
                Err(_) => continue,
            };

            let Some(kind) = classify_event_file(&file_name, &outer) else {
                continue;
            };

            match kind {
                EventFileKind::ReplaySummary => {
                    if let Ok(summary_val) =
                        load_summary_payload(&outer, &file_name, data_dir.as_deref())
                    {
                        let (k, r) = extract_summary_stats(&summary_val, &player_name);
                        if summary_kills.is_none() {
                            summary_kills = k;
                        }
                        if summary_rank.is_none() {
                            summary_rank = r;
                        }
                    }
                }
                EventFileKind::Groggy | EventFileKind::Kill => {
                    if player_name.is_empty() {
                        continue;
                    }
                    let Ok((actor, target)) =
                        parse_event_payload(&outer, &file_name, data_dir.as_deref())
                    else {
                        continue;
                    };
                    let match_time_sec = extract_event_time_sec(&outer);
                    if let Some(ev) =
                        classify_self_event(kind, match_time_sec, &player_name, actor, target)
                    {
                        events.push(ev);
                    }
                }
            }
        }
    }

    // Fallback scan `data/ReplaySummary*` when `events/ReplaySummary*` was absent or lacked stats.
    if summary_kills.is_none() || summary_rank.is_none() {
        if let Some(ref d_dir) = data_dir {
            for path in list_files_sorted(d_dir) {
                let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !file_name.to_ascii_lowercase().starts_with("replaysummary") {
                    continue;
                }
                if let Ok(summary_val) = read_legacy_json_value(&path) {
                    let (k, r) = extract_summary_stats(&summary_val, &player_name);
                    if summary_kills.is_none() {
                        summary_kills = k;
                    }
                    if summary_rank.is_none() {
                        summary_rank = r;
                    }
                }
            }
        }
    }

    events.sort_by(|a, b| a.match_time_sec.total_cmp(&b.match_time_sec));

    let kill_event_count = events
        .iter()
        .filter(|e| e.event_type == EventType::Kill)
        .count() as u32;
    let has_self_death = events.iter().any(|e| e.event_type == EventType::Death);

    let kills = summary_kills.unwrap_or(kill_event_count);
    let rank = summary_rank.or(if replay_info.all_dead_or_win && !has_self_death {
        Some(1)
    } else {
        None
    });

    Ok(ParsedDemo {
        match_id,
        started_at_ms: replay_info.timestamp,
        match_duration_sec,
        map_raw,
        map_name,
        mode,
        player_name,
        kills,
        rank,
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
        .map(|utc_dt| utc_dt.with_timezone(&Local).format("%Y-%m-%d_%H-%M-%S").to_string())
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
                if let Ok(json_str) = extract_json_slice(&decoded) {
                    if let Ok(map) = serde_json::from_str::<Map<String, Value>>(json_str) {
                        return Some(map);
                    }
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

/// Decodes a `groggy*`/`kill*` event payload into `(actor, target)`.
///
/// Prefers Base64 `data` inside the outer event JSON, falling back to legacy `data/<id>`
/// deobfuscation. Within the ordered JSON object (`preserve_order`), resolves known keys
/// (`instigatorName`/`killerName`, `victimName`) first and falls back to positional values
/// `[1]` (actor) and `[3]` (victim) to survive PUBG patch key renames.
fn parse_event_payload(
    outer: &Map<String, Value>,
    file_name: &str,
    data_dir: Option<&Path>,
) -> Result<(String, String), AppError> {
    let inner_map = match decode_outer_data_to_map(outer) {
        Some(m) => m,
        None => {
            let legacy_path =
                find_legacy_data_file(outer, file_name, data_dir).ok_or_else(|| {
                    AppError::Parse(format!(
                        "event '{file_name}' has no decodable data field or legacy data file"
                    ))
                })?;
            read_legacy_json_map(&legacy_path)?
        }
    };

    extract_actor_and_target(&inner_map)
}

fn extract_actor_and_target(map: &Map<String, Value>) -> Result<(String, String), AppError> {
    let actor = find_string_by_keys(map, &["instigatorName", "killerName", "attackerName"])
        .or_else(|| positional_string(map, 1));
    let target = find_string_by_keys(map, &["victimName"]).or_else(|| positional_string(map, 3));

    match (actor, target) {
        (Some(a), Some(t)) => Ok((a, t)),
        _ => Err(AppError::Parse(
            "event payload missing actor/target keys and positional fallback [1]/[3]".to_string(),
        )),
    }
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
        || outer.contains_key("NumKills");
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

fn extract_summary_stats(value: &Value, me: &str) -> (Option<u32>, Option<u32>) {
    let Some(obj) = value.as_object() else {
        return (None, None);
    };

    let summaries_array = obj
        .get("playerStateSummaries")
        .or_else(|| obj.get("PlayerStateSummaries"))
        .or_else(|| obj.get("players"))
        .and_then(Value::as_array);

    if let Some(entries) = summaries_array {
        let matched = if !me.is_empty() {
            entries
                .iter()
                .filter_map(Value::as_object)
                .find(|entry| {
                    find_string_by_keys(
                        entry,
                        &["playerName", "PlayerName", "nickName", "NickName", "name", "Name"],
                    )
                    .is_some_and(|n| n == me)
                })
                .or_else(|| {
                    entries.iter().filter_map(Value::as_object).find(|entry| {
                        find_string_by_keys(
                            entry,
                            &["playerName", "PlayerName", "nickName", "NickName", "name", "Name"],
                        )
                        .is_some_and(|n| n.eq_ignore_ascii_case(me))
                    })
                })
        } else if entries.len() == 1 {
            entries[0].as_object()
        } else {
            None
        };

        if let Some(entry) = matched {
            let kills = find_u32_by_keys(entry, &["numKills", "NumKills", "kills", "Kills"]);
            let ranking = find_u32_by_keys(
                entry,
                &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
            )
            .filter(|&r| r > 0);
            return (kills, ranking);
        }

        return (None, None);
    }

    // Direct fields on the ReplaySummary object itself.
    if let Some(entry_name) = find_string_by_keys(
        obj,
        &["playerName", "PlayerName", "nickName", "NickName", "name", "Name"],
    ) {
        if !entry_name.is_empty() && !me.is_empty() && !entry_name.eq_ignore_ascii_case(me) {
            return (None, None);
        }
    }

    let kills = find_u32_by_keys(obj, &["numKills", "NumKills", "kills", "Kills"]);
    let ranking = find_u32_by_keys(
        obj,
        &["ranking", "Ranking", "rank", "Rank", "teamRank", "TeamRank"],
    )
    .filter(|&r| r > 0);

    (kills, ranking)
}

fn classify_event_file(file_name: &str, outer: &Map<String, Value>) -> Option<EventFileKind> {
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.starts_with("groggy") {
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
        "groggy" => Some(EventFileKind::Groggy),
        "kill" => Some(EventFileKind::Kill),
        "replaysummary" => Some(EventFileKind::ReplaySummary),
        _ => None,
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
    me: &str,
    actor: String,
    target: String,
) -> Option<RawDemoEvent> {
    match kind {
        EventFileKind::Groggy => {
            if actor == me && target != me {
                Some(RawDemoEvent {
                    event_type: EventType::Knockout,
                    match_time_sec,
                    actor,
                    target,
                    self_inflicted: false,
                })
            } else if target == me {
                let self_inflicted = actor.is_empty() || actor == me;
                Some(RawDemoEvent {
                    event_type: EventType::Knocked,
                    match_time_sec,
                    actor,
                    target,
                    self_inflicted,
                })
            } else {
                None
            }
        }
        EventFileKind::Kill => {
            if actor == me && target != me {
                Some(RawDemoEvent {
                    event_type: EventType::Kill,
                    match_time_sec,
                    actor,
                    target,
                    self_inflicted: false,
                })
            } else if target == me {
                let self_inflicted = actor.is_empty() || actor == me;
                Some(RawDemoEvent {
                    event_type: EventType::Death,
                    match_time_sec,
                    actor,
                    target,
                    self_inflicted,
                })
            } else {
                None
            }
        }
        EventFileKind::ReplaySummary => None,
    }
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

fn list_files_sorted(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect(),
        Err(_) => return Vec::new(),
    };
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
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
}
