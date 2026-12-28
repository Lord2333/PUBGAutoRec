use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

pub use pubgautorec_plugin_sdk::{
    MatchMetaPayload, PluginEvent, PluginRequest, PROTOCOL_API_VERSION,
};
use pubgautorec_plugin_sdk::{
    ENV_API_VERSION, ENV_FFMPEG_BIN, ENV_PLUGIN_DATA_DIR, ENV_PLUGIN_SECRET_DIR,
};

use crate::library::ExportMetaRecord;
use crate::AppError;

pub const PLUGIN_MANIFEST_FILE: &str = "plugin.json";
pub const SESSION_DIR_PREFIX: &str = "PUBGAutoRec-session-";

const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const AUTH_LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const CANCEL_GRACE_PERIOD: Duration = Duration::from_secs(2);
const TIMEOUT_KILL_GRACE: Duration = Duration::from_millis(300);
const POST_TERMINAL_EXIT_GRACE: Duration = Duration::from_secs(2);
const MAX_STDERR_LINES: usize = 50;
const MAX_STDERR_LINE_BYTES: usize = 1024;
const MAX_STDOUT_LINE_RETAIN_BYTES: usize = 64 * 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PluginRuntime {
    #[default]
    Native,
    Python,
    Node,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    #[default]
    CloudDrive,
    Social,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    None,
    Form,
    Qr,
    QrOrCookie,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub default_template: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub options: Vec<FieldOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginEntry {
    #[serde(default)]
    pub windows: Option<String>,
    #[serde(default)]
    pub unix: Option<String>,
}

impl PluginEntry {
    /// Returns the relative entry path declared for the current host operating system.
    pub fn for_current_os(&self) -> Option<&str> {
        #[cfg(windows)]
        {
            self.windows.as_deref()
        }
        #[cfg(not(windows))]
        {
            self.unix.as_deref()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginAuthSchema {
    #[serde(default)]
    pub mode: AuthMode,
    #[serde(default)]
    pub login_fields: Vec<FieldSchema>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCapabilities {
    #[serde(default = "default_true")]
    pub supports_progress: bool,
    #[serde(default = "default_true")]
    pub supports_cancel: bool,
}

impl Default for PluginCapabilities {
    fn default() -> Self {
        Self {
            supports_progress: true,
            supports_cancel: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub category: PluginCategory,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub runtime: PluginRuntime,
    pub entry: PluginEntry,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub auth: PluginAuthSchema,
    #[serde(default)]
    pub upload_fields: Vec<FieldSchema>,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    pub entry_path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginDiscoveryResult {
    pub plugins: Vec<DiscoveredPlugin>,
    pub warnings: Vec<String>,
}

/// Validates a plugin identifier so it can safely be used as a single path segment.
///
/// Only non-empty ASCII alphanumeric characters, `-`, and `_` are accepted.
pub fn validate_plugin_id(id: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(AppError::InvalidInput(format!(
            "非法插件 ID: {id:?}（仅允许 1-64 位 ASCII 字母、数字、'-' 与 '_'）"
        )));
    }
    Ok(())
}

/// Validates that `rel` is a purely relative file path strictly contained inside `plugin_dir`.
///
/// Rejects empty paths, NUL bytes, Windows drive prefixes, `..` traversal, root prefixes,
/// symlinks escaping `plugin_dir`, and non-file targets.
pub fn validate_entry_path(plugin_dir: &Path, rel: &str) -> Result<PathBuf, AppError> {
    if rel.trim().is_empty() || rel.contains('\0') {
        return Err(AppError::InvalidInput(
            "插件入口路径不能为空或包含非法空字符".to_string(),
        ));
    }

    // Reject Windows drive prefixes (e.g. "C:\..." or "D:foo") and leading separators across all OSes.
    let bytes = rel.as_bytes();
    if bytes.starts_with(b"/")
        || bytes.starts_with(b"\\")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return Err(AppError::InvalidInput(format!(
            "插件入口路径禁止使用绝对路径或盘符: {rel:?}"
        )));
    }

    let normalized_rel = rel.replace('\\', "/");
    for candidate_path in [Path::new(rel), Path::new(&normalized_rel)] {
        let mut saw_normal = false;
        for comp in candidate_path.components() {
            match comp {
                Component::Normal(_) => saw_normal = true,
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(AppError::InvalidInput(format!(
                        "插件入口路径禁止越权遍历: {rel:?}"
                    )));
                }
            }
        }
        if !saw_normal {
            return Err(AppError::InvalidInput(format!(
                "插件入口路径无效: {rel:?}"
            )));
        }
    }

    let canon_dir = fs::canonicalize(plugin_dir).map_err(|err| {
        AppError::InvalidInput(format!(
            "无法解析插件目录 {}: {err}",
            plugin_dir.display()
        ))
    })?;
    if !canon_dir.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "插件目录不存在或不是文件夹: {}",
            plugin_dir.display()
        )));
    }

    let candidate = plugin_dir.join(rel);
    let canon_entry = fs::canonicalize(&candidate).map_err(|err| {
        AppError::InvalidInput(format!(
            "插件入口文件不存在或无法访问 ({rel}): {err}"
        ))
    })?;

    if !canon_entry.starts_with(&canon_dir) || canon_entry == canon_dir {
        return Err(AppError::InvalidInput(format!(
            "插件入口路径逃逸出插件目录: {rel:?}"
        )));
    }

    if !canon_entry.is_file() {
        return Err(AppError::InvalidInput(format!(
            "插件入口目标不是普通文件: {rel:?}"
        )));
    }

    Ok(canon_entry)
}

/// Scans immediate subdirectories of `plugins_dir` for valid `plugin.json` manifests.
///
/// If `plugins_dir` does not exist or is not a directory, returns an empty result with 0 warnings.
pub fn discover_plugins(plugins_dir: &Path) -> PluginDiscoveryResult {
    let mut result = PluginDiscoveryResult::default();
    if !plugins_dir.is_dir() {
        return result;
    }

    let entries = match fs::read_dir(plugins_dir) {
        Ok(read_dir) => read_dir,
        Err(err) => {
            result
                .warnings
                .push(format!("无法读取插件目录 {}: {err}", plugins_dir.display()));
            return result;
        }
    };

    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    for entry_res in entries {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                result
                    .warnings
                    .push(format!("扫描插件目录条目失败：{err}"));
                continue;
            }
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if dir_name.starts_with('.') || dir_name == "__MACOSX" {
            continue;
        }
        subdirs.push((dir_name, path));
    }

    // Sort subdirectories deterministically so duplicate ID checks and warning order are stable.
    subdirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut seen_ids: HashSet<String> = HashSet::new();

    for (dir_name, subdir_path) in subdirs {
        let manifest_path = subdir_path.join(PLUGIN_MANIFEST_FILE);
        if !manifest_path.is_file() {
            result.warnings.push(format!(
                "插件目录 \"{dir_name}\" 缺少 {PLUGIN_MANIFEST_FILE} 清单文件，已跳过"
            ));
            continue;
        }

        let bytes = match fs::read(&manifest_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                result.warnings.push(format!(
                    "无法读取插件目录 \"{dir_name}\" 的 {PLUGIN_MANIFEST_FILE}：{err}"
                ));
                continue;
            }
        };

        let manifest: PluginManifest = match serde_json::from_slice(&bytes) {
            Ok(manifest) => manifest,
            Err(err) => {
                result.warnings.push(format!(
                    "插件目录 \"{dir_name}\" 的 {PLUGIN_MANIFEST_FILE} JSON 解析失败：{err}"
                ));
                continue;
            }
        };

        if manifest.api_version != PROTOCOL_API_VERSION {
            result.warnings.push(format!(
                "插件 \"{}\"（目录 \"{dir_name}\"）声明的协议版本 api_version={} 不受支持（当前仅支持 v{}）",
                manifest.id, manifest.api_version, PROTOCOL_API_VERSION
            ));
            continue;
        }

        if let Err(err) = validate_plugin_id(&manifest.id) {
            result.warnings.push(format!(
                "插件目录 \"{dir_name}\" 的清单 ID 校验失败：{err}"
            ));
            continue;
        }

        if manifest.name.trim().is_empty() {
            result.warnings.push(format!(
                "插件 \"{}\"（目录 \"{dir_name}\"）缺少有效的名称（name），已跳过",
                manifest.id
            ));
            continue;
        }

        if seen_ids.contains(&manifest.id) {
            result.warnings.push(format!(
                "检测到重复插件 ID \"{}\"（目录 \"{dir_name}\"），已忽略重复项",
                manifest.id
            ));
            continue;
        }

        let Some(rel_entry) = manifest
            .entry
            .for_current_os()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            result.warnings.push(format!(
                "插件 \"{}\"（目录 \"{dir_name}\"）未声明当前操作系统的入口文件（entry）",
                manifest.id
            ));
            continue;
        };

        let entry_path = match validate_entry_path(&subdir_path, rel_entry) {
            Ok(path) => path,
            Err(err) => {
                result.warnings.push(format!(
                    "插件 \"{}\"（目录 \"{dir_name}\"）入口路径校验失败：{err}",
                    manifest.id
                ));
                continue;
            }
        };

        seen_ids.insert(manifest.id.clone());
        result.plugins.push(DiscoveredPlugin {
            manifest,
            dir: subdir_path,
            entry_path,
        });
    }

    result
        .plugins
        .sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    result
}

/// Manages strict separation between persistent non-secret plugin data (`<plugins>/<id>/data`)
/// and sensitive login credentials (`<plugins>/<id>/data/secrets` vs. ephemeral `%TEMP%` session dir).
#[derive(Debug, Clone)]
pub struct SecretDirManager {
    plugins_dir: PathBuf,
    session_name: String,
    session_dir: PathBuf,
}

impl SecretDirManager {
    /// Creates a manager with a unique per-run ephemeral session directory name under `temp_root`.
    ///
    /// The ephemeral directory is created lazily when `secret_dir_for(..., true)` is first called.
    pub fn new(temp_root: PathBuf, plugins_dir: PathBuf) -> Self {
        let session_name = format!("{SESSION_DIR_PREFIX}{}", Uuid::new_v4());
        let session_dir = temp_root.join(&session_name);
        Self {
            plugins_dir,
            session_name,
            session_dir,
        }
    }

    /// Returns the per-run ephemeral session directory path under `temp_root`.
    pub fn session_dir(&self) -> &Path {
        &self.session_dir
    }

    /// Returns the unique directory name (`PUBGAutoRec-session-<uuid>`) for this run.
    pub fn session_name(&self) -> &str {
        &self.session_name
    }

    /// Returns the persistent non-secret plugin data directory (`<plugins_dir>/<plugin_id>/data`).
    pub fn data_dir_for(&self, plugin_id: &str) -> PathBuf {
        self.plugins_dir.join(plugin_id).join("data")
    }

    /// Resolves and creates the secret directory for `plugin_id`.
    ///
    /// - When `ephemeral == true`, returns `<temp_root>/PUBGAutoRec-session-<uuid>/<plugin_id>`
    ///   (never writes credentials under `plugins_dir`).
    /// - When `ephemeral == false`, returns `<plugins_dir>/<plugin_id>/data/secrets`.
    pub fn secret_dir_for(&self, plugin_id: &str, ephemeral: bool) -> Result<PathBuf, AppError> {
        validate_plugin_id(plugin_id)?;
        let dir = if ephemeral {
            self.session_dir.join(plugin_id)
        } else {
            self.plugins_dir.join(plugin_id).join("data").join("secrets")
        };
        fs::create_dir_all(&dir)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perm = fs::Permissions::from_mode(0o700);
            if ephemeral {
                let _ = fs::set_permissions(&self.session_dir, perm.clone());
            }
            let _ = fs::set_permissions(&dir, perm);
        }

        Ok(dir)
    }

    /// Synchronously removes this run's ephemeral session directory if it exists.
    pub fn cleanup_ephemeral_session(&self) -> Result<(), AppError> {
        match fs::remove_dir_all(&self.session_dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    /// Removes persisted `<plugins_dir>/*/data/secrets` directories while preserving
    /// `<plugins_dir>/*/data/settings.json` and all other non-secret data files.
    pub fn wipe_persisted_secrets(plugins_dir: &Path) {
        let Ok(entries) = fs::read_dir(plugins_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            let secrets_dir = entry.path().join("data").join("secrets");
            match fs::remove_dir_all(&secrets_dir) {
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    warn!(
                        "Failed to wipe persisted plugin secrets at {}: {err}",
                        secrets_dir.display()
                    );
                }
            }
        }
    }

    /// Removes orphaned `PUBGAutoRec-session-*` directories left under `temp_root` by prior crashes
    /// (excluding `current_session_name` when provided). If `ephemeral_enabled` is true, also wipes
    /// persisted `<plugins_dir>/*/data/secrets` while preserving non-secret `settings.json`.
    pub fn sweep_stale_sessions(
        temp_root: &Path,
        plugins_dir: &Path,
        ephemeral_enabled: bool,
        current_session_name: Option<&str>,
    ) {
        if let Ok(entries) = fs::read_dir(temp_root) {
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(name) = file_name.to_str() else {
                    continue;
                };
                if !name.starts_with(SESSION_DIR_PREFIX) {
                    continue;
                }
                if current_session_name.is_some_and(|cur| cur == name) {
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                match fs::remove_dir_all(entry.path()) {
                    Ok(()) => {}
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(err) => {
                        warn!(
                            "Failed to remove stale plugin session dir {}: {err}",
                            entry.path().display()
                        );
                    }
                }
            }
        }

        if ephemeral_enabled {
            Self::wipe_persisted_secrets(plugins_dir);
        }
    }
}

fn strip_unresolved_placeholders(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("}}") {
            rest = &after_open[end + 2..];
        } else {
            out.push_str(after_open);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Expands plugin upload field `default_template` placeholders using optional match metadata.
///
/// Supported placeholders: `{{map}}`, `{{kills}}`, `{{rank}}`, `{{date}}`, `{{filename}}`, `{{title}}`.
/// Gracefully degrades when `meta` or optional match fields are absent so no raw `{{...}}` braces remain.
pub fn render_template(
    template: &str,
    meta: Option<&ExportMetaRecord>,
    file_name: &str,
) -> String {
    let bare_name = Path::new(file_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let file_stem = Path::new(bare_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(bare_name);

    let map_val = meta
        .and_then(|m| m.map_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let kills_val = meta.and_then(|m| m.kills);
    let rank_val = meta.and_then(|m| m.rank);

    let date_val = meta
        .filter(|m| m.created_at_ms > 0)
        .and_then(|m| Local.timestamp_millis_opt(m.created_at_ms).single())
        .unwrap_or_else(Local::now)
        .format("%Y-%m-%d")
        .to_string();

    let title_val = match meta {
        Some(m) => {
            if let Some(map) = map_val {
                let mut parts = vec![map.to_string()];
                if let Some(k) = kills_val {
                    parts.push(format!("{k}杀"));
                }
                if let Some(r) = rank_val {
                    parts.push(format!("#{r}"));
                }
                parts.join(" ")
            } else if !m.label.trim().is_empty() {
                m.label.trim().to_string()
            } else {
                file_stem.to_string()
            }
        }
        None => file_stem.to_string(),
    };

    let mut result = template.to_string();
    let mut had_missing_field = false;

    match map_val {
        Some(map) => {
            result = result.replace("{{map}}", map);
        }
        None => {
            if result.contains("{{map}}") {
                had_missing_field = true;
            }
            result = result.replace("{{map}}", "");
        }
    }

    match kills_val {
        Some(k) => {
            result = result.replace("{{kills}}", &k.to_string());
        }
        None => {
            if result.contains("{{kills}}") {
                had_missing_field = true;
            }
            result = result.replace("{{kills}}杀", "");
            result = result.replace("{{kills}}", "");
        }
    }

    match rank_val {
        Some(r) => {
            result = result.replace("{{rank}}", &r.to_string());
        }
        None => {
            if result.contains("{{rank}}") {
                had_missing_field = true;
            }
            result = result.replace("#{{rank}}", "");
            result = result.replace("{{rank}}", "");
        }
    }

    result = result
        .replace("{{date}}", &date_val)
        .replace("{{filename}}", bare_name)
        .replace("{{title}}", &title_val);

    if result.contains("{{") {
        had_missing_field = true;
        result = strip_unresolved_placeholders(&result);
    }

    // Collapse runs of spaces left by removed placeholders while preserving line breaks.
    let mut collapsed = String::with_capacity(result.len());
    let mut prev_space = false;
    for ch in result.chars() {
        if ch == ' ' {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    let mut cleaned = collapsed.trim().to_string();

    if had_missing_field {
        let mut changed = true;
        while changed {
            changed = false;
            for sep in ["- ", " -", "| ", " |", "/ ", " /"] {
                if let Some(stripped) = cleaned.strip_prefix(sep) {
                    cleaned = stripped.trim().to_string();
                    changed = true;
                }
                if let Some(stripped) = cleaned.strip_suffix(sep) {
                    cleaned = stripped.trim().to_string();
                    changed = true;
                }
            }
        }
        if matches!(cleaned.as_str(), "-" | "|" | "/") {
            cleaned.clear();
        }
    }

    if cleaned.is_empty() && !template.trim().is_empty() {
        file_stem.to_string()
    } else {
        cleaned
    }
}

/// Returns the protocol-specified default timeout for non-upload actions.
///
/// - `auth_status`: 10s
/// - `auth_login`: 180s
/// - `auth_logout`: 10s
/// - `upload` / `cancel`: `None` (uploads use idle-timeout protection instead of a fixed total cap)
pub fn default_timeout_for_request(request: &PluginRequest) -> Option<Duration> {
    match request {
        PluginRequest::AuthStatus => Some(AUTH_STATUS_TIMEOUT),
        PluginRequest::AuthLogin { .. } => Some(AUTH_LOGIN_TIMEOUT),
        PluginRequest::AuthLogout => Some(AUTH_LOGOUT_TIMEOUT),
        PluginRequest::Upload { .. } | PluginRequest::Cancel => None,
    }
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let with_exe = dir.join(format!("{binary}.exe"));
            if is_executable_file(&with_exe) {
                return Some(with_exe);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn normalize_spawn_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(rest) = path
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .filter(|rest| !rest.starts_with("UNC\\"))
        {
            return PathBuf::from(rest);
        }
        path.to_path_buf()
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

#[cfg(windows)]
struct JobObjectGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// SAFETY: A Win32 Job Object HANDLE is an opaque kernel handle safe to transfer across threads.
#[cfg(windows)]
unsafe impl Send for JobObjectGuard {}

// SAFETY: JobObjectGuard does not allow shared mutation; TerminateJobObject/CloseHandle are thread-safe.
#[cfg(windows)]
unsafe impl Sync for JobObjectGuard {}

#[cfg(windows)]
impl JobObjectGuard {
    fn attach(child: &tokio::process::Child) -> Option<Self> {
        use std::mem::{size_of, zeroed};
        use std::ptr::{from_ref, null};
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        let proc_handle: HANDLE = child.raw_handle()?;
        // SAFETY: Creating an unnamed Job Object with default security attributes.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            warn!("CreateJobObjectW failed; child process tree will not be job-managed");
            return None;
        }

        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is a plain C repr struct valid when zeroed.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let info_ptr = from_ref(&info).cast::<core::ffi::c_void>();
        let info_len = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0);

        // SAFETY: job is a valid handle and info_ptr points to info_len readable bytes.
        let set_ok = unsafe {
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, info_ptr, info_len)
        };
        if set_ok == 0 {
            warn!("SetInformationJobObject(KILL_ON_JOB_CLOSE) failed");
            // SAFETY: Closing valid handle created above.
            unsafe {
                CloseHandle(job);
            }
            return None;
        }

        // SAFETY: Both job and proc_handle are valid Win32 handles.
        let assign_ok = unsafe { AssignProcessToJobObject(job, proc_handle) };
        if assign_ok == 0 {
            tracing::debug!("AssignProcessToJobObject returned 0 (process may have already exited)");
            // SAFETY: Closing valid handle created above.
            unsafe {
                CloseHandle(job);
            }
            return None;
        }

        Some(Self { handle: job })
    }

    fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        if !self.handle.is_null() {
            // SAFETY: Terminates all processes attached to this job object.
            unsafe {
                TerminateJobObject(self.handle, 1);
            }
        }
    }
}

#[cfg(windows)]
impl Drop for JobObjectGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if !self.handle.is_null() {
            // SAFETY: Closing the job object handle with JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            // terminates any remaining processes in the child tree and frees the kernel handle.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
struct JobObjectGuard;

#[cfg(not(windows))]
impl JobObjectGuard {
    fn attach(_child: &tokio::process::Child) -> Option<Self> {
        None
    }

    fn terminate(&self) {}
}

#[cfg(not(windows))]
impl Drop for JobObjectGuard {
    fn drop(&mut self) {}
}

fn build_command(
    plugin: &DiscoveredPlugin,
    data_dir: &Path,
    secret_dir: &Path,
    ffmpeg_bin: Option<&Path>,
) -> tokio::process::Command {
    let entry = normalize_spawn_path(&plugin.entry_path);
    let work_dir = normalize_spawn_path(&plugin.dir);

    let mut cmd = match plugin.manifest.runtime {
        PluginRuntime::Native => tokio::process::Command::new(&entry),
        PluginRuntime::Python => {
            #[cfg(windows)]
            let mut c = if find_in_path("py").is_some() {
                let mut py = tokio::process::Command::new("py");
                py.arg("-3");
                py
            } else if find_in_path("python").is_some() {
                tokio::process::Command::new("python")
            } else {
                tokio::process::Command::new("python3")
            };
            #[cfg(not(windows))]
            let mut c = if find_in_path("python3").is_some() {
                tokio::process::Command::new("python3")
            } else {
                tokio::process::Command::new("python")
            };
            c.arg("-u");
            c.arg(&entry);
            c.env("PYTHONUNBUFFERED", "1");
            c.env("PYTHONIOENCODING", "utf-8");
            c
        }
        PluginRuntime::Node => {
            let mut c = tokio::process::Command::new("node");
            c.arg(&entry);
            c
        }
    };

    for arg in &plugin.manifest.args {
        cmd.arg(arg);
    }

    cmd.current_dir(&work_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env(ENV_API_VERSION, PROTOCOL_API_VERSION.to_string())
        .env(ENV_PLUGIN_DATA_DIR, normalize_spawn_path(data_dir))
        .env(ENV_PLUGIN_SECRET_DIR, normalize_spawn_path(secret_dir));

    if let Some(ffmpeg) = ffmpeg_bin {
        cmd.env(ENV_FFMPEG_BIN, normalize_spawn_path(ffmpeg));
    }

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(instant) => tokio::time::sleep_until(instant).await,
        None => std::future::pending::<()>().await,
    }
}

struct ActiveJob {
    job_guard: Option<JobObjectGuard>,
    cancel_token: CancellationToken,
    terminated: AtomicBool,
    #[cfg(unix)]
    pid: u32,
    #[cfg(unix)]
    reaped: AtomicBool,
}

impl ActiveJob {
    fn new(
        job_guard: Option<JobObjectGuard>,
        #[allow(unused_variables)] pid: Option<u32>,
        cancel_token: CancellationToken,
    ) -> Self {
        Self {
            job_guard,
            cancel_token,
            terminated: AtomicBool::new(false),
            #[cfg(unix)]
            pid: pid.unwrap_or(0),
            #[cfg(unix)]
            reaped: AtomicBool::new(false),
        }
    }

    fn mark_reaped(&self) {
        #[cfg(unix)]
        self.reaped.store(true, Ordering::SeqCst);
    }

    /// Synchronously terminates the managed child process (and its Windows Job Object tree)
    /// and cancels the runner token. Safe to invoke multiple times or concurrently with drop.
    fn terminate(&self) {
        self.cancel_token.cancel();
        if self.terminated.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(guard) = self.job_guard.as_ref() {
            guard.terminate();
        }
        #[cfg(unix)]
        {
            if self.pid != 0 && !self.reaped.load(Ordering::SeqCst) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &self.pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

struct ActiveJobRegistration<'a> {
    host: &'a PluginHost,
    id: u64,
}

impl Drop for ActiveJobRegistration<'_> {
    fn drop(&mut self) {
        let mut map = self
            .host
            .active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.remove(&self.id);
    }
}

async fn terminate_child_gracefully(
    child: &mut tokio::process::Child,
    stdin: &mut Option<tokio::process::ChildStdin>,
    active_job: &ActiveJob,
    grace: Duration,
) {
    if let Some(mut s) = stdin.take() {
        if let Ok(mut cancel_line) = serde_json::to_string(&PluginRequest::Cancel) {
            cancel_line.push('\n');
            let _ = s.write_all(cancel_line.as_bytes()).await;
            let _ = s.flush().await;
        }
    }

    if tokio::time::timeout(grace, child.wait()).await.is_err() {
        active_job.terminate();
        let _ = child.kill().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    }
    active_job.mark_reaped();
}

async fn collect_stderr(mut task: tokio::task::JoinHandle<Vec<String>>) -> String {
    match tokio::time::timeout(Duration::from_millis(250), &mut task).await {
        Ok(Ok(lines)) => lines.join(" | "),
        Ok(Err(_)) => String::new(),
        Err(_) => {
            task.abort();
            String::new()
        }
    }
}

fn format_stderr_suffix(stderr_summary: &str) -> String {
    let trimmed = stderr_summary.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("（stderr: {trimmed}）")
    }
}

/// Host engine responsible for executing external plugins via the JSONL protocol v1.
///
/// Serializes concurrent actions targeting the same `plugin_id` while allowing actions
/// for different plugins to run concurrently.
pub struct PluginHost {
    secrets: Arc<SecretDirManager>,
    ffmpeg_bin: Option<PathBuf>,
    plugin_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    active_jobs: StdMutex<HashMap<u64, Arc<ActiveJob>>>,
    next_job_id: AtomicU64,
}

impl PluginHost {
    pub fn new(secrets: Arc<SecretDirManager>, ffmpeg_bin: Option<PathBuf>) -> Self {
        Self {
            secrets,
            ffmpeg_bin,
            plugin_locks: StdMutex::new(HashMap::new()),
            active_jobs: StdMutex::new(HashMap::new()),
            next_job_id: AtomicU64::new(1),
        }
    }

    pub fn secrets(&self) -> &Arc<SecretDirManager> {
        &self.secrets
    }

    fn register_active_job(&self, job: Arc<ActiveJob>) -> ActiveJobRegistration<'_> {
        let id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let mut map = self
            .active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(id, job);
        ActiveJobRegistration { host: self, id }
    }

    /// Synchronously terminates all currently running plugin subprocesses (including their
    /// Windows Job Object process trees), returning the number of active processes terminated.
    ///
    /// Designed for application shutdown (`RunEvent::Exit` / force-exit) immediately before
    /// deleting ephemeral secret directories so no live subprocess races with directory removal.
    pub fn terminate_all_active(&self) -> usize {
        let snapshot: Vec<Arc<ActiveJob>> = {
            let mut map = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.drain().map(|(_, job)| job).collect()
        };
        let count = snapshot.len();
        for job in snapshot {
            job.terminate();
        }
        count
    }

    /// Returns the number of currently running plugin subprocesses tracked by this host.
    pub fn active_process_count(&self) -> usize {
        self.active_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    fn lock_for_plugin(&self, plugin_id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self
            .plugin_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(plugin_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn verify_plugin_entry(plugin: &DiscoveredPlugin) -> Result<(), AppError> {
        validate_plugin_id(&plugin.manifest.id)?;
        let canon_dir = fs::canonicalize(&plugin.dir).map_err(|err| {
            AppError::InvalidInput(format!(
                "无法解析插件目录 {}: {err}",
                plugin.dir.display()
            ))
        })?;
        let canon_entry = fs::canonicalize(&plugin.entry_path).map_err(|err| {
            AppError::InvalidInput(format!(
                "插件入口文件无法访问 {}: {err}",
                plugin.entry_path.display()
            ))
        })?;
        if !canon_entry.starts_with(&canon_dir) || !canon_entry.is_file() {
            return Err(AppError::InvalidInput(format!(
                "插件 \"{}\" 入口路径校验未通过",
                plugin.manifest.id
            )));
        }
        Ok(())
    }

    /// Executes a single plugin action over JSONL stdin/stdout.
    ///
    /// - Serializes per `plugin.manifest.id` (cross-plugin calls run concurrently).
    /// - Keeps child stdin open until completion/cancellation so `{"action":"cancel"}\n` can be delivered.
    /// - Streams valid `PluginEvent` lines to `on_event` while warning and skipping malformed stdout lines.
    /// - For `Upload` requests, `timeout` acts as an idle timeout (defaulting to 60s when `supports_progress` is true).
    /// - For auth actions, `timeout` acts as a total deadline (defaulting to 10s for status/logout and 180s for login),
    ///   including time spent waiting on the per-plugin mutex.
    pub async fn run_action<F>(
        &self,
        plugin: &DiscoveredPlugin,
        request: PluginRequest,
        ephemeral: bool,
        timeout: Option<Duration>,
        cancel: CancellationToken,
        on_event: F,
    ) -> Result<PluginEvent, AppError>
    where
        F: Fn(PluginEvent) + Send + Sync,
    {
        Self::verify_plugin_entry(plugin)?;

        let is_upload = matches!(request, PluginRequest::Upload { .. });
        let idle_timeout = if is_upload {
            timeout.or(if plugin.manifest.capabilities.supports_progress {
                Some(DEFAULT_UPLOAD_IDLE_TIMEOUT)
            } else {
                None
            })
        } else {
            None
        };
        let fixed_deadline = if is_upload {
            None
        } else {
            timeout
                .or_else(|| default_timeout_for_request(&request))
                .map(|d| tokio::time::Instant::now() + d)
        };

        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }

        let plugin_lock = self.lock_for_plugin(&plugin.manifest.id);
        let _plugin_guard = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            _ = sleep_until_opt(fixed_deadline) => {
                return Err(AppError::Plugin(format!(
                    "插件 \"{}\" 等待前序任务释放超时",
                    plugin.manifest.id
                )));
            }
            guard = plugin_lock.lock_owned() => guard,
        };

        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if fixed_deadline.is_some_and(|d| tokio::time::Instant::now() >= d) {
            return Err(AppError::Plugin(format!(
                "插件 \"{}\" 执行超时",
                plugin.manifest.id
            )));
        }

        let data_dir = self.secrets.data_dir_for(&plugin.manifest.id);
        fs::create_dir_all(&data_dir)?;
        let secret_dir = self.secrets.secret_dir_for(&plugin.manifest.id, ephemeral)?;

        let mut cmd = build_command(plugin, &data_dir, &secret_dir, self.ffmpeg_bin.as_deref());
        let mut child = cmd.spawn().map_err(|err| {
            AppError::Plugin(format!(
                "无法启动插件 \"{}\"（{}）：{err}",
                plugin.manifest.id,
                plugin.entry_path.display()
            ))
        })?;

        let effective_cancel = cancel.child_token();
        let job_guard = JobObjectGuard::attach(&child);
        // Declare `active_job` before `active_reg` so Rust's reverse drop order unregisters
        // from `active_jobs` before releasing the runner's `Arc<ActiveJob>`.
        let active_job = Arc::new(ActiveJob::new(
            job_guard,
            child.id(),
            effective_cancel.clone(),
        ));
        let active_reg = self.register_active_job(Arc::clone(&active_job));

        let mut stdin = Some(child.stdin.take().ok_or_else(|| {
            AppError::Plugin(format!("无法获取插件 \"{}\" 的 stdin 管道", plugin.manifest.id))
        })?);
        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::Plugin(format!("无法获取插件 \"{}\" 的 stdout 管道", plugin.manifest.id))
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            AppError::Plugin(format!("无法获取插件 \"{}\" 的 stderr 管道", plugin.manifest.id))
        })?;

        let stderr_plugin_id = plugin.manifest.id.clone();
        let stderr_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut buf = Vec::new();
            let mut ring: VecDeque<String> = VecDeque::with_capacity(MAX_STDERR_LINES);
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if buf.len() > MAX_STDERR_LINE_BYTES {
                            buf.truncate(MAX_STDERR_LINE_BYTES);
                        }
                        let text = String::from_utf8_lossy(&buf).trim().to_string();
                        if text.is_empty() {
                            continue;
                        }
                        warn!(plugin_id = %stderr_plugin_id, "plugin stderr: {text}");
                        if ring.len() == MAX_STDERR_LINES {
                            ring.pop_front();
                        }
                        ring.push_back(text);
                    }
                }
            }
            ring.into_iter().collect::<Vec<_>>()
        });

        // Write the initial request line and intentionally keep stdin open for future cancellation.
        let mut req_line = serde_json::to_string(&request)?;
        req_line.push('\n');
        if let Some(ref mut s) = stdin {
            if let Err(err) = s.write_all(req_line.as_bytes()).await {
                warn!(
                    plugin_id = %plugin.manifest.id,
                    "failed to write initial request to plugin stdin: {err}"
                );
            } else if let Err(err) = s.flush().await {
                warn!(
                    plugin_id = %plugin.manifest.id,
                    "failed to flush initial request to plugin stdin: {err}"
                );
            }
        }

        let mut reader = BufReader::new(stdout);
        let mut line_buf = Vec::new();
        let mut terminal_event: Option<PluginEvent> = None;
        let mut plugin_error: Option<(String, String)> = None;

        loop {
            line_buf.clear();
            if line_buf.capacity() > MAX_STDOUT_LINE_RETAIN_BYTES {
                line_buf.shrink_to(4096);
            }

            let iter_deadline = if is_upload {
                idle_timeout.map(|d| tokio::time::Instant::now() + d)
            } else {
                fixed_deadline
            };

            tokio::select! {
                biased;
                _ = effective_cancel.cancelled() => {
                    terminate_child_gracefully(
                        &mut child,
                        &mut stdin,
                        &active_job,
                        CANCEL_GRACE_PERIOD,
                    ).await;
                    drop(active_reg);
                    drop(active_job);
                    let _ = collect_stderr(stderr_task).await;
                    return Err(AppError::Cancelled);
                }
                _ = sleep_until_opt(iter_deadline) => {
                    terminate_child_gracefully(
                        &mut child,
                        &mut stdin,
                        &active_job,
                        TIMEOUT_KILL_GRACE,
                    ).await;
                    drop(active_reg);
                    drop(active_job);
                    let stderr_summary = collect_stderr(stderr_task).await;
                    let suffix = format_stderr_suffix(&stderr_summary);
                    return Err(AppError::Plugin(format!(
                        "插件 \"{}\" 执行超时{suffix}",
                        plugin.manifest.id
                    )));
                }
                read_res = reader.read_until(b'\n', &mut line_buf) => {
                    match read_res {
                        Ok(0) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&line_buf);
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<PluginEvent>(trimmed) {
                                Ok(evt) => {
                                    on_event(evt.clone());
                                    match evt {
                                        PluginEvent::Error { code, message } => {
                                            plugin_error = Some((code, message));
                                            break;
                                        }
                                        PluginEvent::Done { .. }
                                        | PluginEvent::AuthResult { .. } => {
                                            terminal_event = Some(evt);
                                            break;
                                        }
                                        PluginEvent::Qr { .. }
                                        | PluginEvent::QrStatus { .. }
                                        | PluginEvent::Progress { .. } => {}
                                    }
                                }
                                Err(err) => {
                                    warn!(
                                        plugin_id = %plugin.manifest.id,
                                        line = %trimmed,
                                        "ignoring malformed non-JSON stdout line from plugin: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            warn!(
                                plugin_id = %plugin.manifest.id,
                                "error reading stdout from plugin: {err}"
                            );
                            break;
                        }
                    }
                }
            }
        }

        // Close stdin so the child can finish cleanly now that stdout ended or a terminal event arrived.
        drop(stdin.take());

        let exit_status = match tokio::time::timeout(POST_TERMINAL_EXIT_GRACE, child.wait()).await {
            Ok(Ok(status)) => Some(status),
            Ok(Err(err)) => {
                warn!(
                    plugin_id = %plugin.manifest.id,
                    "failed to wait on plugin process: {err}"
                );
                None
            }
            Err(_) => {
                active_job.terminate();
                let _ = child.kill().await;
                tokio::time::timeout(Duration::from_secs(1), child.wait())
                    .await
                    .ok()
                    .and_then(Result::ok)
            }
        };

        active_job.mark_reaped();
        drop(active_reg);
        drop(active_job);
        let stderr_summary = collect_stderr(stderr_task).await;

        // If the plugin already delivered a terminal Done/AuthResult event, preserve it even if
        // a late cancel fired while waiting for the subprocess to finish exiting.
        if let Some(evt) = terminal_event {
            return Ok(evt);
        }

        if effective_cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }

        if let Some((code, message)) = plugin_error {
            return Err(AppError::Plugin(format!("[{code}] {message}")));
        }

        let status_desc = match exit_status {
            Some(status) => match status.code() {
                Some(code) => format!("退出码 {code}"),
                None => "被信号终止".to_string(),
            },
            None => "进程异常终止".to_string(),
        };
        let suffix = format_stderr_suffix(&stderr_summary);
        Err(AppError::Plugin(format!(
            "插件 \"{}\" 未返回有效结果（{status_desc}）{suffix}",
            plugin.manifest.id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    fn write_manifest(dir: &Path, json: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(PLUGIN_MANIFEST_FILE), json).unwrap();
    }

    fn write_python_plugin(
        plugins_dir: &Path,
        id: &str,
        script_body: &str,
        supports_progress: bool,
    ) -> DiscoveredPlugin {
        let dir = plugins_dir.join(id);
        fs::create_dir_all(&dir).unwrap();
        let script_name = "plugin.py";
        let script_path = dir.join(script_name);
        fs::write(&script_path, script_body).unwrap();

        let manifest = serde_json::json!({
            "api_version": PROTOCOL_API_VERSION,
            "id": id,
            "name": format!("Test {id}"),
            "version": "0.2.0",
            "category": "cloud_drive",
            "runtime": "python",
            "entry": {
                "windows": script_name,
                "unix": script_name
            },
            "capabilities": {
                "supports_progress": supports_progress,
                "supports_cancel": true
            }
        });
        write_manifest(&dir, &serde_json::to_string_pretty(&manifest).unwrap());

        let discovered = discover_plugins(plugins_dir);
        discovered
            .plugins
            .into_iter()
            .find(|p| p.manifest.id == id)
            .unwrap_or_else(|| {
                panic!(
                    "expected plugin {id} to be discovered; warnings: {:?}",
                    discovered.warnings
                )
            })
    }

    #[test]
    fn discover_plugins_missing_dir_returns_empty_without_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist");
        let res = discover_plugins(&missing);
        assert!(res.plugins.is_empty());
        assert!(res.warnings.is_empty());

        let not_a_dir = tmp.path().join("file.txt");
        fs::write(&not_a_dir, b"hello").unwrap();
        let res2 = discover_plugins(&not_a_dir);
        assert!(res2.plugins.is_empty());
        assert!(res2.warnings.is_empty());
    }

    #[test]
    fn validate_plugin_id_accepts_valid_and_rejects_unsafe() {
        for valid in ["pan115", "douyin-assist", "webdav_v2", "A1_b-2"] {
            assert!(validate_plugin_id(valid).is_ok(), "should accept {valid}");
        }
        for invalid in [
            "",
            ".",
            "..",
            "../evil",
            "a/b",
            r"a\b",
            "has space",
            "has.dot",
            "bad:id",
            "null\0byte",
            &"a".repeat(65),
        ] {
            assert!(validate_plugin_id(invalid).is_err(), "should reject {invalid:?}");
        }
    }

    #[test]
    fn rejects_path_traversal_and_unsupported_api_version() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&plugins_dir).unwrap();

        // Create an outside target file to ensure even existing external targets are rejected.
        let outside_file = tmp.path().join("outside.bin");
        fs::write(&outside_file, b"outside").unwrap();

        // Plugin A: path traversal outside plugin dir -> rejected with warning
        let plugin_a = plugins_dir.join("plugin-a");
        write_manifest(
            &plugin_a,
            r#"{
                "api_version": 1,
                "id": "plugin-a",
                "name": "Evil Traversal",
                "version": "0.1.0",
                "runtime": "native",
                "entry": {
                    "windows": "../../outside.bin",
                    "unix": "../../outside.bin"
                }
            }"#,
        );

        // Plugin B: unsupported api_version = 2 -> rejected with warning
        let plugin_b = plugins_dir.join("plugin-b");
        fs::create_dir_all(&plugin_b).unwrap();
        fs::write(plugin_b.join("run.bin"), b"ok").unwrap();
        write_manifest(
            &plugin_b,
            r#"{
                "api_version": 2,
                "id": "plugin-b",
                "name": "Future API",
                "version": "1.0.0",
                "runtime": "native",
                "entry": {
                    "windows": "run.bin",
                    "unix": "run.bin"
                }
            }"#,
        );

        // Plugin D: malformed JSON -> rejected with warning without panicking
        let plugin_d = plugins_dir.join("plugin-d");
        write_manifest(&plugin_d, "{ invalid json");

        // Plugin E: invalid id containing traversal -> rejected
        let plugin_e = plugins_dir.join("plugin-e");
        fs::create_dir_all(&plugin_e).unwrap();
        fs::write(plugin_e.join("run.bin"), b"ok").unwrap();
        write_manifest(
            &plugin_e,
            r#"{
                "api_version": 1,
                "id": "../escape",
                "name": "Bad ID",
                "version": "0.1.0",
                "runtime": "native",
                "entry": { "windows": "run.bin", "unix": "run.bin" }
            }"#,
        );

        // Plugin C: valid native entry inside nested dir -> loaded cleanly
        let plugin_c = plugins_dir.join("plugin-c");
        fs::create_dir_all(plugin_c.join("bin")).unwrap();
        let valid_entry = plugin_c.join("bin").join("uploader.bin");
        fs::write(&valid_entry, b"valid").unwrap();
        write_manifest(
            &plugin_c,
            r#"{
                "api_version": 1,
                "id": "plugin-c",
                "name": "Valid Plugin",
                "version": "0.2.0",
                "category": "social",
                "runtime": "native",
                "entry": {
                    "windows": "bin/uploader.bin",
                    "unix": "bin/uploader.bin"
                }
            }"#,
        );

        // Plugin C duplicate ID in another dir -> ignored with warning
        let plugin_c_dup = plugins_dir.join("plugin-c-dup");
        fs::create_dir_all(&plugin_c_dup).unwrap();
        fs::write(plugin_c_dup.join("dup.bin"), b"dup").unwrap();
        write_manifest(
            &plugin_c_dup,
            r#"{
                "api_version": 1,
                "id": "plugin-c",
                "name": "Duplicate Plugin",
                "version": "0.2.0",
                "runtime": "native",
                "entry": {
                    "windows": "dup.bin",
                    "unix": "dup.bin"
                }
            }"#,
        );

        let discovered = discover_plugins(&plugins_dir);
        assert_eq!(discovered.plugins.len(), 1);
        assert_eq!(discovered.plugins[0].manifest.id, "plugin-c");
        assert_eq!(discovered.plugins[0].manifest.category, PluginCategory::Social);
        assert!(discovered.plugins[0].manifest.capabilities.supports_progress);
        assert!(discovered.plugins[0].manifest.capabilities.supports_cancel);
        assert_eq!(
            discovered.plugins[0].entry_path,
            fs::canonicalize(&valid_entry).unwrap()
        );
        // Should have collected warnings for A, B, D, E, and C-dup
        assert_eq!(discovered.warnings.len(), 5, "warnings: {:?}", discovered.warnings);

        // Direct validate_entry_path checks for cross-platform traversal variants
        assert!(validate_entry_path(&plugin_c, "").is_err());
        assert!(validate_entry_path(&plugin_c, "../outside.bin").is_err());
        assert!(validate_entry_path(&plugin_c, r"..\..\outside.bin").is_err());
        assert!(validate_entry_path(&plugin_c, "/etc/passwd").is_err());
        assert!(validate_entry_path(&plugin_c, r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_entry_path(&plugin_c, "bin").is_err()); // directory, not file

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let escape_link = plugin_c.join("escape-link");
            symlink(&outside_file, &escape_link).unwrap();
            assert!(
                validate_entry_path(&plugin_c, "escape-link").is_err(),
                "symlink pointing outside plugin_dir must be rejected"
            );
        }
    }

    #[test]
    fn ephemeral_secret_dir_never_writes_under_plugins_and_sweeps_stale_temp_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("system-temp");
        let plugins_dir = tmp.path().join("portable-usb").join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        // Simulate stale session leftover from an earlier crash
        let stale_dir = temp_root.join("PUBGAutoRec-session-old-crash").join("pan115");
        fs::create_dir_all(&stale_dir).unwrap();
        fs::write(stale_dir.join("credential.json"), b"{\"cookie\":\"old\"}").unwrap();

        // Simulate unrelated temp folder that MUST NOT be touched
        let unrelated_dir = temp_root.join("other-app-session");
        fs::create_dir_all(&unrelated_dir).unwrap();
        fs::write(unrelated_dir.join("keep.txt"), b"keep").unwrap();

        // Simulate persisted plugin non-secret settings + persisted secrets under U-disk plugins dir
        let webdav_data = plugins_dir.join("webdav").join("data");
        let webdav_secrets = webdav_data.join("secrets");
        fs::create_dir_all(&webdav_secrets).unwrap();
        let settings_path = webdav_data.join("settings.json");
        fs::write(&settings_path, b"{\"base_url\":\"https://dav.example.com\"}").unwrap();
        fs::write(webdav_secrets.join("credential.json"), b"{\"password\":\"secret\"}").unwrap();

        let mgr = SecretDirManager::new(temp_root.clone(), plugins_dir.clone());
        assert!(mgr.session_dir().starts_with(&temp_root));
        assert!(mgr.session_name().starts_with(SESSION_DIR_PREFIX));

        // Create active ephemeral secret dir for pan115
        let pan115_secret = mgr.secret_dir_for("pan115", true).unwrap();
        assert!(
            pan115_secret.starts_with(&temp_root),
            "ephemeral secret dir must reside under temp_root"
        );
        assert!(
            !pan115_secret.starts_with(&plugins_dir),
            "ephemeral secret dir must NEVER reside under plugins_dir"
        );
        fs::write(pan115_secret.join("credential.json"), b"{\"uid\":\"active\"}").unwrap();

        // Startup sweep with ephemeral_enabled=true and excluding current session
        SecretDirManager::sweep_stale_sessions(
            &temp_root,
            &plugins_dir,
            true,
            Some(mgr.session_name()),
        );

        assert!(
            !temp_root.join("PUBGAutoRec-session-old-crash").exists(),
            "stale crash session dir must be deleted"
        );
        assert!(
            unrelated_dir.join("keep.txt").is_file(),
            "unrelated temp directory must remain untouched"
        );
        assert!(
            pan115_secret.join("credential.json").is_file(),
            "current active session dir must not be deleted by sweep"
        );
        assert!(
            !webdav_secrets.exists(),
            "persisted secrets dir must be wiped when ephemeral mode is enabled"
        );
        assert_eq!(
            fs::read_to_string(&settings_path).unwrap(),
            "{\"base_url\":\"https://dav.example.com\"}",
            "non-secret settings.json MUST be preserved"
        );

        // Cleanup on exit deletes active session dir synchronously and is idempotent
        mgr.cleanup_ephemeral_session().unwrap();
        assert!(!mgr.session_dir().exists());
        mgr.cleanup_ephemeral_session().unwrap();
        assert!(settings_path.is_file());
    }

    #[test]
    fn persistent_secret_dir_and_non_ephemeral_sweep_preserve_persisted_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let mgr = SecretDirManager::new(temp_root.clone(), plugins_dir.clone());
        let secret_dir = mgr.secret_dir_for("webdav", false).unwrap();
        assert_eq!(secret_dir, plugins_dir.join("webdav").join("data").join("secrets"));
        assert_eq!(mgr.data_dir_for("webdav"), plugins_dir.join("webdav").join("data"));
        fs::write(secret_dir.join("credential.json"), b"{\"password\":\"pw\"}").unwrap();

        // Invalid plugin id rejected
        assert!(mgr.secret_dir_for("../evil", true).is_err());
        assert!(mgr.secret_dir_for("../evil", false).is_err());

        // Stale temp session is still removed, while persisted secrets stay intact when ephemeral_enabled=false
        let stale = temp_root.join("PUBGAutoRec-session-stale");
        fs::create_dir_all(&stale).unwrap();
        SecretDirManager::sweep_stale_sessions(&temp_root, &plugins_dir, false, None);
        assert!(!stale.exists());
        assert!(secret_dir.join("credential.json").is_file());
    }

    #[test]
    fn renders_upload_field_templates_with_and_without_match_meta() {
        let full_meta = ExportMetaRecord {
            file_name: "clip.mp4".to_string(),
            map_name: Some("Erangel".to_string()),
            kills: Some(4),
            rank: Some(3),
            label: "Erangel".to_string(),
            created_at_ms: 1_766_928_000_000, // 2025-12-28T13:20:00Z
        };

        assert_eq!(
            render_template(
                "{{map}} {{kills}}杀 #{{rank}} - {{filename}}",
                Some(&full_meta),
                "clip.mp4"
            ),
            "Erangel 4杀 #3 - clip.mp4"
        );
        assert_eq!(
            render_template(
                "PUBG {{map}} {{kills}}杀下饭/高光实录",
                Some(&full_meta),
                "clip.mp4"
            ),
            "PUBG Erangel 4杀下饭/高光实录"
        );

        let dated_title = render_template("{{date}} | {{title}}", Some(&full_meta), "clip.mp4");
        assert!(!dated_title.contains("{{"), "got {dated_title}");
        assert!(dated_title.contains("Erangel 4杀 #3"), "got {dated_title}");

        // Partial meta (no kills/rank) degrades without dangling 杀 or #
        let partial_meta = ExportMetaRecord {
            file_name: "clip.mp4".to_string(),
            map_name: Some("Miramar".to_string()),
            kills: None,
            rank: None,
            label: "Miramar".to_string(),
            created_at_ms: 0,
        };
        assert_eq!(
            render_template(
                "{{map}} {{kills}}杀 #{{rank}} - {{filename}}",
                Some(&partial_meta),
                "clip.mp4"
            ),
            "Miramar - clip.mp4"
        );

        // meta = None degrades cleanly with zero raw {{...}} braces
        let fallback_full = render_template(
            "{{map}} {{kills}}杀 #{{rank}} - {{filename}}",
            None,
            "/exports/clip.mp4",
        );
        assert_eq!(fallback_full, "clip.mp4");
        assert!(!fallback_full.contains("{{") && !fallback_full.contains("}}"));

        let fallback_bili =
            render_template("PUBG {{map}} {{kills}}杀下饭/高光实录", None, "clip.mp4");
        assert_eq!(fallback_bili, "PUBG 下饭/高光实录");
        assert!(!fallback_bili.contains("{{"));

        let fallback_desc = render_template(
            "PUBGAutoRec 本地录制导出 - {{map}} {{kills}}杀",
            None,
            "clip.mp4",
        );
        assert_eq!(fallback_desc, "PUBGAutoRec 本地录制导出");

        assert_eq!(render_template("{{map}}", None, "highlight_01.mp4"), "highlight_01");
        assert_eq!(render_template("{{title}}", None, "highlight_01.mp4"), "highlight_01");
        assert_eq!(
            render_template("{{unknown_var}} {{filename}}", None, "clip.mp4"),
            "clip.mp4"
        );
    }

    #[test]
    fn run_action_future_is_send() {
        fn assert_send<T: Send>(_: &T) {}

        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(SecretDirManager::new(
            tmp.path().join("temp"),
            tmp.path().join("plugins"),
        ));
        let host = PluginHost::new(secrets, None);
        let plugin = DiscoveredPlugin {
            manifest: PluginManifest {
                api_version: PROTOCOL_API_VERSION,
                id: "dummy".to_string(),
                name: "Dummy".to_string(),
                version: "0.2.0".to_string(),
                category: PluginCategory::CloudDrive,
                description: String::new(),
                runtime: PluginRuntime::Native,
                entry: PluginEntry {
                    windows: Some("dummy.exe".to_string()),
                    unix: Some("dummy".to_string()),
                },
                args: Vec::new(),
                auth: PluginAuthSchema::default(),
                upload_fields: Vec::new(),
                capabilities: PluginCapabilities::default(),
            },
            dir: tmp.path().to_path_buf(),
            entry_path: tmp.path().join("dummy"),
        };

        let fut = host.run_action(
            &plugin,
            PluginRequest::AuthStatus,
            true,
            None,
            CancellationToken::new(),
            |_evt| {},
        );
        assert_send(&fut);
    }

    #[tokio::test]
    async fn subprocess_runner_handles_progress_garbage_stdout_cancel_and_serialization() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        let fake_ffmpeg = tmp.path().join("ffmpeg-bin");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        fs::write(&fake_ffmpeg, b"").unwrap();

        let secrets = Arc::new(SecretDirManager::new(temp_root.clone(), plugins_dir.clone()));
        let host = Arc::new(PluginHost::new(secrets.clone(), Some(fake_ffmpeg.clone())));

        // (a) Noise stdout (non-JSON + non-UTF-8 bytes) + stderr + env verification + Progress + Done
        let noisy_script = r#"import json, os, sys

line = sys.stdin.readline()
req = json.loads(line)
assert os.environ.get("PUBGAUTOREC_API_VERSION") == "1"
assert os.environ.get("PUBGAUTOREC_PLUGIN_DATA_DIR")
assert os.environ.get("PUBGAUTOREC_PLUGIN_SECRET_DIR")
assert os.environ.get("PUBGAUTOREC_FFMPEG_BIN")

sys.stderr.write("diagnostic stderr line\n")
sys.stderr.flush()

# Stray non-JSON line and invalid UTF-8 bytes must be ignored without crashing host
sys.stdout.write("stray debug log line not json\n")
sys.stdout.flush()
sys.stdout.buffer.write(b"\xff\xfe bad utf8 noise\n")
sys.stdout.buffer.flush()

print(json.dumps({
    "type": "progress",
    "percent": 25.0,
    "uploaded_bytes": 250,
    "total_bytes": 1000,
    "speed_bps": 500,
    "stage": "uploading",
    "message": "part 1/4"
}), flush=True)

print(json.dumps({
    "type": "progress",
    "percent": 100.0,
    "uploaded_bytes": 1000,
    "total_bytes": 1000,
    "speed_bps": 1000,
    "stage": "finalizing",
    "message": "done"
}), flush=True)

print(json.dumps({
    "type": "done",
    "url": "https://example.com/" + os.path.basename(req["file_path"]),
    "message": "secret_dir=" + os.environ["PUBGAUTOREC_PLUGIN_SECRET_DIR"]
}), flush=True)
"#;
        let noisy_plugin = write_python_plugin(&plugins_dir, "noisy-ok", noisy_script, true);
        let events = Arc::new(StdMutex::new(Vec::<PluginEvent>::new()));
        let events_cb = events.clone();

        let res = host
            .run_action(
                &noisy_plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_secs(5)),
                CancellationToken::new(),
                move |evt| {
                    events_cb.lock().unwrap().push(evt);
                },
            )
            .await
            .unwrap();

        match res {
            PluginEvent::Done { url, message } => {
                assert_eq!(url.as_deref(), Some("https://example.com/clip.mp4"));
                let msg = message.unwrap_or_default();
                let secret_path = msg.strip_prefix("secret_dir=").unwrap_or("");
                assert!(
                    Path::new(secret_path).starts_with(&temp_root),
                    "ephemeral secret dir must be under temp_root, got: {secret_path}"
                );
                assert!(
                    !Path::new(secret_path).starts_with(&plugins_dir),
                    "ephemeral secret dir must NOT be under plugins_dir"
                );
            }
            other => panic!("expected Done event, got {other:?}"),
        }
        {
            let recorded = events.lock().unwrap();
            assert_eq!(recorded.len(), 3);
            assert!(matches!(recorded[0], PluginEvent::Progress { percent, .. } if (percent - 25.0).abs() < 0.01));
            assert!(matches!(recorded[1], PluginEvent::Progress { percent, .. } if (percent - 100.0).abs() < 0.01));
            assert!(matches!(recorded[2], PluginEvent::Done { .. }));
        }

        // (b) Graceful cancel via {"action":"cancel"}\n on open stdin
        let cancel_script = r#"import json, os, sys

_ = sys.stdin.readline()
print(json.dumps({
    "type": "progress",
    "percent": 10.0,
    "uploaded_bytes": 100,
    "total_bytes": 1000,
    "stage": "uploading"
}), flush=True)

next_line = sys.stdin.readline()
if next_line and json.loads(next_line).get("action") == "cancel":
    marker = os.path.join(os.environ["PUBGAUTOREC_PLUGIN_DATA_DIR"], "cancel_received.txt")
    with open(marker, "w", encoding="utf-8") as f:
        f.write("graceful")
    sys.exit(0)
"#;
        let cancel_plugin = write_python_plugin(&plugins_dir, "graceful-cancel", cancel_script, true);
        let cancel_token = CancellationToken::new();
        let trigger_token = cancel_token.clone();
        let cancel_triggered_at = Arc::new(StdMutex::new(None::<Instant>));
        let cancel_triggered_cb = cancel_triggered_at.clone();

        let cancel_res = host
            .run_action(
                &cancel_plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_secs(10)),
                cancel_token,
                move |evt| {
                    if matches!(evt, PluginEvent::Progress { .. }) {
                        let mut ts = cancel_triggered_cb.lock().unwrap();
                        if ts.is_none() {
                            *ts = Some(Instant::now());
                        }
                        trigger_token.cancel();
                    }
                },
            )
            .await;

        assert!(matches!(cancel_res, Err(AppError::Cancelled)), "got {cancel_res:?}");
        let cancel_elapsed = cancel_triggered_at
            .lock()
            .unwrap()
            .expect("progress event should have triggered cancel")
            .elapsed();
        assert!(
            cancel_elapsed < Duration::from_millis(1800),
            "graceful cancel should exit well before 2s kill grace, took {cancel_elapsed:?}"
        );
        let marker_path = secrets.data_dir_for("graceful-cancel").join("cancel_received.txt");
        assert_eq!(
            fs::read_to_string(&marker_path).unwrap(),
            "graceful",
            "plugin must have received cancel JSON line on kept-open stdin"
        );

        // (c) Force kill after 2s grace when plugin ignores cancel
        let stubborn_script = r#"import json, sys, time

_ = sys.stdin.readline()
print(json.dumps({
    "type": "progress",
    "percent": 5.0,
    "uploaded_bytes": 50,
    "total_bytes": 1000,
    "stage": "uploading"
}), flush=True)
time.sleep(30)
"#;
        let stubborn_plugin =
            write_python_plugin(&plugins_dir, "stubborn-cancel", stubborn_script, true);
        let stubborn_token = CancellationToken::new();
        let trigger_stubborn = stubborn_token.clone();

        let stubborn_start = Instant::now();
        let stubborn_res = host
            .run_action(
                &stubborn_plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_secs(30)),
                stubborn_token,
                move |evt| {
                    if matches!(evt, PluginEvent::Progress { .. }) {
                        trigger_stubborn.cancel();
                    }
                },
            )
            .await;
        assert!(
            matches!(stubborn_res, Err(AppError::Cancelled)),
            "got {stubborn_res:?}"
        );
        assert!(
            stubborn_start.elapsed() >= Duration::from_millis(1800)
                && stubborn_start.elapsed() < Duration::from_secs(6),
            "expected ~2s grace followed by force kill, elapsed: {:?}",
            stubborn_start.elapsed()
        );

        // (d) Same-plugin serialization & cross-plugin concurrency
        let timing_script = r#"import json, os, sys, time

req = json.loads(sys.stdin.readline())
tag = req.get("auth_fields", {}).get("tag", "x")
sleep_ms = int(req.get("auth_fields", {}).get("sleep_ms", 250))
out_path = req["auth_fields"]["out_path"]

t0 = time.time_ns()
time.sleep(sleep_ms / 1000.0)
t1 = time.time_ns()
with open(out_path, "w", encoding="utf-8") as f:
    json.dump({"tag": tag, "start": t0, "end": t1}, f)

print(json.dumps({
    "type": "auth_result",
    "logged_in": True,
    "account_name": tag
}), flush=True)
"#;
        let plugin_a = write_python_plugin(&plugins_dir, "serial-a", timing_script, false);
        let plugin_b = write_python_plugin(&plugins_dir, "serial-b", timing_script, false);

        // Same plugin: two concurrent invocations must execute strictly sequentially without overlap.
        let out_a1 = tmp.path().join("a1.json");
        let out_a2 = tmp.path().join("a2.json");
        let req_a1 = PluginRequest::AuthLogin {
            auth_fields: serde_json::json!({
                "tag": "a1",
                "sleep_ms": 220,
                "out_path": out_a1.to_string_lossy()
            }),
        };
        let req_a2 = PluginRequest::AuthLogin {
            auth_fields: serde_json::json!({
                "tag": "a2",
                "sleep_ms": 220,
                "out_path": out_a2.to_string_lossy()
            }),
        };
        let (r1, r2) = tokio::join!(
            host.run_action(&plugin_a, req_a1, true, Some(Duration::from_secs(10)), CancellationToken::new(), |_| {}),
            host.run_action(&plugin_a, req_a2, true, Some(Duration::from_secs(10)), CancellationToken::new(), |_| {}),
        );
        r1.unwrap();
        r2.unwrap();

        let t_a1: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&out_a1).unwrap()).unwrap();
        let t_a2: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&out_a2).unwrap()).unwrap();
        let a1_start = t_a1["start"].as_u64().unwrap();
        let a1_end = t_a1["end"].as_u64().unwrap();
        let a2_start = t_a2["start"].as_u64().unwrap();
        let a2_end = t_a2["end"].as_u64().unwrap();
        assert!(
            a1_end <= a2_start || a2_end <= a1_start,
            "same-plugin actions overlapped: a1=[{a1_start}, {a1_end}], a2=[{a2_start}, {a2_end}]"
        );

        // Cross-plugin: plugin_a and plugin_b must overlap and run concurrently.
        let out_ca = tmp.path().join("ca.json");
        let out_cb = tmp.path().join("cb.json");
        let req_ca = PluginRequest::AuthLogin {
            auth_fields: serde_json::json!({
                "tag": "ca",
                "sleep_ms": 400,
                "out_path": out_ca.to_string_lossy()
            }),
        };
        let req_cb = PluginRequest::AuthLogin {
            auth_fields: serde_json::json!({
                "tag": "cb",
                "sleep_ms": 400,
                "out_path": out_cb.to_string_lossy()
            }),
        };
        let conc_start = Instant::now();
        let (rc1, rc2) = tokio::join!(
            host.run_action(&plugin_a, req_ca, true, Some(Duration::from_secs(10)), CancellationToken::new(), |_| {}),
            host.run_action(&plugin_b, req_cb, true, Some(Duration::from_secs(10)), CancellationToken::new(), |_| {}),
        );
        rc1.unwrap();
        rc2.unwrap();

        let t_ca: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&out_ca).unwrap()).unwrap();
        let t_cb: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&out_cb).unwrap()).unwrap();
        let ca_start = t_ca["start"].as_u64().unwrap();
        let ca_end = t_ca["end"].as_u64().unwrap();
        let cb_start = t_cb["start"].as_u64().unwrap();
        let cb_end = t_cb["end"].as_u64().unwrap();
        assert!(
            ca_start < cb_end && cb_start < ca_end,
            "expected cross-plugin runs to overlap (elapsed {:?}): ca=[{ca_start}, {ca_end}], cb=[{cb_start}, {cb_end}]",
            conc_start.elapsed()
        );
    }

    #[tokio::test]
    async fn subprocess_runner_handles_error_crash_auth_timeout_and_upload_idle_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir.clone()));
        let host = PluginHost::new(secrets, None);

        // 1. Plugin emits structured PluginEvent::Error
        let err_script = r#"import json, sys
_ = sys.stdin.readline()
print(json.dumps({"type": "error", "code": "rate_limited", "message": "请求过于频繁"}), flush=True)
"#;
        let err_plugin = write_python_plugin(&plugins_dir, "err-plugin", err_script, true);
        let saw_error_event = Arc::new(AtomicUsize::new(0));
        let cb_counter = saw_error_event.clone();
        let err_res = host
            .run_action(
                &err_plugin,
                PluginRequest::AuthStatus,
                true,
                None,
                CancellationToken::new(),
                move |evt| {
                    if matches!(evt, PluginEvent::Error { .. }) {
                        cb_counter.fetch_add(1, Ordering::SeqCst);
                    }
                },
            )
            .await;
        match err_res {
            Err(AppError::Plugin(msg)) => {
                assert!(msg.contains("rate_limited"), "got {msg}");
                assert!(msg.contains("请求过于频繁"), "got {msg}");
            }
            other => panic!("expected AppError::Plugin, got {other:?}"),
        }
        assert_eq!(saw_error_event.load(Ordering::SeqCst), 1);

        // 2. Plugin crashes with exit code 1 and stderr without terminal event
        let crash_script = r#"import sys
_ = sys.stdin.readline()
sys.stderr.write("fatal boom error\n")
sys.stderr.flush()
sys.exit(2)
"#;
        let crash_plugin = write_python_plugin(&plugins_dir, "crash-plugin", crash_script, true);
        let crash_res = host
            .run_action(
                &crash_plugin,
                PluginRequest::AuthStatus,
                true,
                None,
                CancellationToken::new(),
                |_| {},
            )
            .await;
        match crash_res {
            Err(AppError::Plugin(msg)) => {
                assert!(msg.contains("fatal boom error"), "got {msg}");
                assert!(msg.contains("2"), "got {msg}");
            }
            other => panic!("expected AppError::Plugin on crash, got {other:?}"),
        }

        // 3. Auth timeout enforced as total deadline
        let hang_script = r#"import sys, time
_ = sys.stdin.readline()
time.sleep(10)
"#;
        let hang_plugin = write_python_plugin(&plugins_dir, "hang-plugin", hang_script, true);
        let hang_res = host
            .run_action(
                &hang_plugin,
                PluginRequest::AuthStatus,
                true,
                Some(Duration::from_millis(200)),
                CancellationToken::new(),
                |_| {},
            )
            .await;
        match hang_res {
            Err(AppError::Plugin(msg)) => assert!(msg.contains("超时"), "got {msg}"),
            other => panic!("expected timeout AppError::Plugin, got {other:?}"),
        }

        // 4. Upload timeout acts as idle timeout (succeeds when progress keeps arriving past the idle window)
        let steady_upload_script = r#"import json, sys, time
_ = sys.stdin.readline()
print(json.dumps({
    "type": "progress",
    "percent": 0.0,
    "uploaded_bytes": 0,
    "total_bytes": 1000,
    "stage": "uploading"
}), flush=True)
for pct in (25.0, 50.0, 75.0, 100.0):
    time.sleep(0.22)
    print(json.dumps({
        "type": "progress",
        "percent": pct,
        "uploaded_bytes": int(pct * 10),
        "total_bytes": 1000,
        "stage": "uploading"
    }), flush=True)
print(json.dumps({"type": "done", "url": "https://example.com/steady"}), flush=True)
"#;
        let steady_plugin =
            write_python_plugin(&plugins_dir, "steady-upload", steady_upload_script, true);
        let steady_start = Instant::now();
        let steady_res = host
            .run_action(
                &steady_plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_millis(700)), // total runtime ~880ms+ > 700ms, each idle gap ~220ms << 700ms
                CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();
        assert!(
            steady_start.elapsed() >= Duration::from_millis(800),
            "total upload runtime should exceed idle window"
        );
        assert!(matches!(
            steady_res,
            PluginEvent::Done { url: Some(ref u), .. } if u == "https://example.com/steady"
        ));

        // 5. Upload that stalls silently after initial progress triggers idle timeout
        let stalled_upload_script = r#"import json, sys, time
_ = sys.stdin.readline()
print(json.dumps({
    "type": "progress",
    "percent": 10.0,
    "uploaded_bytes": 100,
    "total_bytes": 1000,
    "stage": "uploading"
}), flush=True)
time.sleep(10)
"#;
        let stalled_plugin =
            write_python_plugin(&plugins_dir, "stalled-upload", stalled_upload_script, true);
        let stalled_res = host
            .run_action(
                &stalled_plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_millis(350)),
                CancellationToken::new(),
                |_| {},
            )
            .await;
        match stalled_res {
            Err(AppError::Plugin(msg)) => assert!(msg.contains("超时"), "got {msg}"),
            other => panic!("expected idle timeout AppError::Plugin, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_runtime_executes_binary_directly_with_args_and_cwd() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        let plugin_dir = plugins_dir.join("native-echo");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugin_dir).unwrap();

        let bin_path = plugin_dir.join("native-echo");
        fs::write(
            &bin_path,
            "#!/bin/sh\nread _line\ncwd=$(pwd)\nprintf '{\"type\":\"auth_result\",\"logged_in\":true,\"account_name\":\"%s\",\"message\":\"%s\"}\\n' \"$1\" \"$cwd\"\n",
        )
        .unwrap();
        fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755)).unwrap();

        write_manifest(
            &plugin_dir,
            r#"{
                "api_version": 1,
                "id": "native-echo",
                "name": "Native Echo",
                "version": "0.2.0",
                "runtime": "native",
                "entry": {
                    "windows": "native-echo.exe",
                    "unix": "native-echo"
                },
                "args": ["--demo-flag"]
            }"#,
        );

        let discovered = discover_plugins(&plugins_dir);
        assert!(discovered.warnings.is_empty(), "warnings: {:?}", discovered.warnings);
        assert_eq!(discovered.plugins.len(), 1);

        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = PluginHost::new(secrets, None);
        let res = host
            .run_action(
                &discovered.plugins[0],
                PluginRequest::AuthStatus,
                false,
                None,
                CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();

        match res {
            PluginEvent::AuthResult {
                logged_in,
                account_name,
                message,
            } => {
                assert!(logged_in);
                assert_eq!(account_name.as_deref(), Some("--demo-flag"));
                let reported_cwd = PathBuf::from(message.unwrap_or_default());
                assert_eq!(
                    fs::canonicalize(reported_cwd).unwrap(),
                    fs::canonicalize(&plugin_dir).unwrap()
                );
            }
            other => panic!("expected AuthResult, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn auth_action_times_out_while_waiting_on_per_plugin_mutex() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let busy_script = r#"import json, sys, time
req = json.loads(sys.stdin.readline())
if req.get("action") == "upload":
    print(json.dumps({
        "type": "progress",
        "percent": 1.0,
        "uploaded_bytes": 10,
        "total_bytes": 1000,
        "stage": "uploading"
    }), flush=True)
    next_line = sys.stdin.readline()
    sys.exit(0)
print(json.dumps({"type": "auth_result", "logged_in": True}), flush=True)
"#;
        let plugin = write_python_plugin(&plugins_dir, "busy-lock", busy_script, true);
        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = Arc::new(PluginHost::new(secrets, None));

        let started_notify = Arc::new(tokio::sync::Notify::new());
        let notify_cb = started_notify.clone();
        let upload_cancel = CancellationToken::new();
        let upload_host = host.clone();
        let upload_plugin = plugin.clone();
        let upload_token = upload_cancel.clone();

        let upload_task = tokio::spawn(async move {
            upload_host
                .run_action(
                    &upload_plugin,
                    PluginRequest::Upload {
                        file_path: "/exports/clip.mp4".to_string(),
                        file_size: 1000,
                        match_meta: None,
                        fields: serde_json::json!({}),
                    },
                    true,
                    Some(Duration::from_secs(30)),
                    upload_token,
                    move |evt| {
                        if matches!(evt, PluginEvent::Progress { .. }) {
                            notify_cb.notify_one();
                        }
                    },
                )
                .await
        });

        // Wait until the upload subprocess is running and holding the per-plugin lock.
        tokio::time::timeout(Duration::from_secs(5), started_notify.notified())
            .await
            .expect("upload should start and emit progress");

        let auth_start = Instant::now();
        let auth_res = host
            .run_action(
                &plugin,
                PluginRequest::AuthStatus,
                true,
                Some(Duration::from_millis(250)),
                CancellationToken::new(),
                |_| {},
            )
            .await;

        match auth_res {
            Err(AppError::Plugin(msg)) => {
                assert!(msg.contains("超时"), "expected timeout error, got: {msg}");
            }
            other => panic!("expected timeout AppError::Plugin while lock is held, got {other:?}"),
        }
        assert!(
            auth_start.elapsed() < Duration::from_secs(2),
            "auth_status should time out promptly while blocked on per-plugin lock, took {:?}",
            auth_start.elapsed()
        );

        upload_cancel.cancel();
        let upload_res = upload_task.await.unwrap();
        assert!(matches!(upload_res, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn terminate_all_active_synchronously_stops_running_plugins() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let sleep_script = r#"import json, os, sys, time
_ = sys.stdin.readline()
secret_dir = os.environ["PUBGAUTOREC_PLUGIN_SECRET_DIR"]
with open(os.path.join(secret_dir, "session.tmp"), "w", encoding="utf-8") as f:
    f.write("active")
print(json.dumps({
    "type": "qr",
    "qr_content": "https://example.com/qr",
    "hint": "scan"
}), flush=True)
time.sleep(30)
"#;
        let plugin = write_python_plugin(&plugins_dir, "qr-hang", sleep_script, false);
        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = Arc::new(PluginHost::new(secrets.clone(), None));

        let qr_notify = Arc::new(tokio::sync::Notify::new());
        let qr_cb = qr_notify.clone();
        let runner_host = host.clone();
        let runner_plugin = plugin.clone();

        let task = tokio::spawn(async move {
            runner_host
                .run_action(
                    &runner_plugin,
                    PluginRequest::AuthLogin {
                        auth_fields: serde_json::json!({}),
                    },
                    true,
                    Some(Duration::from_secs(30)),
                    CancellationToken::new(),
                    move |evt| {
                        if matches!(evt, PluginEvent::Qr { .. }) {
                            qr_cb.notify_one();
                        }
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(5), qr_notify.notified())
            .await
            .expect("plugin should emit QR event");
        assert_eq!(host.active_process_count(), 1);

        let term_start = Instant::now();
        let terminated = host.terminate_all_active();
        assert_eq!(terminated, 1);
        assert_eq!(host.active_process_count(), 0);
        // Second call is idempotent
        assert_eq!(host.terminate_all_active(), 0);

        let task_res = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("terminated plugin task must finish promptly without waiting for 2s grace")
            .unwrap();
        assert!(
            matches!(task_res, Err(AppError::Cancelled)),
            "expected AppError::Cancelled after terminate_all_active, got {task_res:?}"
        );
        assert!(
            term_start.elapsed() < Duration::from_millis(1500),
            "terminate_all_active should stop child well below 2s grace, took {:?}",
            term_start.elapsed()
        );

        // Synchronous ephemeral session cleanup immediately after termination must succeed cleanly.
        secrets.cleanup_ephemeral_session().unwrap();
        assert!(!secrets.session_dir().exists());
    }

    #[tokio::test]
    async fn late_cancel_after_terminal_event_preserves_completed_result() {
        let tmp = tempfile::tempdir().unwrap();
        let temp_root = tmp.path().join("temp");
        let plugins_dir = tmp.path().join("plugins");
        fs::create_dir_all(&temp_root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();

        let slow_exit_script = r#"import json, sys, time
_ = sys.stdin.readline()
print(json.dumps({
    "type": "done",
    "url": "https://example.com/completed-before-cancel",
    "message": "uploaded"
}), flush=True)
time.sleep(0.15)
"#;
        let plugin = write_python_plugin(&plugins_dir, "late-cancel", slow_exit_script, true);
        let secrets = Arc::new(SecretDirManager::new(temp_root, plugins_dir));
        let host = PluginHost::new(secrets, None);

        let cancel_token = CancellationToken::new();
        let trigger_late_cancel = cancel_token.clone();

        let res = host
            .run_action(
                &plugin,
                PluginRequest::Upload {
                    file_path: "/exports/clip.mp4".to_string(),
                    file_size: 1000,
                    match_meta: None,
                    fields: serde_json::json!({}),
                },
                true,
                Some(Duration::from_secs(5)),
                cancel_token,
                move |evt| {
                    if matches!(evt, PluginEvent::Done { .. }) {
                        trigger_late_cancel.cancel();
                    }
                },
            )
            .await
            .expect("terminal Done event already delivered must not be overwritten by late cancel");

        assert!(matches!(
            res,
            PluginEvent::Done { url: Some(ref u), .. } if u == "https://example.com/completed-before-cancel"
        ));
    }
}
