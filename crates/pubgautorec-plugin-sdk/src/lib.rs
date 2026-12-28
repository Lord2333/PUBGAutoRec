use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// Open Plugin Protocol version implemented by this SDK.
pub const PROTOCOL_API_VERSION: u32 = 1;

pub const ENV_API_VERSION: &str = "PUBGAUTOREC_API_VERSION";
pub const ENV_PLUGIN_DATA_DIR: &str = "PUBGAUTOREC_PLUGIN_DATA_DIR";
pub const ENV_PLUGIN_SECRET_DIR: &str = "PUBGAUTOREC_PLUGIN_SECRET_DIR";
pub const ENV_FFMPEG_BIN: &str = "PUBGAUTOREC_FFMPEG_BIN";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchMetaPayload {
    #[serde(default)]
    pub map_name: Option<String>,
    #[serde(default)]
    pub kills: Option<u32>,
    #[serde(default)]
    pub rank: Option<u32>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PluginRequest {
    AuthStatus,
    AuthLogin {
        #[serde(default)]
        auth_fields: serde_json::Value,
    },
    AuthLogout,
    Upload {
        file_path: String,
        file_size: u64,
        #[serde(default)]
        match_meta: Option<MatchMetaPayload>,
        #[serde(default)]
        fields: serde_json::Value,
    },
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginEvent {
    Qr {
        qr_content: String,
        #[serde(default)]
        hint: Option<String>,
        #[serde(default)]
        expires_in_sec: Option<u32>,
    },
    QrStatus {
        status: String,
        #[serde(default)]
        message: Option<String>,
    },
    AuthResult {
        logged_in: bool,
        #[serde(default)]
        account_name: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    Progress {
        percent: f32,
        uploaded_bytes: u64,
        total_bytes: u64,
        #[serde(default)]
        speed_bps: u64,
        #[serde(default)]
        stage: String,
        #[serde(default)]
        message: Option<String>,
    },
    Done {
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginEnv {
    pub data_dir: PathBuf,
    pub secret_dir: PathBuf,
    pub ffmpeg_bin: Option<PathBuf>,
}

fn load_plugin_env_from<F>(get_var: F) -> Result<PluginEnv, String>
where
    F: Fn(&str) -> Option<OsString>,
{
    let data_dir = get_var(ENV_PLUGIN_DATA_DIR)
        .filter(|v| !v.is_empty() && v.to_str().is_none_or(|s| !s.trim().is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| format!("Missing required environment variable: {ENV_PLUGIN_DATA_DIR}"))?;

    let secret_dir = get_var(ENV_PLUGIN_SECRET_DIR)
        .filter(|v| !v.is_empty() && v.to_str().is_none_or(|s| !s.trim().is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| format!("Missing required environment variable: {ENV_PLUGIN_SECRET_DIR}"))?;

    let ffmpeg_bin = get_var(ENV_FFMPEG_BIN)
        .filter(|v| !v.is_empty() && v.to_str().is_none_or(|s| !s.trim().is_empty()))
        .map(PathBuf::from);

    Ok(PluginEnv {
        data_dir,
        secret_dir,
        ffmpeg_bin,
    })
}

/// Loads host-injected plugin runtime directories and optional FFmpeg binary path.
///
/// Requires `PUBGAUTOREC_PLUGIN_DATA_DIR` and `PUBGAUTOREC_PLUGIN_SECRET_DIR` to be set and non-empty.
pub fn load_plugin_env() -> Result<PluginEnv, String> {
    load_plugin_env_from(|key| std::env::var_os(key))
}

/// Atomically writes `value` as formatted JSON to `path`, creating parent directories as needed.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create parent directory {}: {e}",
                    parent.display()
                )
            })?;
        }
    }

    let file_name = path
        .file_name()
        .ok_or_else(|| format!("Target path has no file name: {}", path.display()))?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".tmp");
    let tmp_path = path.with_file_name(tmp_name);

    let payload = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("Failed to serialize JSON for {}: {e}", path.display()))?;

    let write_res = (|| -> io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to write temporary JSON file {}: {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to atomically replace {}: {err}",
            path.display()
        ));
    }

    Ok(())
}

/// Reads and deserializes a JSON file, returning `Ok(None)` if the file does not exist.
pub fn read_json_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!("Failed to read JSON file {}: {err}", path.display()));
        }
    };

    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("Failed to parse JSON file {}: {e}", path.display()))
}

/// Emits a single-line JSONL `PluginEvent` to stdout and flushes immediately.
pub fn emit_event(evt: &PluginEvent) {
    if let Ok(line) = serde_json::to_string(evt) {
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        let _ = writeln!(handle, "{line}");
        let _ = handle.flush();
    }
}

fn read_initial_request_from<R: BufRead>(mut reader: R) -> Result<PluginRequest, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read initial request from stdin: {e}"))?;
        if n == 0 {
            return Err("Unexpected EOF while reading initial plugin request".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return serde_json::from_str::<PluginRequest>(trimmed)
            .map_err(|e| format!("Invalid initial plugin request JSON: {e}"));
    }
}

/// Reads the first non-empty JSONL line from stdin and parses it as a `PluginRequest`.
///
/// Must be called before [`spawn_cancel_listener`] so subsequent lines remain buffered in the
/// shared process stdin stream for the cancel watcher.
pub fn read_initial_request() -> Result<PluginRequest, String> {
    read_initial_request_from(io::stdin().lock())
}

fn watch_cancel_stream<R: BufRead>(mut reader: R, token: &CancellationToken) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break, // Normal stdin EOF must NOT trigger cancellation
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if matches!(
                    serde_json::from_str::<PluginRequest>(trimmed),
                    Ok(PluginRequest::Cancel)
                ) {
                    token.cancel();
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// Spawns a dedicated OS thread watching remaining stdin lines for `{"action":"cancel"}`.
///
/// Call this only after [`read_initial_request`] has returned. Normal stdin EOF does not trigger
/// cancellation so hosts that close stdin after sending a single request do not abort uploads.
pub fn spawn_cancel_listener() -> CancellationToken {
    let token = CancellationToken::new();
    let cancel_token = token.clone();
    let _ = std::thread::Builder::new()
        .name("plugin-cancel-listener".to_string())
        .spawn(move || {
            watch_cancel_stream(io::stdin().lock(), &cancel_token);
        });
    token
}

/// Convenience helper that reads the initial request and then starts the cancel listener.
pub fn read_initial_request_with_cancel() -> Result<(PluginRequest, CancellationToken), String> {
    let req = read_initial_request()?;
    let cancel = spawn_cancel_listener();
    Ok((req, cancel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Cursor;

    #[test]
    fn protocol_request_and_event_jsonl_roundtrip() {
        assert_eq!(PROTOCOL_API_VERSION, 1);

        let requests = vec![
            (PluginRequest::AuthStatus, r#""action":"auth_status""#),
            (
                PluginRequest::AuthLogin {
                    auth_fields: serde_json::json!({"login_app": "alipaymini"}),
                },
                r#""action":"auth_login""#,
            ),
            (PluginRequest::AuthLogout, r#""action":"auth_logout""#),
            (
                PluginRequest::Upload {
                    file_path: r"D:\PUBGAutoRec\exports\clip.mp4".to_string(),
                    file_size: 104_857_600,
                    match_meta: Some(MatchMetaPayload {
                        map_name: Some("Erangel".to_string()),
                        kills: Some(4),
                        rank: Some(3),
                        label: Some("Erangel".to_string()),
                    }),
                    fields: serde_json::json!({"target_cid": "0", "remote_name": "clip.mp4"}),
                },
                r#""action":"upload""#,
            ),
            (PluginRequest::Cancel, r#""action":"cancel""#),
        ];

        for (req, expected_tag) in requests {
            let line = serde_json::to_string(&req).unwrap();
            assert!(!line.contains('\n'), "request JSON must be single-line: {line}");
            assert!(!line.contains('\r'), "request JSON must not contain CR: {line}");
            assert!(line.contains(expected_tag), "missing tag {expected_tag} in {line}");
            let decoded: PluginRequest = serde_json::from_str(&line).unwrap();
            assert_eq!(decoded, req);
        }

        // Minimal incoming request JSON without optional fields should deserialize via defaults
        let minimal_upload: PluginRequest =
            serde_json::from_str(r#"{"action":"upload","file_path":"a.mp4","file_size":42}"#)
                .unwrap();
        assert_eq!(
            minimal_upload,
            PluginRequest::Upload {
                file_path: "a.mp4".to_string(),
                file_size: 42,
                match_meta: None,
                fields: serde_json::Value::Null,
            }
        );

        let events = vec![
            (
                PluginEvent::Qr {
                    qr_content: "https://qrcode.example.com/abc".to_string(),
                    hint: Some("请使用 115 App 扫描二维码".to_string()),
                    expires_in_sec: Some(120),
                },
                r#""type":"qr""#,
            ),
            (
                PluginEvent::QrStatus {
                    status: "scanned".to_string(),
                    message: Some("已扫码，请在手机确认".to_string()),
                },
                r#""type":"qr_status""#,
            ),
            (
                PluginEvent::AuthResult {
                    logged_in: true,
                    account_name: Some("115用户_12345".to_string()),
                    message: Some("登录有效".to_string()),
                },
                r#""type":"auth_result""#,
            ),
            (
                PluginEvent::Progress {
                    percent: 45.5,
                    uploaded_bytes: 47_395_635,
                    total_bytes: 104_857_600,
                    speed_bps: 8_388_608,
                    stage: "uploading".to_string(),
                    message: Some("正在上传分片 5/10".to_string()),
                },
                r#""type":"progress""#,
            ),
            (
                PluginEvent::Done {
                    url: Some("https://www.bilibili.com/video/BV1xx411c7mD".to_string()),
                    message: Some("上传成功".to_string()),
                },
                r#""type":"done""#,
            ),
            (
                PluginEvent::Error {
                    code: "risk_control".to_string(),
                    message: "触发风控".to_string(),
                },
                r#""type":"error""#,
            ),
        ];

        for (evt, expected_tag) in events {
            let line = serde_json::to_string(&evt).unwrap();
            assert!(!line.contains('\n'), "event JSON must be single-line: {line}");
            assert!(!line.contains('\r'), "event JSON must not contain CR: {line}");
            assert!(line.contains(expected_tag), "missing tag {expected_tag} in {line}");
            let decoded: PluginEvent = serde_json::from_str(&line).unwrap();
            assert_eq!(decoded, evt);
        }

        // Verify read_initial_request_from & watch_cancel_stream behavior
        let req_stream = Cursor::new(b"\n  \n{\"action\":\"auth_status\"}\n");
        assert_eq!(
            read_initial_request_from(req_stream).unwrap(),
            PluginRequest::AuthStatus
        );
        assert!(read_initial_request_from(Cursor::new(b"   \n")).is_err());

        // Normal EOF must NOT trigger cancellation
        let eof_token = CancellationToken::new();
        watch_cancel_stream(Cursor::new(b""), &eof_token);
        assert!(!eof_token.is_cancelled());

        // Noise lines are ignored, explicit cancel triggers token
        let cancel_token = CancellationToken::new();
        watch_cancel_stream(
            Cursor::new(b"not-json\n{\"action\":\"auth_status\"}\n{\"action\":\"cancel\"}\n"),
            &cancel_token,
        );
        assert!(cancel_token.is_cancelled());
    }

    #[test]
    fn load_plugin_env_and_atomic_json_helpers() {
        let mut vars: HashMap<&str, OsString> = HashMap::new();
        // Missing both required vars -> Err
        assert!(load_plugin_env_from(|k| vars.get(k).cloned()).is_err());

        vars.insert(ENV_PLUGIN_DATA_DIR, OsString::from("/tmp/plugin/data"));
        // Still missing secret dir -> Err
        assert!(load_plugin_env_from(|k| vars.get(k).cloned()).is_err());

        vars.insert(ENV_PLUGIN_SECRET_DIR, OsString::from("   "));
        // Whitespace-only secret dir rejected
        assert!(load_plugin_env_from(|k| vars.get(k).cloned()).is_err());

        vars.insert(ENV_PLUGIN_SECRET_DIR, OsString::from("/tmp/session/secret"));
        let env_no_ffmpeg = load_plugin_env_from(|k| vars.get(k).cloned()).unwrap();
        assert_eq!(env_no_ffmpeg.data_dir, PathBuf::from("/tmp/plugin/data"));
        assert_eq!(
            env_no_ffmpeg.secret_dir,
            PathBuf::from("/tmp/session/secret")
        );
        assert_eq!(env_no_ffmpeg.ffmpeg_bin, None);

        vars.insert(ENV_FFMPEG_BIN, OsString::from("/usr/bin/ffmpeg"));
        let env_with_ffmpeg = load_plugin_env_from(|k| vars.get(k).cloned()).unwrap();
        assert_eq!(
            env_with_ffmpeg.ffmpeg_bin,
            Some(PathBuf::from("/usr/bin/ffmpeg"))
        );

        // Atomic JSON write/read helpers
        #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
        struct SampleSettings {
            endpoint: String,
            retries: u32,
        }

        let tmp = tempfile::tempdir().unwrap();
        let nested_path = tmp.path().join("nested").join("dir").join("settings.json");

        let missing: Option<SampleSettings> = read_json_optional(&nested_path).unwrap();
        assert_eq!(missing, None);

        let initial = SampleSettings {
            endpoint: "https://dav.example.com".to_string(),
            retries: 3,
        };
        write_json_atomic(&nested_path, &initial).unwrap();
        assert!(nested_path.is_file());
        assert!(!nested_path.with_file_name("settings.json.tmp").exists());

        let loaded: Option<SampleSettings> = read_json_optional(&nested_path).unwrap();
        assert_eq!(loaded, Some(initial));

        // Overwrite existing file cleanly
        let updated = SampleSettings {
            endpoint: "https://dav2.example.com".to_string(),
            retries: 5,
        };
        write_json_atomic(&nested_path, &updated).unwrap();
        let reloaded: Option<SampleSettings> = read_json_optional(&nested_path).unwrap();
        assert_eq!(reloaded, Some(updated));
        assert!(!nested_path.with_file_name("settings.json.tmp").exists());

        // Corrupt JSON surfaces Err rather than panicking
        fs::write(&nested_path, b"{broken json").unwrap();
        assert!(read_json_optional::<SampleSettings>(&nested_path).is_err());
    }
}
