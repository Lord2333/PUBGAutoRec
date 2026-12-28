use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::Stream;
use pubgautorec_plugin_sdk::{
    emit_event, load_plugin_env, read_initial_request, read_json_optional, spawn_cancel_listener,
    write_json_atomic, PluginEnv, PluginEvent, PluginRequest,
};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Body, Client, Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;

const SETTINGS_FILE: &str = "settings.json";
const CREDENTIAL_FILE: &str = "credential.json";
const DEFAULT_REMOTE_DIR: &str = "/PUBGAutoRec";
const STAGE_UPLOADING: &str = "uploading";

const PROPFIND_BODY: &str =
    r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#;

const STREAM_CHUNK_CAPACITY: usize = 64 * 1024;
const PROGRESS_MIN_BYTES: u64 = 256 * 1024;
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const METADATA_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

fn default_remote_dir() -> String {
    DEFAULT_REMOTE_DIR.to_string()
}

/// Non-sensitive WebDAV configuration persisted in `PUBGAUTOREC_PLUGIN_DATA_DIR/settings.json`.
/// Never contains the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WebDavSettings {
    base_url: String,
    username: String,
    #[serde(default = "default_remote_dir")]
    default_remote_dir: String,
}

/// Sensitive WebDAV credential persisted strictly in `PUBGAUTOREC_PLUGIN_SECRET_DIR/credential.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WebDavCredential {
    password: String,
}

type EventSink = Arc<dyn Fn(PluginEvent) + Send + Sync>;

struct ProgressCancelStream {
    inner: ReaderStream<tokio::fs::File>,
    cancel: CancellationToken,
    uploaded_bytes: u64,
    total_bytes: u64,
    started_at: Instant,
    last_emit_at: Instant,
    last_emit_bytes: u64,
    emit: EventSink,
}

impl ProgressCancelStream {
    fn new(
        file: tokio::fs::File,
        total_bytes: u64,
        started_at: Instant,
        cancel: CancellationToken,
        emit: EventSink,
    ) -> Self {
        Self {
            inner: ReaderStream::with_capacity(file, STREAM_CHUNK_CAPACITY),
            cancel,
            uploaded_bytes: 0,
            total_bytes,
            started_at,
            last_emit_at: started_at,
            last_emit_bytes: 0,
            emit,
        }
    }
}

impl Stream for ProgressCancelStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.cancel.is_cancelled() {
            return Poll::Ready(Some(Err(std::io::Error::new(
                ErrorKind::Interrupted,
                "upload cancelled",
            ))));
        }

        match Pin::new(&mut this.inner).poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                let len = chunk.len() as u64;
                this.uploaded_bytes = this.uploaded_bytes.saturating_add(len);
                let now = Instant::now();
                let bytes_since = this.uploaded_bytes.saturating_sub(this.last_emit_bytes);
                let elapsed_since = now.saturating_duration_since(this.last_emit_at);

                if bytes_since >= PROGRESS_MIN_BYTES || elapsed_since >= PROGRESS_MIN_INTERVAL {
                    this.last_emit_bytes = this.uploaded_bytes;
                    this.last_emit_at = now;
                    let speed_bps = compute_speed_bps(this.uploaded_bytes, this.started_at, now);
                    let percent = if this.total_bytes == 0 {
                        99.9
                    } else {
                        ((this.uploaded_bytes as f64 / this.total_bytes as f64) * 100.0).min(99.9)
                            as f32
                    };
                    (this.emit)(PluginEvent::Progress {
                        percent,
                        uploaded_bytes: this.uploaded_bytes,
                        total_bytes: this.total_bytes,
                        speed_bps,
                        stage: STAGE_UPLOADING.to_string(),
                        message: Some(format!(
                            "正在上传 {:.1}% ({} / {})",
                            percent,
                            format_bytes(this.uploaded_bytes),
                            format_bytes(this.total_bytes)
                        )),
                    });
                }

                Poll::Ready(Some(Ok(chunk)))
            }
            other => other,
        }
    }
}

fn compute_speed_bps(uploaded_bytes: u64, started_at: Instant, now: Instant) -> u64 {
    let elapsed_secs = now.saturating_duration_since(started_at).as_secs_f64();
    if elapsed_secs > 0.001 {
        (uploaded_bytes as f64 / elapsed_secs) as u64
    } else {
        uploaded_bytes
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn settings_path(env: &PluginEnv) -> PathBuf {
    env.data_dir.join(SETTINGS_FILE)
}

fn credential_path(env: &PluginEnv) -> PathBuf {
    env.secret_dir.join(CREDENTIAL_FILE)
}

fn field_str(fields: &serde_json::Value, key: &str) -> Option<String> {
    fields
        .get(key)
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

fn normalize_base_url(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请填写 WebDAV 服务器地址".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("WebDAV 地址格式无效: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(format!(
                "WebDAV 地址仅支持 http:// 或 https:// 协议（当前为 {scheme}）"
            ));
        }
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "WebDAV 地址缺少有效主机名".to_string())?
        .to_string();

    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("WebDAV 服务器地址不应包含查询参数或锚点".to_string());
    }

    let normalized = trimmed.trim_end_matches('/').to_string();
    Ok((normalized, host))
}

fn is_loopback_base_url(base_url: &str) -> bool {
    Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(ToString::to_string))
        .is_some_and(|h| h == "127.0.0.1" || h == "localhost" || h == "[::1]" || h == "::1")
}

fn build_http_client(base_url: &str, follow_redirects: bool) -> Result<Client, String> {
    let mut builder = Client::builder().connect_timeout(CONNECT_TIMEOUT);
    if follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::limited(5));
    } else {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    if is_loopback_base_url(base_url) {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn parse_remote_dir_segments(remote_dir: &str) -> Result<Vec<String>, String> {
    let normalized = remote_dir.trim().replace('\\', "/");
    let mut segments = Vec::new();
    for raw_seg in normalized.split('/') {
        let seg = raw_seg.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("远端目录路径不允许包含 '..'".to_string());
        }
        if seg.contains('\0') {
            return Err("远端目录路径包含非法空字符".to_string());
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

fn normalize_remote_dir_display(segments: &[String]) -> String {
    if segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", segments.join("/"))
    }
}

fn validate_remote_name(raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("远端文件名不能为空".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("远端文件名不能为 '.' 或 '..'".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("远端文件名不能包含路径分隔符或非法字符".to_string());
    }
    Ok(trimmed.to_string())
}

fn join_encoded_url(base_url: &str, segments: &[String]) -> String {
    let mut url = base_url.trim_end_matches('/').to_string();
    for seg in segments {
        url.push('/');
        url.push_str(&urlencoding::encode(seg));
    }
    url
}

async fn probe_propfind(
    base_url: &str,
    username: &str,
    password: &str,
    cancel: &CancellationToken,
) -> Result<StatusCode, PluginEvent> {
    let client = build_http_client(base_url, true).map_err(|msg| PluginEvent::Error {
        code: "network".to_string(),
        message: msg,
    })?;
    let propfind_method = Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid HTTP method");
    let target_url = format!("{}/", base_url.trim_end_matches('/'));

    let req_fut = client
        .request(propfind_method, &target_url)
        .basic_auth(username, Some(password))
        .header("Depth", "0")
        .header(CONTENT_TYPE, "application/xml; charset=utf-8")
        .timeout(METADATA_REQUEST_TIMEOUT)
        .body(PROPFIND_BODY)
        .send();

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(PluginEvent::Error {
                code: "cancelled".to_string(),
                message: "操作已取消".to_string(),
            });
        }
        res = req_fut => res,
    };

    match resp {
        Ok(r) => Ok(r.status()),
        Err(err) => {
            if cancel.is_cancelled() {
                Err(PluginEvent::Error {
                    code: "cancelled".to_string(),
                    message: "操作已取消".to_string(),
                })
            } else {
                Err(PluginEvent::Error {
                    code: "network".to_string(),
                    message: format!("无法连接 WebDAV 服务器: {err}"),
                })
            }
        }
    }
}

async fn handle_auth_status(env: &PluginEnv, cancel: &CancellationToken) -> PluginEvent {
    let settings = match read_json_optional::<WebDavSettings>(&settings_path(env)) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("尚未配置 WebDAV 服务器".to_string()),
            };
        }
        Err(err) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(format!("读取 WebDAV 配置失败: {err}")),
            };
        }
    };

    let credential = match read_json_optional::<WebDavCredential>(&credential_path(env)) {
        Ok(Some(c)) if !c.password.is_empty() => c,
        Ok(_) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("尚未登录 WebDAV（已保留服务器配置，请输入密码重新绑定）".to_string()),
            };
        }
        Err(err) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(format!("读取 WebDAV 凭证失败: {err}")),
            };
        }
    };

    let (normalized_base, host) = match normalize_base_url(&settings.base_url) {
        Ok(pair) => pair,
        Err(msg) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(msg),
            };
        }
    };
    let account_name = format!("{}@{}", settings.username, host);

    match probe_propfind(&normalized_base, &settings.username, &credential.password, cancel).await {
        Ok(status) if status.is_success() => PluginEvent::AuthResult {
            logged_in: true,
            account_name: Some(account_name),
            message: Some("WebDAV 连接有效".to_string()),
        },
        Ok(status) if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN => {
            PluginEvent::AuthResult {
                logged_in: false,
                account_name: Some(account_name),
                message: Some(format!(
                    "WebDAV 认证已失效（HTTP {}），请重新登录",
                    status.as_u16()
                )),
            }
        }
        Ok(status) => PluginEvent::AuthResult {
            logged_in: false,
            account_name: Some(account_name),
            message: Some(format!("WebDAV 服务异常（HTTP {}）", status.as_u16())),
        },
        Err(PluginEvent::Error { code, message }) if code == "cancelled" => {
            PluginEvent::Error { code, message }
        }
        Err(PluginEvent::Error { message, .. }) => PluginEvent::AuthResult {
            logged_in: false,
            account_name: Some(account_name),
            message: Some(message),
        },
        Err(other) => other,
    }
}

async fn handle_auth_login(
    env: &PluginEnv,
    auth_fields: serde_json::Value,
    cancel: &CancellationToken,
) -> PluginEvent {
    let raw_base_url = field_str(&auth_fields, "base_url").unwrap_or_default();
    let (base_url, host) = match normalize_base_url(&raw_base_url) {
        Ok(pair) => pair,
        Err(msg) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            };
        }
    };

    let username = field_str(&auth_fields, "username")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if username.is_empty() {
        return PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: "请填写 WebDAV 用户名".to_string(),
        };
    }

    let password = field_str(&auth_fields, "password").unwrap_or_default();
    if password.is_empty() {
        return PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: "请填写 WebDAV 密码或应用专用密码".to_string(),
        };
    }

    let raw_default_dir = field_str(&auth_fields, "default_remote_dir")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_remote_dir);
    let default_dir_segments = match parse_remote_dir_segments(&raw_default_dir) {
        Ok(segs) => segs,
        Err(msg) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            };
        }
    };
    let default_remote_dir = normalize_remote_dir_display(&default_dir_segments);

    match probe_propfind(&base_url, &username, &password, cancel).await {
        Ok(status) if status.is_success() => {
            let settings = WebDavSettings {
                base_url,
                username: username.clone(),
                default_remote_dir,
            };
            let credential = WebDavCredential { password };

            if let Err(err) = write_json_atomic(&settings_path(env), &settings) {
                return PluginEvent::Error {
                    code: "unknown".to_string(),
                    message: format!("保存 WebDAV 配置失败: {err}"),
                };
            }
            if let Err(err) = write_json_atomic(&credential_path(env), &credential) {
                return PluginEvent::Error {
                    code: "unknown".to_string(),
                    message: format!("保存 WebDAV 凭证失败: {err}"),
                };
            }

            PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(format!("{username}@{host}")),
                message: Some("WebDAV 绑定成功".to_string()),
            }
        }
        Ok(status) if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN => {
            PluginEvent::Error {
                code: "auth_required".to_string(),
                message: format!(
                    "WebDAV 认证失败（HTTP {}），请检查用户名或应用密码",
                    status.as_u16()
                ),
            }
        }
        Ok(status) => PluginEvent::Error {
            code: "network".to_string(),
            message: format!(
                "WebDAV 服务器返回异常状态（HTTP {}），请确认地址支持 WebDAV",
                status.as_u16()
            ),
        },
        Err(err_event) => err_event,
    }
}

fn handle_auth_logout(env: &PluginEnv) -> PluginEvent {
    let cred_path = credential_path(env);
    match fs::remove_file(&cred_path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return PluginEvent::Error {
                code: "unknown".to_string(),
                message: format!("清除 WebDAV 凭证失败: {err}"),
            };
        }
    }

    PluginEvent::AuthResult {
        logged_in: false,
        account_name: None,
        message: Some("已清除 WebDAV 登录凭证（服务器配置已保留）".to_string()),
    }
}

async fn ensure_remote_dirs(
    mkcol_client: &Client,
    base_url: &str,
    username: &str,
    password: &str,
    dir_segments: &[String],
    cancel: &CancellationToken,
) -> Result<(), PluginEvent> {
    if dir_segments.is_empty() {
        return Ok(());
    }

    let mkcol_method = Method::from_bytes(b"MKCOL").expect("MKCOL is a valid HTTP method");
    let mut built_segments = Vec::with_capacity(dir_segments.len());

    for seg in dir_segments {
        if cancel.is_cancelled() {
            return Err(PluginEvent::Error {
                code: "cancelled".to_string(),
                message: "上传已取消".to_string(),
            });
        }

        built_segments.push(seg.clone());
        let dir_url = join_encoded_url(base_url, &built_segments);

        let req_fut = mkcol_client
            .request(mkcol_method.clone(), &dir_url)
            .basic_auth(username, Some(password))
            .timeout(METADATA_REQUEST_TIMEOUT)
            .send();

        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                return Err(PluginEvent::Error {
                    code: "cancelled".to_string(),
                    message: "上传已取消".to_string(),
                });
            }
            res = req_fut => res,
        };

        let status = match resp {
            Ok(r) => r.status(),
            Err(err) => {
                if cancel.is_cancelled() {
                    return Err(PluginEvent::Error {
                        code: "cancelled".to_string(),
                        message: "上传已取消".to_string(),
                    });
                }
                return Err(PluginEvent::Error {
                    code: "network".to_string(),
                    message: format!("创建远端目录失败 ({dir_url}): {err}"),
                });
            }
        };

        match status.as_u16() {
            200 | 201 | 204 | 301 | 405 => {}
            401 | 403 => {
                return Err(PluginEvent::Error {
                    code: "auth_required".to_string(),
                    message: format!(
                        "创建远端目录权限不足或认证失效（HTTP {}）",
                        status.as_u16()
                    ),
                });
            }
            429 => {
                return Err(PluginEvent::Error {
                    code: "rate_limited".to_string(),
                    message: "WebDAV 服务器触发频率限制（HTTP 429），请稍后重试".to_string(),
                });
            }
            code => {
                return Err(PluginEvent::Error {
                    code: "network".to_string(),
                    message: format!("创建远端目录失败（HTTP {code}）: {dir_url}"),
                });
            }
        }
    }

    Ok(())
}

async fn handle_upload(
    env: &PluginEnv,
    file_path: String,
    fields: serde_json::Value,
    cancel: CancellationToken,
    emit: EventSink,
) -> PluginEvent {
    let settings = match read_json_optional::<WebDavSettings>(&settings_path(env)) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return PluginEvent::Error {
                code: "auth_required".to_string(),
                message: "尚未配置 WebDAV 账号，请先完成绑定".to_string(),
            };
        }
        Err(err) => {
            return PluginEvent::Error {
                code: "unknown".to_string(),
                message: format!("读取 WebDAV 配置失败: {err}"),
            };
        }
    };

    let credential = match read_json_optional::<WebDavCredential>(&credential_path(env)) {
        Ok(Some(c)) if !c.password.is_empty() => c,
        Ok(_) => {
            return PluginEvent::Error {
                code: "auth_required".to_string(),
                message: "尚未登录 WebDAV，请先输入密码完成绑定".to_string(),
            };
        }
        Err(err) => {
            return PluginEvent::Error {
                code: "unknown".to_string(),
                message: format!("读取 WebDAV 凭证失败: {err}"),
            };
        }
    };

    let (base_url, _) = match normalize_base_url(&settings.base_url) {
        Ok(pair) => pair,
        Err(msg) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            };
        }
    };

    let source_path = Path::new(&file_path);
    let metadata = match tokio::fs::metadata(source_path).await {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("待上传路径不是常规文件: {file_path}"),
            };
        }
        Err(err) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("无法读取待上传文件 ({file_path}): {err}"),
            };
        }
    };
    let total_bytes = metadata.len();

    let raw_remote_dir = field_str(&fields, "remote_dir")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| settings.default_remote_dir.clone());
    let dir_segments = match parse_remote_dir_segments(&raw_remote_dir) {
        Ok(segs) => segs,
        Err(msg) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            };
        }
    };

    let fallback_name = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let raw_remote_name = field_str(&fields, "remote_name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name);
    let remote_name = match validate_remote_name(&raw_remote_name) {
        Ok(name) => name,
        Err(msg) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            };
        }
    };

    if cancel.is_cancelled() {
        return PluginEvent::Error {
            code: "cancelled".to_string(),
            message: "上传已取消".to_string(),
        };
    }

    emit(PluginEvent::Progress {
        percent: 0.0,
        uploaded_bytes: 0,
        total_bytes,
        speed_bps: 0,
        stage: STAGE_UPLOADING.to_string(),
        message: Some("正在准备远端目录...".to_string()),
    });

    let mkcol_client = match build_http_client(&base_url, false) {
        Ok(c) => c,
        Err(msg) => {
            return PluginEvent::Error {
                code: "network".to_string(),
                message: msg,
            };
        }
    };

    if let Err(err_event) = ensure_remote_dirs(
        &mkcol_client,
        &base_url,
        &settings.username,
        &credential.password,
        &dir_segments,
        &cancel,
    )
    .await
    {
        return err_event;
    }

    let file = match tokio::fs::File::open(source_path).await {
        Ok(f) => f,
        Err(err) => {
            return PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("打开本地视频文件失败: {err}"),
            };
        }
    };

    let mut full_segments = dir_segments.clone();
    full_segments.push(remote_name.clone());
    let final_url = join_encoded_url(&base_url, &full_segments);
    let display_remote_path = normalize_remote_dir_display(&full_segments);

    let upload_client = match build_http_client(&base_url, true) {
        Ok(c) => c,
        Err(msg) => {
            return PluginEvent::Error {
                code: "network".to_string(),
                message: msg,
            };
        }
    };

    let started_at = Instant::now();
    let stream = ProgressCancelStream::new(
        file,
        total_bytes,
        started_at,
        cancel.clone(),
        Arc::clone(&emit),
    );

    let put_fut = upload_client
        .put(&final_url)
        .basic_auth(&settings.username, Some(&credential.password))
        .header(CONTENT_LENGTH, total_bytes)
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::wrap_stream(stream))
        .send();

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return PluginEvent::Error {
                code: "cancelled".to_string(),
                message: "上传已取消".to_string(),
            };
        }
        res = put_fut => res,
    };

    let response = match resp {
        Ok(r) => r,
        Err(err) => {
            if cancel.is_cancelled() {
                return PluginEvent::Error {
                    code: "cancelled".to_string(),
                    message: "上传已取消".to_string(),
                };
            }
            return PluginEvent::Error {
                code: "network".to_string(),
                message: format!("WebDAV 流式上传中断: {err}"),
            };
        }
    };

    let status = response.status();
    if status.is_success() {
        let now = Instant::now();
        let speed_bps = compute_speed_bps(total_bytes, started_at, now);
        emit(PluginEvent::Progress {
            percent: 100.0,
            uploaded_bytes: total_bytes,
            total_bytes,
            speed_bps,
            stage: STAGE_UPLOADING.to_string(),
            message: Some("上传完成".to_string()),
        });
        PluginEvent::Done {
            url: Some(final_url),
            message: Some(format!("已上传至 WebDAV: {display_remote_path}")),
        }
    } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        PluginEvent::Error {
            code: "auth_required".to_string(),
            message: format!("WebDAV 上传认证失败（HTTP {}），请重新绑定账号", status.as_u16()),
        }
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        PluginEvent::Error {
            code: "rate_limited".to_string(),
            message: "WebDAV 服务器触发限流（HTTP 429），请稍后重试".to_string(),
        }
    } else if status.as_u16() == 507 {
        PluginEvent::Error {
            code: "network".to_string(),
            message: "WebDAV 网盘剩余存储空间不足（HTTP 507）".to_string(),
        }
    } else {
        PluginEvent::Error {
            code: "network".to_string(),
            message: format!("WebDAV 上传失败（HTTP {}）", status.as_u16()),
        }
    }
}

async fn handle_request(
    env: &PluginEnv,
    request: PluginRequest,
    cancel: CancellationToken,
    emit: EventSink,
) -> PluginEvent {
    match request {
        PluginRequest::AuthStatus => handle_auth_status(env, &cancel).await,
        PluginRequest::AuthLogin { auth_fields } => {
            handle_auth_login(env, auth_fields, &cancel).await
        }
        PluginRequest::AuthLogout => handle_auth_logout(env),
        PluginRequest::Upload {
            file_path,
            file_size: _,
            match_meta: _,
            fields,
        } => handle_upload(env, file_path, fields, cancel, emit).await,
        PluginRequest::Cancel => PluginEvent::Error {
            code: "cancelled".to_string(),
            message: "任务已取消".to_string(),
        },
    }
}

#[tokio::main]
async fn main() {
    let env = match load_plugin_env() {
        Ok(env) => env,
        Err(msg) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            });
            return;
        }
    };

    let request = match read_initial_request() {
        Ok(req) => req,
        Err(msg) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            });
            return;
        }
    };

    let cancel = spawn_cancel_listener();
    let emit: EventSink = Arc::new(|evt| emit_event(&evt));
    let terminal = handle_request(&env, request, cancel, emit).await;
    emit_event(&terminal);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Notify;

    fn base64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(triple & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[derive(Debug, Default)]
    struct MockServerState {
        expected_auth: String,
        requests: Vec<(String, String)>,
        propfind_depths: Vec<Option<String>>,
        created_dirs: HashSet<String>,
        redirect_dirs: HashSet<String>,
        uploaded_files: HashMap<String, Vec<u8>>,
        put_chunk_delay: Option<Duration>,
    }

    struct MockWebDavServer {
        base_url: String,
        state: Arc<Mutex<MockServerState>>,
        put_started: Arc<Notify>,
        shutdown: CancellationToken,
    }

    impl Drop for MockWebDavServer {
        fn drop(&mut self) {
            self.shutdown.cancel();
        }
    }

    impl MockWebDavServer {
        async fn start(username: &str, password: &str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let expected_auth = format!(
                "Basic {}",
                base64_encode(format!("{username}:{password}").as_bytes())
            );
            let state = Arc::new(Mutex::new(MockServerState {
                expected_auth,
                ..Default::default()
            }));
            let put_started = Arc::new(Notify::new());
            let shutdown = CancellationToken::new();

            let state_clone = Arc::clone(&state);
            let notify_clone = Arc::clone(&put_started);
            let shutdown_clone = shutdown.clone();

            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = shutdown_clone.cancelled() => break,
                        accept_res = listener.accept() => {
                            let Ok((stream, _)) = accept_res else {
                                break;
                            };
                            let st = Arc::clone(&state_clone);
                            let ntf = Arc::clone(&notify_clone);
                            tokio::spawn(async move {
                                let _ = handle_mock_conn(stream, st, ntf).await;
                            });
                        }
                    }
                }
            });

            Self {
                base_url: format!("http://{addr}"),
                state,
                put_started,
                shutdown,
            }
        }
    }

    async fn handle_mock_conn(
        mut stream: TcpStream,
        state: Arc<Mutex<MockServerState>>,
        put_started: Arc<Notify>,
    ) -> std::io::Result<()> {
        let mut head_buf = Vec::with_capacity(4096);
        let mut tmp = [0u8; 2048];
        let header_end = loop {
            if let Some(pos) = head_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(());
            }
            head_buf.extend_from_slice(&tmp[..n]);
        };

        let header_text = String::from_utf8_lossy(&head_buf[..header_end]).to_string();
        let leftover = head_buf[header_end..].to_vec();

        let mut lines = header_text.split("\r\n");
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }

        let content_length: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);

        let (expected_auth, put_chunk_delay) = {
            let guard = state.lock().unwrap();
            (guard.expected_auth.clone(), guard.put_chunk_delay)
        };

        let auth_ok = headers
            .get("authorization")
            .is_some_and(|v| v == &expected_auth);
        if !auth_ok {
            let resp = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"WebDAV\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(resp.as_bytes()).await?;
            stream.shutdown().await?;
            return Ok(());
        }

        if method == "PUT" {
            put_started.notify_one();
        }

        // Read exact Content-Length body bytes (throttled when testing slow upload cancellation).
        let mut body = Vec::with_capacity(content_length.min(4 * 1024 * 1024));
        let take_initial = leftover.len().min(content_length);
        body.extend_from_slice(&leftover[..take_initial]);

        while body.len() < content_length {
            if let Some(delay) = put_chunk_delay.filter(|_| method == "PUT") {
                tokio::time::sleep(delay).await;
            }
            let remaining = content_length - body.len();
            let read_cap = if put_chunk_delay.is_some() && method == "PUT" {
                remaining.min(16 * 1024)
            } else {
                remaining.min(64 * 1024)
            };
            let mut chunk = vec![0u8; read_cap];
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                // Client aborted mid-upload (e.g., cancellation).
                return Ok(());
            }
            body.extend_from_slice(&chunk[..n]);
        }

        let response = {
            let mut guard = state.lock().unwrap();
            guard.requests.push((method.clone(), path.clone()));

            match method.as_str() {
                "PROPFIND" => {
                    guard.propfind_depths.push(headers.get("depth").cloned());
                    let xml = r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/</d:href></d:response></d:multistatus>"#;
                    format!(
                        "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    )
                }
                "MKCOL" => {
                    if guard.redirect_dirs.contains(&path) {
                        format!(
                            "HTTP/1.1 301 Moved Permanently\r\nLocation: {path}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    } else if guard.created_dirs.contains(&path) {
                        "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    } else {
                        guard.created_dirs.insert(path.clone());
                        "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                }
                "PUT" => {
                    guard.uploaded_files.insert(path.clone(), body);
                    "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                }
                _ => "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string(),
            }
        };

        stream.write_all(response.as_bytes()).await?;
        stream.shutdown().await?;
        Ok(())
    }

    fn make_test_env(tmp: &tempfile::TempDir) -> PluginEnv {
        PluginEnv {
            data_dir: tmp.path().join("data"),
            secret_dir: tmp.path().join("ephemeral_secrets"),
            ffmpeg_bin: None,
        }
    }

    fn collecting_sink() -> (
        Arc<Mutex<Vec<PluginEvent>>>,
        EventSink,
    ) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_clone = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |evt| {
            events_clone.lock().unwrap().push(evt);
        });
        (events, sink)
    }

    #[tokio::test]
    async fn auth_login_saves_settings_and_secret_in_separate_dirs() {
        let server = MockWebDavServer::start("alice", "s3cr3t!Pass").await;
        let tmp = tempfile::tempdir().unwrap();
        let env = make_test_env(&tmp);
        let (_, sink) = collecting_sink();

        // Initially logged out
        let initial_status = handle_request(
            &env,
            PluginRequest::AuthStatus,
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            initial_status,
            PluginEvent::AuthResult {
                logged_in: false,
                ..
            }
        ));

        // Wrong password is rejected and writes nothing
        let bad_login = handle_request(
            &env,
            PluginRequest::AuthLogin {
                auth_fields: serde_json::json!({
                    "base_url": format!("{}/dav/", server.base_url),
                    "username": "alice",
                    "password": "wrong-password",
                    "default_remote_dir": "/PUBGAutoRec"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            bad_login,
            PluginEvent::Error { ref code, .. } if code == "auth_required"
        ));
        assert!(!settings_path(&env).exists());
        assert!(!credential_path(&env).exists());

        // Valid login succeeds on 207 Multi-Status PROPFIND with Depth: 0
        let login_evt = handle_request(
            &env,
            PluginRequest::AuthLogin {
                auth_fields: serde_json::json!({
                    "base_url": format!("{}/dav/", server.base_url),
                    "username": "alice",
                    "password": "s3cr3t!Pass",
                    "default_remote_dir": "/PUBGAutoRec"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert_eq!(
            login_evt,
            PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some("alice@127.0.0.1".to_string()),
                message: Some("WebDAV 绑定成功".to_string()),
            }
        );

        // Strict dual-directory isolation assertions
        let settings_raw = fs::read_to_string(settings_path(&env)).unwrap();
        let expected_base = format!("{}/dav", server.base_url);
        assert!(
            settings_raw.contains(&expected_base),
            "settings.json must store normalized base_url: {settings_raw}"
        );
        assert!(settings_raw.contains("alice"));
        assert!(settings_raw.contains("/PUBGAutoRec"));
        assert!(
            !settings_raw.contains("s3cr3t!Pass") && !settings_raw.contains("password"),
            "settings.json MUST NEVER contain password: {settings_raw}"
        );

        let cred_raw = fs::read_to_string(credential_path(&env)).unwrap();
        assert!(
            cred_raw.contains("s3cr3t!Pass"),
            "credential.json must store password: {cred_raw}"
        );

        // Verify PROPFIND Depth: 0 was sent
        {
            let guard = server.state.lock().unwrap();
            assert_eq!(guard.propfind_depths.last(), Some(&Some("0".to_string())));
        }

        // AuthStatus verifies credentials against server and returns logged_in: true
        let status_evt = handle_request(
            &env,
            PluginRequest::AuthStatus,
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            status_evt,
            PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(ref name),
                ..
            } if name == "alice@127.0.0.1"
        ));

        // AuthLogout removes secret_dir/credential.json while PRESERVING data_dir/settings.json
        let logout_evt = handle_request(
            &env,
            PluginRequest::AuthLogout,
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            logout_evt,
            PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                ..
            }
        ));
        assert!(!credential_path(&env).exists());
        assert!(
            settings_path(&env).exists(),
            "auth_logout must preserve data_dir/settings.json"
        );

        // Subsequent auth_status reports logged_in: false
        let after_logout = handle_request(
            &env,
            PluginRequest::AuthStatus,
            CancellationToken::new(),
            sink,
        )
        .await;
        assert!(matches!(
            after_logout,
            PluginEvent::AuthResult {
                logged_in: false,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn upload_creates_nested_dirs_and_streams_put_with_progress() {
        let server = MockWebDavServer::start("uploader", "pass123").await;
        let tmp = tempfile::tempdir().unwrap();
        let env = make_test_env(&tmp);
        let (events, sink) = collecting_sink();

        // Login first
        let login = handle_request(
            &env,
            PluginRequest::AuthLogin {
                auth_fields: serde_json::json!({
                    "base_url": server.base_url,
                    "username": "uploader",
                    "password": "pass123",
                    "default_remote_dir": "/PUBGAutoRec"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            login,
            PluginEvent::AuthResult {
                logged_in: true,
                ..
            }
        ));

        // Create a ~1.2 MB deterministic local MP4 file (> 4x 256 KB throttle interval)
        let local_file = tmp.path().join("clip.mp4");
        let payload_len = 1_200_000usize;
        let payload: Vec<u8> = (0..payload_len)
            .map(|i| ((i * 31 + 17) & 0xFF) as u8)
            .collect();
        fs::write(&local_file, &payload).unwrap();

        let result = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: payload_len as u64,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "/PUBGAutoRec/Erangel",
                    "remote_name": "clip.mp4"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;

        let expected_url = format!("{}/PUBGAutoRec/Erangel/clip.mp4", server.base_url);
        assert!(
            matches!(
                result,
                PluginEvent::Done { url: Some(ref u), .. } if u == &expected_url
            ),
            "unexpected upload result: {result:?}"
        );

        // Verify exact WebDAV request order and uploaded payload content
        {
            let guard = server.state.lock().unwrap();
            let upload_reqs: Vec<&(String, String)> = guard
                .requests
                .iter()
                .filter(|(m, _)| m == "MKCOL" || m == "PUT")
                .collect();
            assert_eq!(
                upload_reqs,
                vec![
                    &("MKCOL".to_string(), "/PUBGAutoRec".to_string()),
                    &("MKCOL".to_string(), "/PUBGAutoRec/Erangel".to_string()),
                    &("PUT".to_string(), "/PUBGAutoRec/Erangel/clip.mp4".to_string()),
                ]
            );
            let stored = guard
                .uploaded_files
                .get("/PUBGAutoRec/Erangel/clip.mp4")
                .expect("PUT payload missing on mock server");
            assert_eq!(stored.len(), payload.len());
            assert_eq!(stored, &payload);
        }

        // Verify progress events are monotonic and conclude at 100%
        let progress_events: Vec<(f32, u64, u64, String)> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|evt| match evt {
                PluginEvent::Progress {
                    percent,
                    uploaded_bytes,
                    total_bytes,
                    stage,
                    ..
                } => Some((*percent, *uploaded_bytes, *total_bytes, stage.clone())),
                _ => None,
            })
            .collect();

        assert!(
            progress_events.len() >= 4,
            "expected multiple throttled progress events for 1.2 MB upload, got {}",
            progress_events.len()
        );

        let mut prev_percent = -1.0_f32;
        let mut prev_bytes = 0_u64;
        for (percent, uploaded, total, stage) in &progress_events {
            assert_eq!(*total, payload_len as u64);
            assert_eq!(stage, STAGE_UPLOADING);
            assert!(
                *percent >= prev_percent && *percent <= 100.0,
                "percent must be monotonic within [0, 100]: prev={prev_percent}, cur={percent}"
            );
            assert!(
                *uploaded >= prev_bytes && *uploaded <= *total,
                "uploaded_bytes must be monotonic: prev={prev_bytes}, cur={uploaded}"
            );
            prev_percent = *percent;
            prev_bytes = *uploaded;
        }
        let last = progress_events.last().unwrap();
        assert_eq!(last.0, 100.0);
        assert_eq!(last.1, payload_len as u64);

        // Second upload to same directory verifies 405 Method Not Allowed on MKCOL is accepted cleanly
        let second = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: payload_len as u64,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "/PUBGAutoRec/Erangel",
                    "remote_name": "clip2.mp4"
                }),
            },
            CancellationToken::new(),
            sink,
        )
        .await;
        assert!(matches!(second, PluginEvent::Done { .. }));
    }

    #[tokio::test]
    async fn upload_cancellation_aborts_cleanly_without_touching_source_file() {
        let server = MockWebDavServer::start("alice", "pw").await;
        server.state.lock().unwrap().put_chunk_delay = Some(Duration::from_millis(40));

        let tmp = tempfile::tempdir().unwrap();
        let env = make_test_env(&tmp);
        let (_, sink) = collecting_sink();

        write_json_atomic(
            &settings_path(&env),
            &WebDavSettings {
                base_url: server.base_url.clone(),
                username: "alice".to_string(),
                default_remote_dir: "/PUBGAutoRec".to_string(),
            },
        )
        .unwrap();
        write_json_atomic(
            &credential_path(&env),
            &WebDavCredential {
                password: "pw".to_string(),
            },
        )
        .unwrap();

        let local_file = tmp.path().join("protected_export.mp4");
        let original_bytes: Vec<u8> = (0..1_500_000usize).map(|i| (i % 251) as u8).collect();
        fs::write(&local_file, &original_bytes).unwrap();

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        let put_started = Arc::clone(&server.put_started);
        tokio::spawn(async move {
            put_started.notified().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel_trigger.cancel();
        });

        let result = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: original_bytes.len() as u64,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "/PUBGAutoRec",
                    "remote_name": "protected_export.mp4"
                }),
            },
            cancel,
            sink,
        )
        .await;

        assert!(
            matches!(
                result,
                PluginEvent::Error { ref code, .. } if code == "cancelled"
            ),
            "expected cancelled error, got {result:?}"
        );

        // Source file must remain completely untouched
        assert!(local_file.exists(), "source file must never be deleted");
        let after_bytes = fs::read(&local_file).unwrap();
        assert_eq!(after_bytes.len(), original_bytes.len());
        assert_eq!(after_bytes, original_bytes);
    }

    #[tokio::test]
    async fn path_normalization_url_encoding_301_mkcol_and_traversal_rejection() {
        let server = MockWebDavServer::start("alice", "pw").await;
        server
            .state
            .lock()
            .unwrap()
            .redirect_dirs
            .insert("/PUBGAutoRec".to_string());

        let tmp = tempfile::tempdir().unwrap();
        let env = make_test_env(&tmp);
        let (_, sink) = collecting_sink();

        // Missing credentials must return auth_required
        let local_file = tmp.path().join("demo.mp4");
        fs::write(&local_file, b"hello webdav").unwrap();
        let no_auth = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: 12,
                match_meta: None,
                fields: serde_json::json!({}),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            no_auth,
            PluginEvent::Error { ref code, .. } if code == "auth_required"
        ));

        // Seed valid config & secret
        write_json_atomic(
            &settings_path(&env),
            &WebDavSettings {
                base_url: server.base_url.clone(),
                username: "alice".to_string(),
                default_remote_dir: "/PUBGAutoRec".to_string(),
            },
        )
        .unwrap();
        write_json_atomic(
            &credential_path(&env),
            &WebDavCredential {
                password: "pw".to_string(),
            },
        )
        .unwrap();

        // Reject '..' path traversal in remote_dir
        let traversal_dir = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: 12,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "/PUBGAutoRec/../secret",
                    "remote_name": "demo.mp4"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            traversal_dir,
            PluginEvent::Error { ref code, .. } if code == "invalid_input"
        ));

        // Reject '..' or slash in remote_name
        let traversal_name = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: 12,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "/PUBGAutoRec",
                    "remote_name": "../evil.mp4"
                }),
            },
            CancellationToken::new(),
            Arc::clone(&sink),
        )
        .await;
        assert!(matches!(
            traversal_name,
            PluginEvent::Error { ref code, .. } if code == "invalid_input"
        ));

        // Chinese & special characters are segment-encoded and 301 MKCOL is accepted cleanly
        let encoded_upload = handle_request(
            &env,
            PluginRequest::Upload {
                file_path: local_file.to_string_lossy().to_string(),
                file_size: 12,
                match_meta: None,
                fields: serde_json::json!({
                    "remote_dir": "\\PUBGAutoRec\\绝地求生 地图\\",
                    "remote_name": "吃鸡 #1.mp4"
                }),
            },
            CancellationToken::new(),
            sink,
        )
        .await;

        let expected_path =
            "/PUBGAutoRec/%E7%BB%9D%E5%9C%B0%E6%B1%82%E7%94%9F%20%E5%9C%B0%E5%9B%BE/%E5%90%83%E9%B8%A1%20%231.mp4";
        let expected_url = format!("{}{}", server.base_url, expected_path);
        assert!(
            matches!(
                encoded_upload,
                PluginEvent::Done { url: Some(ref u), .. } if u == &expected_url
            ),
            "unexpected encoded upload result: {encoded_upload:?}"
        );

        let guard = server.state.lock().unwrap();
        assert_eq!(
            guard.uploaded_files.get(expected_path).map(Vec::as_slice),
            Some(b"hello webdav".as_slice())
        );
    }
}
