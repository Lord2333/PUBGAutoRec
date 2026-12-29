//! PUBG `GameUserSettings.ini` replay (`bUseClientReplay`) startup check and
//! surgical line-level patcher.
//!
//! UE4's `GameUserSettings.ini` contains repeated keys (such as `PreloadingMaps=...`)
//! and very long nested keybinding strings (`CustomInputSettins=(...)`), and players
//! frequently mark the file read-only to prevent graphics resets. This module avoids
//! generic INI serializers completely and performs lossless byte-preserving edits
//! (preserving UTF-16LE BOM, UTF-8 BOM, plain UTF-8, CRLF/LF line endings, trailing
//! newline state, repeated keys, and read-only permissions).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::AppError;

pub const PUBG_SETTINGS_FILE_NAME: &str = "GameUserSettings.ini";
pub const PUBG_SETTINGS_PRIMARY_SECTION: &str = "/Script/TslGame.TslGameUserSettings";
pub const PUBG_SETTINGS_ALT_SECTION: &str = "TslGameUserSettings";
pub const PUBG_REPLAY_SETTING_KEY: &str = "bUseClientReplay";

const BACKUP_SUFFIX: &str = ".pubgautorec.bak";
const TEMP_SUFFIX: &str = ".pubgautorec.tmp";

const UTF16_LE_BOM: [u8; 2] = [0xFF, 0xFE];
const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PubgReplayCheckStatus {
    Enabled,
    AutoEnabled,
    DisabledWhileRunning,
    Disabled,
    NotConfigured,
    FileNotFound,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PubgReplayCheckResult {
    pub status: PubgReplayCheckStatus,
    pub ini_path: String,
    pub was_readonly_restored: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextEncoding {
    Utf16LeBom,
    Utf8Bom,
    Utf8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineSlice<'a> {
    content: &'a str,
    ending: &'a str,
}

struct ReadOnlyRestoreGuard<'a> {
    path: &'a Path,
    original_permissions: Option<fs::Permissions>,
    restored: bool,
}

impl<'a> ReadOnlyRestoreGuard<'a> {
    fn new(path: &'a Path, original_permissions: Option<fs::Permissions>) -> Self {
        Self {
            path,
            original_permissions,
            restored: false,
        }
    }

    fn restore_now(&mut self) -> Result<bool, AppError> {
        if let Some(perms) = self.original_permissions.take() {
            if fs::set_permissions(self.path, perms).is_err() {
                let mut fallback = fs::metadata(self.path)?.permissions();
                fallback.set_readonly(true);
                fs::set_permissions(self.path, fallback)?;
            }
            self.restored = true;
            return Ok(true);
        }
        Ok(self.restored)
    }
}

impl Drop for ReadOnlyRestoreGuard<'_> {
    fn drop(&mut self) {
        if let Some(perms) = self.original_permissions.take() {
            if fs::set_permissions(self.path, perms).is_err() {
                if let Ok(meta) = fs::metadata(self.path) {
                    let mut fallback = meta.permissions();
                    fallback.set_readonly(true);
                    let _ = fs::set_permissions(self.path, fallback);
                }
            }
        }
    }
}

/// Resolves PUBG's `GameUserSettings.ini` path.
///
/// Priority:
/// 1. If `demos_dir` ends with `Saved/Demos` (case-insensitive), derives
///    `<Saved>/Config/WindowsNoEditor/GameUserSettings.ini`.
/// 2. Falls back to `<local_app_data>/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini`.
pub fn resolve_pubg_settings_path(
    demos_dir: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(demos) = demos_dir {
        if !demos.as_os_str().is_empty() {
            let is_demos = demos
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("Demos"));
            if is_demos {
                if let Some(saved_dir) = demos.parent() {
                    let is_saved = saved_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("Saved"));
                    if is_saved {
                        return Some(
                            saved_dir
                                .join("Config")
                                .join("WindowsNoEditor")
                                .join(PUBG_SETTINGS_FILE_NAME),
                        );
                    }
                }
            }
        }
    }

    if let Some(local) = local_app_data {
        if !local.as_os_str().is_empty() {
            return Some(
                local
                    .join("TslGame")
                    .join("Saved")
                    .join("Config")
                    .join("WindowsNoEditor")
                    .join(PUBG_SETTINGS_FILE_NAME),
            );
        }
    }

    None
}

/// Resolves PUBG's `GameUserSettings.ini` path using `demos_dir` and the
/// `LOCALAPPDATA` environment variable as fallback.
pub fn resolve_default_pubg_settings_path(demos_dir: Option<&Path>) -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    resolve_pubg_settings_path(demos_dir, local_app_data.as_deref())
}

/// Inspects `bUseClientReplay` inside `[/Script/TslGame.TslGameUserSettings]`
/// (also accepting `[TslGameUserSettings]`, case-insensitive).
///
/// Follows UE4 last-wins semantics when duplicate keys exist in the target section.
/// Returns `Ok(None)` when the section or key is absent (or has an unrecognized value).
pub fn inspect_pubg_replay_setting(ini_path: &Path) -> Result<Option<bool>, AppError> {
    let raw = fs::read(ini_path)?;
    let (_, text) = decode_ini_bytes(&raw)?;
    Ok(inspect_replay_setting_text(&text))
}

/// Surgically enables `bUseClientReplay=True` in PUBG's `GameUserSettings.ini`.
///
/// Preserves the original encoding (UTF-16LE BOM / UTF-8 BOM / plain UTF-8),
/// original line endings (`\r\n` vs `\n`), trailing newline state, repeated keys,
/// and all unrelated lines byte-for-byte.
///
/// Creates `<ini_path>.pubgautorec.bak` once from raw original bytes if not yet
/// present, writes through `<ini_path>.pubgautorec.tmp`, and restores the file's
/// read-only attribute immediately (including on error paths).
///
/// Returns `Ok(was_readonly_restored)`.
pub fn enable_pubg_replay_setting(
    ini_path: &Path,
    force_insert_if_missing: bool,
) -> Result<bool, AppError> {
    let original_bytes = fs::read(ini_path)?;
    let (encoding, text) = decode_ini_bytes(&original_bytes)?;

    let (patched_text, found_key) = patch_replay_setting_text(&text, force_insert_if_missing);
    if !found_key && !force_insert_if_missing {
        return Err(AppError::InvalidInput(format!(
            "未在 {} 的目标节中找到 {} 配置项",
            ini_path.display(),
            PUBG_REPLAY_SETTING_KEY
        )));
    }

    let patched_bytes = encode_ini_bytes(encoding, &patched_text);
    if patched_bytes == original_bytes {
        return Ok(false);
    }

    let original_permissions = fs::metadata(ini_path)?.permissions();
    let was_readonly = original_permissions.readonly();

    create_backup_once(ini_path, &original_bytes)?;

    let tmp_path = sibling_with_suffix(ini_path, TEMP_SUFFIX);
    if let Err(err) = write_all_and_sync(&tmp_path, &patched_bytes) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    let mut readonly_guard = if was_readonly {
        let mut writable = original_permissions.clone();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        if let Err(err) = fs::set_permissions(ini_path, writable) {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::Io(err));
        }
        ReadOnlyRestoreGuard::new(ini_path, Some(original_permissions.clone()))
    } else {
        ReadOnlyRestoreGuard::new(ini_path, None)
    };

    if let Err(rename_err) = fs::rename(&tmp_path, ini_path) {
        let fallback_res = write_all_and_sync(ini_path, &patched_bytes);
        let _ = fs::remove_file(&tmp_path);
        if let Err(write_err) = fallback_res {
            return Err(AppError::Other(format!(
                "替换 {} 失败（rename: {rename_err}; fallback write: {write_err}）",
                ini_path.display()
            )));
        }
    }

    if was_readonly {
        readonly_guard.restore_now()
    } else {
        let _ = fs::set_permissions(ini_path, original_permissions);
        Ok(false)
    }
}

/// Executes the startup / post-exit PUBG replay check and optional surgical fix
/// strictly following the 4-scenario matrix in design spec §5.6.
///
/// Iron rule: NEVER writes to `GameUserSettings.ini` while `pubg_running == true`.
pub fn check_and_fix_pubg_replay_on_startup(
    ini_path: Option<&Path>,
    pubg_running: bool,
    auto_enable: bool,
    force_insert_if_missing: bool,
) -> PubgReplayCheckResult {
    let Some(path) = ini_path else {
        return PubgReplayCheckResult {
            status: PubgReplayCheckStatus::FileNotFound,
            ini_path: String::new(),
            was_readonly_restored: false,
            message: "未找到 PUBG 配置文件路径（GameUserSettings.ini），将在游戏生成配置后再检查。"
                .to_string(),
        };
    };

    let ini_path_str = path.to_string_lossy().into_owned();
    if !path.exists() {
        return PubgReplayCheckResult {
            status: PubgReplayCheckStatus::FileNotFound,
            ini_path: ini_path_str,
            was_readonly_restored: false,
            message: "未找到 PUBG 配置文件 GameUserSettings.ini（可能尚未启动过 PUBG），暂不修改。"
                .to_string(),
        };
    }

    let inspected = match inspect_pubg_replay_setting(path) {
        Ok(val) => val,
        Err(AppError::Io(io_err)) if io_err.kind() == std::io::ErrorKind::NotFound => {
            return PubgReplayCheckResult {
                status: PubgReplayCheckStatus::FileNotFound,
                ini_path: ini_path_str,
                was_readonly_restored: false,
                message:
                    "未找到 PUBG 配置文件 GameUserSettings.ini（可能尚未启动过 PUBG），暂不修改。"
                        .to_string(),
            };
        }
        Err(err) => {
            return PubgReplayCheckResult {
                status: PubgReplayCheckStatus::Error,
                ini_path: ini_path_str,
                was_readonly_restored: false,
                message: format!("读取 PUBG 配置文件失败：{err}"),
            };
        }
    };

    match inspected {
        Some(true) => PubgReplayCheckResult {
            status: PubgReplayCheckStatus::Enabled,
            ini_path: ini_path_str,
            was_readonly_restored: false,
            message: "PUBG 回放（Demo）录制已开启。".to_string(),
        },
        Some(false) => {
            if pubg_running {
                return PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::DisabledWhileRunning,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: "检测到 PUBG 正在运行且回放（Demo）录制已关闭！游戏运行期间修改配置不会生效，请在游戏内打开「设置 → 游戏玩法 → 功能 → 回放（开启）」；否则本局结束后无法自动粗剪（退游后本软件也会自动帮你开启配置，供下次生效）。"
                        .to_string(),
                };
            }

            if !auto_enable {
                return PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::Disabled,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: "检测到 PUBG 回放（Demo）录制处于关闭状态，未启用自动开启。请在游戏内打开「设置 → 游戏玩法 → 功能 → 回放」，或点击「立即检查/开启」。"
                        .to_string(),
                };
            }

            match enable_pubg_replay_setting(path, force_insert_if_missing) {
                Ok(was_readonly_restored) => {
                    let mut message = "检测到 PUBG 回放（Demo）录制此前处于关闭状态，PUBGAutoRec 已为你自动开启。现在直接启动游戏即可在每局结束后自动粗剪。（提示：若你在游戏内同步了云端设置，请首次进大厅后确认「设置 → 游戏玩法 → 功能 → 回放」已开启）"
                        .to_string();
                    if was_readonly_restored {
                        message.push_str(" 原文件为只读，已临时开启回放并恢复只读属性。");
                    }
                    PubgReplayCheckResult {
                        status: PubgReplayCheckStatus::AutoEnabled,
                        ini_path: ini_path_str,
                        was_readonly_restored,
                        message,
                    }
                }
                Err(err) => PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::Error,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: format!("自动开启 PUBG 回放（Demo）录制失败：{err}"),
                },
            }
        }
        None => {
            if !force_insert_if_missing || !auto_enable {
                return PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::NotConfigured,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: "PUBG 配置文件中暂未找到 bUseClientReplay 配置项，未做修改。"
                        .to_string(),
                };
            }

            if pubg_running {
                return PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::NotConfigured,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: "PUBG 配置文件中未找到 bUseClientReplay 配置项，且 PUBG 正在运行中，暂不写入配置文件。请在游戏内确认「设置 → 游戏玩法 → 功能 → 回放」已开启，或退出游戏后再试。"
                        .to_string(),
                };
            }

            match enable_pubg_replay_setting(path, true) {
                Ok(was_readonly_restored) => {
                    let mut message = "检测到 PUBG 配置文件中缺少回放录制项（bUseClientReplay），PUBGAutoRec 已为你补写并开启回放（Demo）录制。现在直接启动游戏即可在每局结束后自动粗剪。（提示：若你在游戏内同步了云端设置，请首次进大厅后确认「设置 → 游戏玩法 → 功能 → 回放」已开启）"
                        .to_string();
                    if was_readonly_restored {
                        message.push_str(" 原文件为只读，已临时开启回放并恢复只读属性。");
                    }
                    PubgReplayCheckResult {
                        status: PubgReplayCheckStatus::AutoEnabled,
                        ini_path: ini_path_str,
                        was_readonly_restored,
                        message,
                    }
                }
                Err(err) => PubgReplayCheckResult {
                    status: PubgReplayCheckStatus::Error,
                    ini_path: ini_path_str,
                    was_readonly_restored: false,
                    message: format!("补写 PUBG 回放（Demo）录制配置失败：{err}"),
                },
            }
        }
    }
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn create_backup_once(ini_path: &Path, original_bytes: &[u8]) -> Result<(), AppError> {
    let bak_path = sibling_with_suffix(ini_path, BACKUP_SUFFIX);
    match OpenOptions::new().write(true).create_new(true).open(&bak_path) {
        Ok(mut file) => {
            file.write_all(original_bytes)?;
            let _ = file.sync_all();
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(AppError::Io(err)),
    }
}

fn write_all_and_sync(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    let _ = file.sync_all();
    Ok(())
}

fn decode_ini_bytes(bytes: &[u8]) -> Result<(TextEncoding, String), AppError> {
    if bytes.starts_with(&UTF16_LE_BOM) {
        let body = &bytes[UTF16_LE_BOM.len()..];
        if (body.len() & 1) != 0 {
            return Err(AppError::Parse(
                "GameUserSettings.ini UTF-16LE 字节长度非偶数".to_string(),
            ));
        }
        let mut units = Vec::with_capacity(body.len() / 2);
        let mut idx = 0;
        while idx + 1 < body.len() {
            units.push(u16::from_le_bytes([body[idx], body[idx + 1]]));
            idx += 2;
        }
        let text = String::from_utf16(&units)
            .map_err(|err| AppError::Parse(format!("GameUserSettings.ini UTF-16LE 解码失败: {err}")))?;
        return Ok((TextEncoding::Utf16LeBom, text));
    }

    if bytes.starts_with(&UTF8_BOM) {
        let body = &bytes[UTF8_BOM.len()..];
        let text = String::from_utf8(body.to_vec())
            .map_err(|err| AppError::Parse(format!("GameUserSettings.ini UTF-8 BOM 解码失败: {err}")))?;
        return Ok((TextEncoding::Utf8Bom, text));
    }

    let text = String::from_utf8(bytes.to_vec())
        .map_err(|err| AppError::Parse(format!("GameUserSettings.ini UTF-8 解码失败: {err}")))?;
    Ok((TextEncoding::Utf8, text))
}

fn encode_ini_bytes(encoding: TextEncoding, text: &str) -> Vec<u8> {
    match encoding {
        TextEncoding::Utf16LeBom => {
            let mut out = Vec::with_capacity(UTF16_LE_BOM.len() + text.len() * 2);
            out.extend_from_slice(&UTF16_LE_BOM);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        TextEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(UTF8_BOM.len() + text.len());
            out.extend_from_slice(&UTF8_BOM);
            out.extend_from_slice(text.as_bytes());
            out
        }
        TextEncoding::Utf8 => text.as_bytes().to_vec(),
    }
}

fn split_lines_preserving_endings(text: &str) -> Vec<LineSlice<'_>> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                lines.push(LineSlice {
                    content: &text[start..i],
                    ending: &text[i..i + 2],
                });
                i += 2;
                start = i;
            } else {
                lines.push(LineSlice {
                    content: &text[start..i],
                    ending: &text[i..i + 1],
                });
                i += 1;
                start = i;
            }
        } else if bytes[i] == b'\n' {
            lines.push(LineSlice {
                content: &text[start..i],
                ending: &text[i..i + 1],
            });
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        lines.push(LineSlice {
            content: &text[start..],
            ending: "",
        });
    }
    lines
}

fn parse_section_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
        Some(trimmed[1..trimmed.len() - 1].trim())
    } else {
        None
    }
}

fn is_target_section(section_name: &str) -> bool {
    section_name.eq_ignore_ascii_case(PUBG_SETTINGS_PRIMARY_SECTION)
        || section_name.eq_ignore_ascii_case(PUBG_SETTINGS_ALT_SECTION)
}

fn parse_replay_key_value(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
        return None;
    }
    let (raw_key, raw_val) = trimmed.split_once('=')?;
    if raw_key.trim().eq_ignore_ascii_case(PUBG_REPLAY_SETTING_KEY) {
        Some(raw_val)
    } else {
        None
    }
}

fn parse_ini_bool(raw: &str) -> Option<bool> {
    let cleaned = raw.split(';').next().unwrap_or("").trim();
    if cleaned.eq_ignore_ascii_case("true") || cleaned == "1" {
        Some(true)
    } else if cleaned.eq_ignore_ascii_case("false") || cleaned == "0" {
        Some(false)
    } else {
        None
    }
}

fn inspect_replay_setting_text(text: &str) -> Option<bool> {
    let mut in_target_section = false;
    let mut last_value = None;

    for line in split_lines_preserving_endings(text) {
        if let Some(section) = parse_section_header(line.content) {
            in_target_section = is_target_section(section);
            continue;
        }
        if in_target_section {
            if let Some(raw_val) = parse_replay_key_value(line.content) {
                last_value = parse_ini_bool(raw_val);
            }
        }
    }

    last_value
}

fn patch_replay_setting_text(text: &str, force_insert_if_missing: bool) -> (String, bool) {
    let default_eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = split_lines_preserving_endings(text);

    let mut in_target_section = false;
    let mut found_key = false;
    let mut last_target_non_blank_idx: Option<usize> = None;

    let mut owned_lines: Vec<(String, String)> = Vec::with_capacity(lines.len() + 3);
    for (idx, line) in lines.iter().enumerate() {
        if let Some(section) = parse_section_header(line.content) {
            in_target_section = is_target_section(section);
            if in_target_section {
                last_target_non_blank_idx = Some(idx);
            }
            owned_lines.push((line.content.to_string(), line.ending.to_string()));
            continue;
        }

        if in_target_section {
            if !line.content.trim().is_empty() {
                last_target_non_blank_idx = Some(idx);
            }
            if parse_replay_key_value(line.content).is_some() {
                found_key = true;
                owned_lines.push((
                    format!("{PUBG_REPLAY_SETTING_KEY}=True"),
                    line.ending.to_string(),
                ));
                continue;
            }
        }

        owned_lines.push((line.content.to_string(), line.ending.to_string()));
    }

    if !found_key && force_insert_if_missing {
        let new_entry = format!("{PUBG_REPLAY_SETTING_KEY}=True");
        if let Some(anchor_idx) = last_target_non_blank_idx {
            let inserted_ending = if owned_lines[anchor_idx].1.is_empty() {
                owned_lines[anchor_idx].1 = default_eol.to_string();
                String::new()
            } else {
                default_eol.to_string()
            };
            owned_lines.insert(anchor_idx + 1, (new_entry, inserted_ending));
        } else if owned_lines.is_empty() {
            owned_lines.push((
                format!("[{PUBG_SETTINGS_PRIMARY_SECTION}]"),
                default_eol.to_string(),
            ));
            owned_lines.push((new_entry, default_eol.to_string()));
        } else {
            let had_trailing_newline = !owned_lines
                .last()
                .map(|(_, ending)| ending.is_empty())
                .unwrap_or(true);
            let last_is_blank = owned_lines
                .last()
                .is_some_and(|(content, _)| content.trim().is_empty());

            if !had_trailing_newline {
                if let Some(last) = owned_lines.last_mut() {
                    last.1 = default_eol.to_string();
                }
            }
            if !last_is_blank {
                owned_lines.push((String::new(), default_eol.to_string()));
            }
            owned_lines.push((
                format!("[{PUBG_SETTINGS_PRIMARY_SECTION}]"),
                default_eol.to_string(),
            ));
            owned_lines.push((
                new_entry,
                if had_trailing_newline {
                    default_eol.to_string()
                } else {
                    String::new()
                },
            ));
        }
    }

    let mut out = String::with_capacity(text.len() + 64);
    for (content, ending) in owned_lines {
        out.push_str(&content);
        out.push_str(&ending);
    }
    (out, found_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16le_bom(text: &str) -> Vec<u8> {
        let mut bytes = vec![0xFFu8, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn derives_settings_ini_from_custom_demos_dir_or_local_app_data() {
        let demos = Path::new("/tmp/TslGame/Saved/Demos");
        assert_eq!(
            resolve_pubg_settings_path(Some(demos), None).unwrap(),
            PathBuf::from("/tmp/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini")
        );

        let demos_lower = Path::new("/tmp/TslGame/saved/demos");
        assert_eq!(
            resolve_pubg_settings_path(Some(demos_lower), None).unwrap(),
            PathBuf::from("/tmp/TslGame/saved/Config/WindowsNoEditor/GameUserSettings.ini")
        );

        let local = Path::new("/tmp/LocalAppData");
        assert_eq!(
            resolve_pubg_settings_path(None, Some(local)).unwrap(),
            PathBuf::from(
                "/tmp/LocalAppData/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini"
            )
        );

        // Non-standard demos dir falls back to local_app_data
        let unrelated = Path::new("/tmp/CustomReplays");
        assert_eq!(
            resolve_pubg_settings_path(Some(unrelated), Some(local)).unwrap(),
            PathBuf::from(
                "/tmp/LocalAppData/TslGame/Saved/Config/WindowsNoEditor/GameUserSettings.ini"
            )
        );
        assert_eq!(resolve_pubg_settings_path(None, None), None);
    }

    #[test]
    fn surgical_patch_preserves_utf16le_bom_crlf_repeated_keys_readonly_and_creates_bak() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        let raw_text = concat!(
            "[/Script/TslGame.TslGameUserSettings]\r\n",
            "CustomInputSettins=(ActionKeyList=((ActionName=\"Jump\",Keys=((Key=SpaceBar)))))\r\n",
            "bUseClientReplay=False\r\n",
            "PreloadingMaps=Level_1-1\r\n",
            "PreloadingMaps=Level_1-2\r\n",
            "bUseClientReplay=False\r\n",
        );
        let original_bytes = encode_utf16le_bom(raw_text);
        std::fs::write(&ini, &original_bytes).unwrap();
        let mut perms = std::fs::metadata(&ini).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ini, perms).unwrap();

        let res = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, false);
        assert_eq!(res.status, PubgReplayCheckStatus::AutoEnabled);
        assert!(res.was_readonly_restored);
        assert!(res.message.contains("只读"));
        assert!(std::fs::metadata(&ini).unwrap().permissions().readonly());

        let bak_path = dir.path().join("GameUserSettings.ini.pubgautorec.bak");
        assert!(bak_path.is_file());
        assert_eq!(std::fs::read(&bak_path).unwrap(), original_bytes);
        assert!(!dir.path().join("GameUserSettings.ini.pubgautorec.tmp").exists());

        let updated = std::fs::read(&ini).unwrap();
        assert_eq!(&updated[..2], &[0xFF, 0xFE]); // UTF-16LE BOM preserved
        let expected_text = concat!(
            "[/Script/TslGame.TslGameUserSettings]\r\n",
            "CustomInputSettins=(ActionKeyList=((ActionName=\"Jump\",Keys=((Key=SpaceBar)))))\r\n",
            "bUseClientReplay=True\r\n",
            "PreloadingMaps=Level_1-1\r\n",
            "PreloadingMaps=Level_1-2\r\n",
            "bUseClientReplay=True\r\n",
        );
        assert_eq!(updated, encode_utf16le_bom(expected_text));
        let (_, decoded) = decode_ini_bytes(&updated).unwrap();
        assert!(decoded.contains(
            "CustomInputSettins=(ActionKeyList=((ActionName=\"Jump\",Keys=((Key=SpaceBar)))))"
        ));
        assert_eq!(decoded.matches("PreloadingMaps=").count(), 2);
        assert_eq!(decoded.matches("bUseClientReplay=True").count(), 2);
        assert!(!decoded.contains("bUseClientReplay=False"));
        assert!(decoded.contains("\r\n"));
        assert!(decoded.ends_with("\r\n"));
    }

    #[test]
    fn never_writes_ini_while_pubg_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        let orig = "[/Script/TslGame.TslGameUserSettings]\r\nbUseClientReplay=False\r\n";
        std::fs::write(&ini, orig).unwrap();

        let res = check_and_fix_pubg_replay_on_startup(Some(&ini), true, true, false);
        assert_eq!(res.status, PubgReplayCheckStatus::DisabledWhileRunning);
        assert!(!res.was_readonly_restored);
        assert!(res.message.contains("设置 → 游戏玩法 → 功能 → 回放"));
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), orig);
        assert!(!dir.path().join("GameUserSettings.ini.pubgautorec.bak").exists());

        // Missing key + force_insert_if_missing while running must also never write
        let ini_missing = dir.path().join("MissingKey.ini");
        let orig_missing = "[/Script/TslGame.TslGameUserSettings]\nGamma=100.0\n";
        std::fs::write(&ini_missing, orig_missing).unwrap();
        let res_missing = check_and_fix_pubg_replay_on_startup(Some(&ini_missing), true, true, true);
        assert_eq!(res_missing.status, PubgReplayCheckStatus::NotConfigured);
        assert_eq!(std::fs::read_to_string(&ini_missing).unwrap(), orig_missing);
    }

    #[test]
    fn force_insert_appends_key_inside_tsl_section_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        std::fs::write(
            &ini,
            "[/Script/TslGame.TslGameUserSettings]\nGamma=100.0\n\n[Other]\nA=1\n",
        )
        .unwrap();

        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), None);
        let res = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, false);
        assert_eq!(res.status, PubgReplayCheckStatus::NotConfigured);

        let res_force = check_and_fix_pubg_replay_on_startup(Some(&ini), false, true, true);
        assert_eq!(res_force.status, PubgReplayCheckStatus::AutoEnabled);
        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(true));

        let content = std::fs::read_to_string(&ini).unwrap();
        assert_eq!(
            content,
            "[/Script/TslGame.TslGameUserSettings]\nGamma=100.0\nbUseClientReplay=True\n\n[Other]\nA=1\n"
        );

        // When target section is missing entirely, force_insert appends both section and key
        let ini_no_sec = dir.path().join("NoSection.ini");
        std::fs::write(&ini_no_sec, "[Other]\nA=1\n").unwrap();
        let res_append = check_and_fix_pubg_replay_on_startup(Some(&ini_no_sec), false, true, true);
        assert_eq!(res_append.status, PubgReplayCheckStatus::AutoEnabled);
        assert_eq!(inspect_pubg_replay_setting(&ini_no_sec).unwrap(), Some(true));
        let appended = std::fs::read_to_string(&ini_no_sec).unwrap();
        assert!(appended.starts_with("[Other]\nA=1\n\n[/Script/TslGame.TslGameUserSettings]\nbUseClientReplay=True\n"));
    }

    #[test]
    fn preserves_utf8_bom_lf_no_trailing_newline_and_leaves_other_sections_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        let body = concat!(
            "[UnrelatedSection]\n",
            "bUseClientReplay=False\n",
            "[/Script/TslGame.TslGameUserSettings]\n",
            "CustomInputSettins=(VeryLong=1,Nested=(A=\"B\",C=2))\n",
            "bUseClientReplay=False\n",
            "[TailSection]\n",
            "bUseClientReplay=False"
        );
        let mut raw = vec![0xEFu8, 0xBB, 0xBF];
        raw.extend_from_slice(body.as_bytes());
        std::fs::write(&ini, &raw).unwrap();

        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(false));
        let restored = enable_pubg_replay_setting(&ini, false).unwrap();
        assert!(!restored);

        let updated = std::fs::read(&ini).unwrap();
        assert_eq!(&updated[..3], &[0xEF, 0xBB, 0xBF]);
        let expected_body = concat!(
            "[UnrelatedSection]\n",
            "bUseClientReplay=False\n",
            "[/Script/TslGame.TslGameUserSettings]\n",
            "CustomInputSettins=(VeryLong=1,Nested=(A=\"B\",C=2))\n",
            "bUseClientReplay=True\n",
            "[TailSection]\n",
            "bUseClientReplay=False"
        );
        assert_eq!(&updated[3..], expected_body.as_bytes());
        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(true));
    }

    #[test]
    fn supports_alternate_tsl_section_name_and_last_wins_bool_variants() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("AltSection.ini");
        std::fs::write(
            &ini,
            "[TslGameUserSettings]\nbUseClientReplay=1\nbuseclientreplay=0\n",
        )
        .unwrap();

        // Last key wins: 0 -> false
        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(false));
        enable_pubg_replay_setting(&ini, false).unwrap();
        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(true));
        let patched = std::fs::read_to_string(&ini).unwrap();
        assert_eq!(
            patched,
            "[TslGameUserSettings]\nbUseClientReplay=True\nbUseClientReplay=True\n"
        );

        // Last key wins: False then 1 -> true
        let ini_true = dir.path().join("LastWinsTrue.ini");
        std::fs::write(
            &ini_true,
            "[tslgameusersettings]\nbUseClientReplay=False\nbUseClientReplay=1\n",
        )
        .unwrap();
        assert_eq!(inspect_pubg_replay_setting(&ini_true).unwrap(), Some(true));
    }

    #[test]
    fn does_not_overwrite_existing_backup_file() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        let bak = dir.path().join("GameUserSettings.ini.pubgautorec.bak");

        let sentinel_backup = b"ORIGINAL_FIRST_BACKUP_SENTINEL";
        std::fs::write(&bak, sentinel_backup).unwrap();
        std::fs::write(
            &ini,
            "[/Script/TslGame.TslGameUserSettings]\nbUseClientReplay=False\n",
        )
        .unwrap();

        enable_pubg_replay_setting(&ini, false).unwrap();
        assert_eq!(inspect_pubg_replay_setting(&ini).unwrap(), Some(true));
        assert_eq!(std::fs::read(&bak).unwrap(), sentinel_backup);
    }

    #[test]
    fn handles_file_not_found_disabled_when_auto_enable_false_and_already_enabled() {
        let dir = tempfile::tempdir().unwrap();

        let res_none = check_and_fix_pubg_replay_on_startup(None, false, true, false);
        assert_eq!(res_none.status, PubgReplayCheckStatus::FileNotFound);
        assert!(res_none.ini_path.is_empty());

        let missing = dir.path().join("DoesNotExist.ini");
        let res_missing = check_and_fix_pubg_replay_on_startup(Some(&missing), false, true, true);
        assert_eq!(res_missing.status, PubgReplayCheckStatus::FileNotFound);
        assert!(!missing.exists());

        let disabled_ini = dir.path().join("Disabled.ini");
        let orig = "[/Script/TslGame.TslGameUserSettings]\nbUseClientReplay=False\n";
        std::fs::write(&disabled_ini, orig).unwrap();
        let res_disabled =
            check_and_fix_pubg_replay_on_startup(Some(&disabled_ini), false, false, false);
        assert_eq!(res_disabled.status, PubgReplayCheckStatus::Disabled);
        assert_eq!(std::fs::read_to_string(&disabled_ini).unwrap(), orig);
        assert!(!dir.path().join("Disabled.ini.pubgautorec.bak").exists());

        let enabled_ini = dir.path().join("Enabled.ini");
        std::fs::write(
            &enabled_ini,
            "[/Script/TslGame.TslGameUserSettings]\nbUseClientReplay=True\n",
        )
        .unwrap();
        let res_enabled =
            check_and_fix_pubg_replay_on_startup(Some(&enabled_ini), false, true, false);
        assert_eq!(res_enabled.status, PubgReplayCheckStatus::Enabled);
        assert!(!dir.path().join("Enabled.ini.pubgautorec.bak").exists());
    }

    #[test]
    fn enable_without_force_insert_errors_cleanly_and_preserves_readonly_on_missing_key() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        let orig = "[/Script/TslGame.TslGameUserSettings]\nGamma=100.0\n";
        std::fs::write(&ini, orig).unwrap();
        let mut perms = std::fs::metadata(&ini).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ini, perms).unwrap();

        let err = enable_pubg_replay_setting(&ini, false).unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert!(std::fs::metadata(&ini).unwrap().permissions().readonly());
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), orig);
        assert!(!dir.path().join("GameUserSettings.ini.pubgautorec.bak").exists());
    }

    #[test]
    fn pubg_replay_check_status_serializes_as_snake_case() {
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::Enabled).unwrap(),
            "\"enabled\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::AutoEnabled).unwrap(),
            "\"auto_enabled\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::DisabledWhileRunning).unwrap(),
            "\"disabled_while_running\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::Disabled).unwrap(),
            "\"disabled\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::NotConfigured).unwrap(),
            "\"not_configured\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::FileNotFound).unwrap(),
            "\"file_not_found\""
        );
        assert_eq!(
            serde_json::to_string(&PubgReplayCheckStatus::Error).unwrap(),
            "\"error\""
        );
    }

    #[test]
    fn readonly_guard_restores_readonly_attribute_on_error_drop() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("GameUserSettings.ini");
        std::fs::write(&ini, "test").unwrap();

        let mut ro_perms = std::fs::metadata(&ini).unwrap().permissions();
        ro_perms.set_readonly(true);
        std::fs::set_permissions(&ini, ro_perms.clone()).unwrap();
        assert!(std::fs::metadata(&ini).unwrap().permissions().readonly());

        {
            let mut writable = ro_perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            std::fs::set_permissions(&ini, writable).unwrap();
            assert!(!std::fs::metadata(&ini).unwrap().permissions().readonly());

            let _guard = ReadOnlyRestoreGuard::new(&ini, Some(ro_perms));
            // Simulate early return / error path without calling restore_now()
        }

        assert!(std::fs::metadata(&ini).unwrap().permissions().readonly());
    }
}
