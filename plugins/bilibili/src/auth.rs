use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use pubgautorec_plugin_sdk::{
    read_json_optional, write_json_atomic, PluginEnv, PluginEvent,
};
use reqwest::header::{CONTENT_TYPE, COOKIE, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// BiliTV OAuth appkey (matches upstream `biliup/biliup` `AppKeyStore::BiliTV`).
pub const BILITV_APPKEY: &str = "4409e2ce8ffd12b8";
/// BiliTV OAuth appsec (matches upstream `biliup/biliup` `AppKeyStore::BiliTV`).
pub const BILITV_APPSEC: &str = "59b43e04ad6965f34319062b478f83dd";

pub const BILITV_APP_USER_AGENT: &str = "Mozilla/5.0 BiliDroid/7.80.0 (bbcallen@gmail.com) os/android model/MI 6 mobi_app/android build/7800300 channel/bili innerVer/7800310 osVer/13 network/2";
pub const WEB_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Structured plugin error aligned with Open Plugin Protocol v1 error codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiliError {
    pub code: String,
    pub message: String,
}

impl BiliError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn auth_required(message: impl Into<String>) -> Self {
        Self::new("auth_required", message)
    }

    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new("rate_limited", message)
    }

    pub fn risk_control(message: impl Into<String>) -> Self {
        Self::new("risk_control", message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new("network", message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new("cancelled", message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }

    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new("unknown", message)
    }
}

impl fmt::Display for BiliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

/// Maps Bilibili JSON `code` values to Protocol v1 error codes and actionable Chinese messages.
pub fn map_bili_api_error(api_code: i64, api_msg: &str) -> BiliError {
    let msg = if api_msg.trim().is_empty() {
        "未知错误"
    } else {
        api_msg.trim()
    };

    match api_code {
        406 | 601 => BiliError::rate_limited(format!(
            "B站接口触发频率限制 (code {api_code}: {msg})，请稍等片刻后重试"
        )),
        21540 | 21015 | 21545 => BiliError::risk_control(format!(
            "B站触发风控或人机校验 (code {api_code}: {msg})。网吧公用 IP 请优先使用「App 接口投稿」；若仍提示风控，请先在手机 B站 App 或网页端完成安全验证后再试"
        )),
        -101 | -102 | -111 | 21003 => BiliError::auth_required(format!(
            "B站登录凭证无效或已过期 (code {api_code}: {msg})，请重新扫码绑定账号"
        )),
        _ => BiliError::unknown(format!("B站接口返回错误 (code {api_code}): {msg}")),
    }
}

/// Maps HTTP 406 / 429 responses (even when body is empty, HTML, or JSON lacking `"code"`)
/// to Protocol v1 `rate_limited`.
pub fn map_http_rate_limit(
    status: reqwest::StatusCode,
    context: &str,
    body: &str,
) -> Option<BiliError> {
    let code = status.as_u16();
    if code == 406 || code == 429 {
        let trimmed = body.trim();
        let snippet = if trimmed.is_empty() {
            "请求过于频繁".to_string()
        } else {
            let short: String = trimmed.chars().take(120).collect();
            short
        };
        Some(BiliError::rate_limited(format!(
            "{context}触发频率限制 (HTTP {code}: {snippet})，请稍等片刻后重试"
        )))
    } else {
        None
    }
}

/// Configurable Bilibili service endpoints (defaulting to production hosts; overridable in tests).
#[derive(Debug, Clone)]
pub struct BiliEndpoints {
    pub passport_base: String,
    pub api_base: String,
    pub member_base: String,
}

impl Default for BiliEndpoints {
    fn default() -> Self {
        Self {
            passport_base: "https://passport.bilibili.com".to_string(),
            api_base: "https://api.bilibili.com".to_string(),
            member_base: "https://member.bilibili.com".to_string(),
        }
    }
}

impl BiliEndpoints {
    #[cfg(test)]
    pub fn mock(base: impl Into<String>) -> Self {
        let base = base.into();
        Self {
            passport_base: base.clone(),
            api_base: base.clone(),
            member_base: base,
        }
    }

    pub fn passport_url(&self, path: &str) -> String {
        format!("{}{}", self.passport_base.trim_end_matches('/'), path)
    }

    pub fn api_url(&self, path: &str) -> String {
        format!("{}{}", self.api_base.trim_end_matches('/'), path)
    }

    pub fn member_url(&self, path: &str) -> String {
        format!("{}{}", self.member_base.trim_end_matches('/'), path)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BiliCookie {
    pub name: String,
    pub value: String,
}

/// Sensitive Bilibili login credentials stored strictly inside `PUBGAUTOREC_PLUGIN_SECRET_DIR`.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BiliCredential {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub mid: u64,
    #[serde(default)]
    pub expires_in: u64,
    pub sessdata: String,
    pub bili_jct: String,
    #[serde(default)]
    pub dede_user_id: String,
    #[serde(default)]
    pub cookies: Vec<BiliCookie>,
    #[serde(default)]
    pub account_name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

impl fmt::Debug for BiliCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BiliCredential")
            .field("access_token", &"[redacted]")
            .field("refresh_token", &"[redacted]")
            .field("mid", &self.mid)
            .field("expires_in", &self.expires_in)
            .field("sessdata", &"[redacted]")
            .field("bili_jct", &"[redacted]")
            .field("dede_user_id", &self.dede_user_id)
            .field("cookies_count", &self.cookies.len())
            .field("account_name", &self.account_name)
            .field("platform", &self.platform)
            .finish()
    }
}

impl BiliCredential {
    /// Builds a `Cookie` header value containing `SESSDATA`, `bili_jct`, `DedeUserID`, and extra cookies.
    pub fn cookie_header(&self) -> String {
        let mut parts = Vec::new();
        let mut seen = HashSet::new();

        for (name, value) in [
            ("SESSDATA", self.sessdata.as_str()),
            ("bili_jct", self.bili_jct.as_str()),
            ("DedeUserID", self.dede_user_id.as_str()),
        ] {
            if !value.is_empty() && seen.insert(name.to_string()) {
                parts.push(format!("{name}={value}"));
            }
        }

        for cookie in &self.cookies {
            if !cookie.name.is_empty()
                && !cookie.value.is_empty()
                && seen.insert(cookie.name.clone())
            {
                parts.push(format!("{}={}", cookie.name, cookie.value));
            }
        }

        parts.join("; ")
    }

    /// Parses the `data` object returned by `POST /x/passport-tv-login/qrcode/poll` on `code == 0`.
    pub fn from_poll_data(data: &Value) -> Result<Self, BiliError> {
        let token_info = data.get("token_info").unwrap_or(data);
        let access_token = token_info
            .get("access_token")
            .or_else(|| data.get("access_token"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        if access_token.is_empty() {
            return Err(BiliError::unknown("B站扫码响应缺少 access_token"));
        }

        let refresh_token = token_info
            .get("refresh_token")
            .or_else(|| data.get("refresh_token"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mid = token_info
            .get("mid")
            .or_else(|| data.get("mid"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let expires_in = token_info
            .get("expires_in")
            .or_else(|| data.get("expires_in"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let mut cookies = Vec::new();
        let mut sessdata = String::new();
        let mut bili_jct = String::new();
        let mut dede_user_id = if mid > 0 { mid.to_string() } else { String::new() };

        if let Some(cookie_arr) = data
            .get("cookie_info")
            .and_then(|c| c.get("cookies"))
            .and_then(Value::as_array)
        {
            for item in cookie_arr {
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let Some(value) = item.get("value").and_then(Value::as_str) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                match name {
                    "SESSDATA" => sessdata = value.to_string(),
                    "bili_jct" => bili_jct = value.to_string(),
                    "DedeUserID" => dede_user_id = value.to_string(),
                    _ => {}
                }
                cookies.push(BiliCookie {
                    name: name.to_string(),
                    value: value.to_string(),
                });
            }
        }

        if sessdata.is_empty() || bili_jct.is_empty() {
            return Err(BiliError::unknown(
                "B站扫码响应缺少完整 Cookie (SESSDATA / bili_jct)",
            ));
        }

        Ok(Self {
            access_token,
            refresh_token,
            mid,
            expires_in,
            sessdata,
            bili_jct,
            dede_user_id,
            cookies,
            account_name: None,
            platform: Some("BiliTV".to_string()),
        })
    }
}

/// Non-secret user preferences stored inside `PUBGAUTOREC_PLUGIN_DATA_DIR/settings.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BiliSettings {
    pub tid: String,
    pub tag: String,
    pub upcdn: String,
    pub submit_api: String,
    pub auto_cover: bool,
}

impl Default for BiliSettings {
    fn default() -> Self {
        Self {
            tid: "171".to_string(),
            tag: "PUBG,绝地求生,下饭操作".to_string(),
            upcdn: "auto".to_string(),
            submit_api: "app".to_string(),
            auto_cover: true,
        }
    }
}

pub fn credential_path(env: &PluginEnv) -> PathBuf {
    env.secret_dir.join("credential.json")
}

pub fn settings_path(env: &PluginEnv) -> PathBuf {
    env.data_dir.join("settings.json")
}

pub fn load_credential(env: &PluginEnv) -> Result<Option<BiliCredential>, BiliError> {
    read_json_optional(&credential_path(env)).map_err(BiliError::unknown)
}

pub fn save_credential(env: &PluginEnv, cred: &BiliCredential) -> Result<(), BiliError> {
    let path = credential_path(env);
    write_json_atomic(&path, cred).map_err(BiliError::unknown)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn delete_credential(env: &PluginEnv) -> Result<(), BiliError> {
    let path = credential_path(env);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(BiliError::unknown(format!(
            "删除凭证文件失败 ({}): {err}",
            path.display()
        ))),
    }
}

pub fn load_settings(env: &PluginEnv) -> Result<BiliSettings, BiliError> {
    Ok(read_json_optional(&settings_path(env))
        .map_err(BiliError::unknown)?
        .unwrap_or_default())
}

pub fn save_settings(env: &PluginEnv, settings: &BiliSettings) -> Result<(), BiliError> {
    write_json_atomic(&settings_path(env), settings).map_err(BiliError::unknown)
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn md5_hex(data: &[u8]) -> String {
    let digest = Md5::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Encodes already-ordered `(key, value)` pairs into a `key=value&...` query string.
pub fn encode_query_pairs(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Signs BiliTV query/form parameters by sorting keys lexicographically and hashing
/// `format!("{encoded_query}{appsec}")` with MD5.
///
/// Returns `(signed_encoded_query, sign_hex)`.
pub fn sign_bilitv_query<K: AsRef<str>, V: AsRef<str>>(
    params: &[(K, V)],
    appsec: &str,
) -> (String, String) {
    let mut sorted: Vec<(String, String)> = params
        .iter()
        .filter(|(k, _)| k.as_ref() != "sign")
        .map(|(k, v)| (k.as_ref().to_string(), v.as_ref().to_string()))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let base_query = encode_query_pairs(&sorted);
    let sign = md5_hex(format!("{base_query}{appsec}").as_bytes());
    let signed_query = if base_query.is_empty() {
        format!("sign={sign}")
    } else {
        format!("{base_query}&sign={sign}")
    };
    (signed_query, sign)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrAuthCode {
    pub auth_code: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrPollState {
    Waiting,
    Scanned,
    Expired,
    Confirmed(BiliCredential),
    Failed { code: i64, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavStatus {
    pub logged_in: bool,
    pub uname: Option<String>,
    pub mid: Option<u64>,
    pub code: i64,
    pub message: String,
}

/// Requests a BiliTV QR login `auth_code` and scan URL.
pub async fn qr_auth_code(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
) -> Result<QrAuthCode, BiliError> {
    let ts = now_unix_secs().to_string();
    let (body, _sign) = sign_bilitv_query(
        &[
            ("appkey", BILITV_APPKEY),
            ("local_id", "0"),
            ("ts", ts.as_str()),
        ],
        BILITV_APPSEC,
    );

    let resp = client
        .post(endpoints.passport_url("/x/passport-tv-login/qrcode/auth_code"))
        .header(USER_AGENT, BILITV_APP_USER_AGENT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| BiliError::network(format!("请求 B站扫码二维码失败: {e}")))?;

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|e| BiliError::network(format!("解析 B站二维码响应失败 (HTTP {status}): {e}")))?;

    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json.get("message").and_then(Value::as_str).unwrap_or("");
        return Err(map_bili_api_error(code, msg));
    }

    let data = json
        .get("data")
        .ok_or_else(|| BiliError::unknown("B站二维码接口缺少 data 字段"))?;
    let auth_code = data
        .get("auth_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BiliError::unknown("B站二维码接口缺少 auth_code"))?
        .to_string();
    let url = data
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BiliError::unknown("B站二维码接口缺少 url"))?
        .to_string();

    Ok(QrAuthCode { auth_code, url })
}

/// Polls BiliTV QR scan status once for the given `auth_code`.
pub async fn qr_poll(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    auth_code: &str,
) -> Result<QrPollState, BiliError> {
    let ts = now_unix_secs().to_string();
    let (body, _sign) = sign_bilitv_query(
        &[
            ("appkey", BILITV_APPKEY),
            ("auth_code", auth_code),
            ("local_id", "0"),
            ("ts", ts.as_str()),
        ],
        BILITV_APPSEC,
    );

    let resp = client
        .post(endpoints.passport_url("/x/passport-tv-login/qrcode/poll"))
        .header(USER_AGENT, BILITV_APP_USER_AGENT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| BiliError::network(format!("轮询 B站扫码状态失败: {e}")))?;

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|e| BiliError::network(format!("解析 B站扫码轮询响应失败 (HTTP {status}): {e}")))?;

    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let message = json
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    match code {
        86039 => Ok(QrPollState::Waiting),
        86090 => Ok(QrPollState::Scanned),
        86038 => Ok(QrPollState::Expired),
        0 => {
            let data = json
                .get("data")
                .ok_or_else(|| BiliError::unknown("B站扫码确认成功但响应缺少 data 字段"))?;
            let cred = BiliCredential::from_poll_data(data)?;
            Ok(QrPollState::Confirmed(cred))
        }
        _ => Ok(QrPollState::Failed { code, message }),
    }
}

/// Validates session cookies and fetches the UP host nickname via `/x/web-interface/nav`.
pub async fn fetch_nav_nickname(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
) -> Result<NavStatus, BiliError> {
    let resp = client
        .get(endpoints.api_url("/x/web-interface/nav"))
        .header(USER_AGENT, WEB_USER_AGENT)
        .header(REFERER, "https://www.bilibili.com/")
        .header(COOKIE, cred.cookie_header())
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| BiliError::network(format!("请求 B站账号信息失败: {e}")))?;

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|e| BiliError::network(format!("解析 B站账号信息失败 (HTTP {status}): {e}")))?;

    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let message = json
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if code != 0 {
        return Ok(NavStatus {
            logged_in: false,
            uname: None,
            mid: None,
            code,
            message,
        });
    }

    let data = json.get("data").unwrap_or(&Value::Null);
    let is_login = data
        .get("isLogin")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mid = data.get("mid").and_then(Value::as_u64);
    let uname = data
        .get("uname")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| mid.map(|m| format!("UID {m}")));

    Ok(NavStatus {
        logged_in: is_login,
        uname,
        mid,
        code,
        message,
    })
}

/// Runs the complete BiliTV QR login lifecycle, streaming `Qr` and `QrStatus` events and persisting
/// credentials strictly inside `env.secret_dir/credential.json`.
pub async fn login_with_qr<F>(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    env: &PluginEnv,
    cancel: CancellationToken,
    poll_interval: Duration,
    max_wait: Duration,
    on_event: F,
) -> PluginEvent
where
    F: Fn(PluginEvent),
{
    if cancel.is_cancelled() {
        on_event(PluginEvent::QrStatus {
            status: "cancelled".to_string(),
            message: Some("已取消扫码登录".to_string()),
        });
        return PluginEvent::AuthResult {
            logged_in: false,
            account_name: None,
            message: Some("已取消扫码登录".to_string()),
        };
    }

    let qr = tokio::select! {
        _ = cancel.cancelled() => {
            on_event(PluginEvent::QrStatus {
                status: "cancelled".to_string(),
                message: Some("已取消扫码登录".to_string()),
            });
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("已取消扫码登录".to_string()),
            };
        }
        res = qr_auth_code(client, endpoints) => match res {
            Ok(qr) => qr,
            Err(err) => {
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some(err.message),
                };
            }
        }
    };

    on_event(PluginEvent::Qr {
        qr_content: qr.url,
        hint: Some("请使用哔哩哔哩手机 App 扫描二维码登录".to_string()),
        expires_in_sec: Some(max_wait.as_secs().min(u32::MAX as u64) as u32),
    });
    on_event(PluginEvent::QrStatus {
        status: "waiting".to_string(),
        message: Some("等待扫码...".to_string()),
    });

    let deadline = Instant::now() + max_wait;
    let mut last_status = "waiting";

    loop {
        if Instant::now() >= deadline {
            on_event(PluginEvent::QrStatus {
                status: "expired".to_string(),
                message: Some("二维码已过期，请重新扫码".to_string()),
            });
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("二维码已过期，请重新获取".to_string()),
            };
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        let sleep_dur = poll_interval.min(remaining);

        tokio::select! {
            _ = cancel.cancelled() => {
                on_event(PluginEvent::QrStatus {
                    status: "cancelled".to_string(),
                    message: Some("已取消扫码登录".to_string()),
                });
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some("已取消扫码登录".to_string()),
                };
            }
            _ = tokio::time::sleep(sleep_dur) => {}
        }

        let poll_res = tokio::select! {
            _ = cancel.cancelled() => {
                on_event(PluginEvent::QrStatus {
                    status: "cancelled".to_string(),
                    message: Some("已取消扫码登录".to_string()),
                });
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some("已取消扫码登录".to_string()),
                };
            }
            res = qr_poll(client, endpoints, &qr.auth_code) => res,
        };

        match poll_res {
            Ok(QrPollState::Waiting) => {
                if last_status != "waiting" {
                    last_status = "waiting";
                    on_event(PluginEvent::QrStatus {
                        status: "waiting".to_string(),
                        message: Some("等待扫码...".to_string()),
                    });
                }
            }
            Ok(QrPollState::Scanned) => {
                if last_status != "scanned" {
                    last_status = "scanned";
                    on_event(PluginEvent::QrStatus {
                        status: "scanned".to_string(),
                        message: Some("已扫码，请在手机端确认登录".to_string()),
                    });
                }
            }
            Ok(QrPollState::Expired) => {
                on_event(PluginEvent::QrStatus {
                    status: "expired".to_string(),
                    message: Some("二维码已过期，请重新扫码".to_string()),
                });
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some("二维码已过期，请重新扫码".to_string()),
                };
            }
            Ok(QrPollState::Confirmed(mut cred)) => {
                on_event(PluginEvent::QrStatus {
                    status: "confirmed".to_string(),
                    message: Some("扫码已确认，正在获取 UP 主信息...".to_string()),
                });

                let nav_res = tokio::select! {
                    _ = cancel.cancelled() => {
                        on_event(PluginEvent::QrStatus {
                            status: "cancelled".to_string(),
                            message: Some("已取消扫码登录".to_string()),
                        });
                        return PluginEvent::AuthResult {
                            logged_in: false,
                            account_name: None,
                            message: Some("已取消扫码登录".to_string()),
                        };
                    }
                    res = fetch_nav_nickname(client, endpoints, &cred) => res,
                };

                match nav_res {
                    Ok(nav) if nav.logged_in && nav.uname.is_some() => {
                        cred.account_name = nav.uname;
                    }
                    _ => {
                        if cred.mid > 0 {
                            cred.account_name = Some(format!("UID {}", cred.mid));
                        }
                    }
                }

                if let Err(err) = save_credential(env, &cred) {
                    return PluginEvent::AuthResult {
                        logged_in: false,
                        account_name: None,
                        message: Some(format!("保存 B站凭证失败: {}", err.message)),
                    };
                }

                return PluginEvent::AuthResult {
                    logged_in: true,
                    account_name: cred.account_name,
                    message: Some("绑定成功".to_string()),
                };
            }
            Ok(QrPollState::Failed { code, message }) => {
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some(format!("扫码登录失败 (code {code}): {message}")),
                };
            }
            Err(err) => {
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some(err.message),
                };
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_http {
    use std::collections::HashMap;
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    #[derive(Debug, Clone)]
    pub struct MockRequest {
        pub method: String,
        pub path: String,
        pub raw_query: String,
        pub headers: HashMap<String, String>,
        pub body: Vec<u8>,
    }

    impl MockRequest {
        pub fn query_params(&self) -> HashMap<String, String> {
            parse_urlencoded(&self.raw_query)
        }

        pub fn form_params(&self) -> HashMap<String, String> {
            let body_str = String::from_utf8_lossy(&self.body);
            parse_urlencoded(&body_str)
        }

        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .get(&name.to_ascii_lowercase())
                .map(String::as_str)
        }
    }

    #[derive(Debug, Clone)]
    pub struct MockResponse {
        pub status: u16,
        pub body: Vec<u8>,
        pub content_type: String,
    }

    impl MockResponse {
        pub fn json(value: &serde_json::Value) -> Self {
            Self {
                status: 200,
                body: serde_json::to_vec(value).unwrap(),
                content_type: "application/json".to_string(),
            }
        }

        pub fn status_json(status: u16, value: &serde_json::Value) -> Self {
            Self {
                status,
                body: serde_json::to_vec(value).unwrap(),
                content_type: "application/json".to_string(),
            }
        }

        pub fn text(status: u16, body: impl Into<String>) -> Self {
            Self {
                status,
                body: body.into().into_bytes(),
                content_type: "text/plain".to_string(),
            }
        }
    }

    pub fn parse_urlencoded(input: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for pair in input.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            let k = urlencoding::decode(&raw_k.replace('+', " "))
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| raw_k.to_string());
            let v = urlencoding::decode(&raw_v.replace('+', " "))
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| raw_v.to_string());
            map.insert(k, v);
        }
        map
    }

    pub fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build test reqwest client")
    }

    pub async fn spawn_mock_server<F>(handler: F) -> (String, JoinHandle<()>)
    where
        F: Fn(MockRequest) -> MockResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);

        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        match stream.read(&mut tmp).await {
                            Ok(0) => return,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if let Some(pos) =
                                    buf.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    break pos + 4;
                                }
                            }
                            Err(_) => return,
                        }
                    };

                    let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                    let mut lines = header_text.split("\r\n");
                    let request_line = lines.next().unwrap_or_default();
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let target = parts.next().unwrap_or("/");
                    let (path, raw_query) = match target.split_once('?') {
                        Some((p, q)) => (p.to_string(), q.to_string()),
                        None => (target.to_string(), String::new()),
                    };

                    let mut headers = HashMap::new();
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }

                    let content_length = headers
                        .get("content-length")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);

                    let mut body = buf[header_end..].to_vec();
                    if body.len() < content_length {
                        let remaining = content_length - body.len();
                        let start = body.len();
                        body.resize(content_length, 0);
                        if stream.read_exact(&mut body[start..start + remaining]).await.is_err() {
                            return;
                        }
                    } else if body.len() > content_length {
                        body.truncate(content_length);
                    }

                    let req = MockRequest {
                        method,
                        path,
                        raw_query,
                        headers,
                        body,
                    };
                    let resp = handler(req);
                    let reason = match resp.status {
                        200 => "OK",
                        400 => "Bad Request",
                        403 => "Forbidden",
                        404 => "Not Found",
                        429 => "Too Many Requests",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };
                    let head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp.status,
                        reason,
                        resp.content_type,
                        resp.body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&resp.body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        (format!("http://{addr}"), task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    use test_http::{spawn_mock_server, test_client, MockResponse};

    fn verify_bilitv_signature(raw_body_or_query: &str) -> bool {
        let Some((base, sign_val)) = raw_body_or_query.rsplit_once("&sign=") else {
            return false;
        };
        let expected = md5_hex(format!("{base}{BILITV_APPSEC}").as_bytes());
        expected == sign_val
    }

    #[tokio::test]
    async fn bilitv_sign_and_qr_poll_persists_access_token_and_cookies() {
        // 1. Verify BiliTV MD5 signature sorts keys deterministically regardless of input order.
        let (signed_a, sig_a) = sign_bilitv_query(
            &[
                ("ts", "1700000000"),
                ("local_id", "0"),
                ("appkey", BILITV_APPKEY),
            ],
            BILITV_APPSEC,
        );
        let (signed_b, sig_b) = sign_bilitv_query(
            &[
                ("appkey", BILITV_APPKEY),
                ("local_id", "0"),
                ("ts", "1700000000"),
            ],
            BILITV_APPSEC,
        );
        assert_eq!(signed_a, signed_b);
        assert_eq!(sig_a, sig_b);
        let expected_sig = md5_hex(
            format!("appkey={BILITV_APPKEY}&local_id=0&ts=1700000000{BILITV_APPSEC}").as_bytes(),
        );
        assert_eq!(sig_a, expected_sig);
        assert_eq!(
            signed_a,
            format!("appkey={BILITV_APPKEY}&local_id=0&ts=1700000000&sign={expected_sig}")
        );

        // 2. Spin up local mock passport + nav HTTP server.
        let poll_calls = Arc::new(AtomicUsize::new(0));
        let poll_calls_srv = Arc::clone(&poll_calls);

        let (base_url, server) = spawn_mock_server(move |req| {
            let body_str = String::from_utf8_lossy(&req.body).into_owned();
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/x/passport-tv-login/qrcode/auth_code") => {
                    assert!(
                        verify_bilitv_signature(&body_str),
                        "invalid auth_code signature: {body_str}"
                    );
                    let form = req.form_params();
                    assert_eq!(form.get("appkey").map(String::as_str), Some(BILITV_APPKEY));
                    assert_eq!(form.get("local_id").map(String::as_str), Some("0"));
                    assert!(form.contains_key("ts"));
                    MockResponse::json(&json!({
                        "code": 0,
                        "message": "0",
                        "data": {
                            "auth_code": "tv_auth_code_999",
                            "url": "https://passport.bilibili.com/h5-app/passport/login/scan?auth_code=tv_auth_code_999"
                        }
                    }))
                }
                ("POST", "/x/passport-tv-login/qrcode/poll") => {
                    assert!(
                        verify_bilitv_signature(&body_str),
                        "invalid poll signature: {body_str}"
                    );
                    let form = req.form_params();
                    assert_eq!(
                        form.get("auth_code").map(String::as_str),
                        Some("tv_auth_code_999")
                    );
                    let n = poll_calls_srv.fetch_add(1, Ordering::SeqCst) + 1;
                    match n {
                        1 => MockResponse::json(&json!({
                            "code": 86039,
                            "message": "二维码尚未确认",
                            "data": null
                        })),
                        2 => MockResponse::json(&json!({
                            "code": 86090,
                            "message": "二维码已扫码未确认",
                            "data": null
                        })),
                        _ => MockResponse::json(&json!({
                            "code": 0,
                            "message": "0",
                            "data": {
                                "token_info": {
                                    "mid": 88481234,
                                    "access_token": "bili_access_token_xyz",
                                    "refresh_token": "bili_refresh_token_abc",
                                    "expires_in": 2592000
                                },
                                "cookie_info": {
                                    "cookies": [
                                        { "name": "SESSDATA", "value": "sess_val_001" },
                                        { "name": "bili_jct", "value": "csrf_val_002" },
                                        { "name": "DedeUserID", "value": "88481234" },
                                        { "name": "DedeUserID__ckMd5", "value": "ckmd5_003" }
                                    ]
                                },
                                "sso": []
                            }
                        })),
                    }
                }
                ("GET", "/x/web-interface/nav") => {
                    let cookie = req.header("cookie").unwrap_or("");
                    assert!(cookie.contains("SESSDATA=sess_val_001"), "cookie={cookie}");
                    assert!(cookie.contains("bili_jct=csrf_val_002"), "cookie={cookie}");
                    MockResponse::json(&json!({
                        "code": 0,
                        "message": "0",
                        "data": {
                            "isLogin": true,
                            "mid": 88481234,
                            "uname": "绝地吃鸡UP主"
                        }
                    }))
                }
                _ => MockResponse::text(404, "not found"),
            }
        })
        .await;

        let data_tmp = tempfile::tempdir().unwrap();
        let secret_tmp = tempfile::tempdir().unwrap();
        let env = PluginEnv {
            data_dir: data_tmp.path().to_path_buf(),
            secret_dir: secret_tmp.path().to_path_buf(),
            ffmpeg_bin: None,
        };

        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let client = test_client();
        let endpoints = BiliEndpoints::mock(base_url);

        let result = login_with_qr(
            &client,
            &endpoints,
            &env,
            CancellationToken::new(),
            Duration::from_millis(10),
            Duration::from_secs(5),
            move |evt| events_cb.lock().unwrap().push(evt),
        )
        .await;

        assert_eq!(
            result,
            PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some("绝地吃鸡UP主".to_string()),
                message: Some("绑定成功".to_string()),
            }
        );
        assert_eq!(poll_calls.load(Ordering::SeqCst), 3);

        // Verify emitted QR & status progression.
        let emitted = events.lock().unwrap().clone();
        assert!(emitted.iter().any(|e| matches!(e, PluginEvent::Qr { qr_content, .. } if qr_content.contains("tv_auth_code_999"))));
        let statuses: Vec<String> = emitted
            .iter()
            .filter_map(|e| match e {
                PluginEvent::QrStatus { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, vec!["waiting", "scanned", "confirmed"]);

        // Verify credential persisted strictly in secret_dir/credential.json (never data_dir).
        let cred_file = secret_tmp.path().join("credential.json");
        assert!(cred_file.is_file());
        assert!(!data_tmp.path().join("credential.json").exists());

        let saved = load_credential(&env).unwrap().expect("credential saved");
        assert_eq!(saved.access_token, "bili_access_token_xyz");
        assert_eq!(saved.refresh_token, "bili_refresh_token_abc");
        assert_eq!(saved.sessdata, "sess_val_001");
        assert_eq!(saved.bili_jct, "csrf_val_002");
        assert_eq!(saved.dede_user_id, "88481234");
        assert_eq!(saved.account_name.as_deref(), Some("绝地吃鸡UP主"));

        // Verify Debug redacts secrets.
        let dbg = format!("{saved:?}");
        assert!(!dbg.contains("bili_access_token_xyz"));
        assert!(!dbg.contains("sess_val_001"));
        assert!(!dbg.contains("csrf_val_002"));

        // Verify settings stored in data_dir survive logout credential deletion.
        save_settings(
            &env,
            &BiliSettings {
                tid: "65".to_string(),
                tag: "PUBG,网游".to_string(),
                upcdn: "bda2".to_string(),
                submit_api: "app".to_string(),
                auto_cover: false,
            },
        )
        .unwrap();
        delete_credential(&env).unwrap();
        assert!(load_credential(&env).unwrap().is_none());
        let kept = load_settings(&env).unwrap();
        assert_eq!(kept.tid, "65");
        assert_eq!(kept.upcdn, "bda2");

        server.abort();
    }

    #[tokio::test]
    async fn qr_poll_handles_expired_code_86038() {
        let (base_url, server) = spawn_mock_server(|req| match req.path.as_str() {
            "/x/passport-tv-login/qrcode/auth_code" => MockResponse::json(&json!({
                "code": 0,
                "data": { "auth_code": "exp_code", "url": "https://passport.bilibili.com/qr" }
            })),
            "/x/passport-tv-login/qrcode/poll" => MockResponse::json(&json!({
                "code": 86038,
                "message": "二维码已失效"
            })),
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let data_tmp = tempfile::tempdir().unwrap();
        let secret_tmp = tempfile::tempdir().unwrap();
        let env = PluginEnv {
            data_dir: data_tmp.path().to_path_buf(),
            secret_dir: secret_tmp.path().to_path_buf(),
            ffmpeg_bin: None,
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        let res = login_with_qr(
            &test_client(),
            &BiliEndpoints::mock(base_url),
            &env,
            CancellationToken::new(),
            Duration::from_millis(5),
            Duration::from_secs(5),
            move |evt| events_cb.lock().unwrap().push(evt),
        )
        .await;

        assert!(matches!(res, PluginEvent::AuthResult { logged_in: false, .. }));
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PluginEvent::QrStatus { status, .. } if status == "expired")));
        assert!(load_credential(&env).unwrap().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn login_with_qr_cancels_promptly_during_auth_code_and_nav() {
        use tokio::io::AsyncReadExt;

        // 1. Stalled /auth_code server (never responds): cancelling must exit quickly (< 1s).
        let stall_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let stall_server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut stream, _)) = stall_listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf).await;
                held.push(stream);
            }
        });

        let data_tmp = tempfile::tempdir().unwrap();
        let secret_tmp = tempfile::tempdir().unwrap();
        let env = PluginEnv {
            data_dir: data_tmp.path().to_path_buf(),
            secret_dir: secret_tmp.path().to_path_buf(),
            ffmpeg_bin: None,
        };

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            cancel_trigger.cancel();
        });

        let started = Instant::now();
        let res = login_with_qr(
            &test_client(),
            &BiliEndpoints::mock(format!("http://{stall_addr}")),
            &env,
            cancel,
            Duration::from_millis(10),
            Duration::from_secs(10),
            |_| {},
        )
        .await;
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "cancel during auth_code took {:?}",
            started.elapsed()
        );
        assert!(matches!(
            res,
            PluginEvent::AuthResult {
                logged_in: false,
                ..
            }
        ));

        // 2. Fast passport + stalled api_base (/x/web-interface/nav): cancelling exits promptly.
        let (passport_base, passport_server) = spawn_mock_server(|req| match req.path.as_str() {
            "/x/passport-tv-login/qrcode/auth_code" => MockResponse::json(&json!({
                "code": 0,
                "data": { "auth_code": "nav_stall_code", "url": "https://passport.bilibili.com/qr" }
            })),
            "/x/passport-tv-login/qrcode/poll" => MockResponse::json(&json!({
                "code": 0,
                "data": {
                    "token_info": { "mid": 77, "access_token": "tok_77", "refresh_token": "ref", "expires_in": 3600 },
                    "cookie_info": {
                        "cookies": [
                            { "name": "SESSDATA", "value": "sess_77" },
                            { "name": "bili_jct", "value": "jct_77" }
                        ]
                    }
                }
            })),
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let cancel2 = CancellationToken::new();
        let cancel2_trigger = cancel2.clone();
        let endpoints2 = BiliEndpoints {
            passport_base,
            api_base: format!("http://{stall_addr}"),
            member_base: format!("http://{stall_addr}"),
        };

        let started2 = Instant::now();
        let res2 = login_with_qr(
            &test_client(),
            &endpoints2,
            &env,
            cancel2,
            Duration::from_millis(5),
            Duration::from_secs(10),
            move |evt| {
                if matches!(evt, PluginEvent::QrStatus { ref status, .. } if status == "confirmed")
                {
                    let c = cancel2_trigger.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        c.cancel();
                    });
                }
            },
        )
        .await;
        assert!(
            started2.elapsed() < Duration::from_secs(1),
            "cancel during nav lookup took {:?}",
            started2.elapsed()
        );
        assert!(matches!(
            res2,
            PluginEvent::AuthResult {
                logged_in: false,
                ..
            }
        ));

        stall_server.abort();
        passport_server.abort();
    }

    /// Live smoke test validating a real saved `credential.json` against `api.bilibili.com`.
    /// Run manually before release:
    /// `BILI_TEST_CRED_PATH=/path/to/credential.json cargo test -p bilibili-uploader live_bilibili_nav_check -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "requires live BILI_TEST_CRED_PATH credential file and network access"]
    async fn live_bilibili_nav_check() {
        let cred_path = std::env::var("BILI_TEST_CRED_PATH")
            .expect("set BILI_TEST_CRED_PATH to a valid BiliCredential JSON file");
        let raw = std::fs::read_to_string(&cred_path).expect("read BILI_TEST_CRED_PATH");
        let cred: BiliCredential = serde_json::from_str(&raw).expect("parse BiliCredential JSON");

        let client = reqwest::Client::builder().build().unwrap();
        let nav = fetch_nav_nickname(&client, &BiliEndpoints::default(), &cred)
            .await
            .expect("nav check network call");
        assert!(
            nav.logged_in,
            "expected live credential to be logged in, got: {nav:?}"
        );
        println!("Live Bilibili account verified: {:?}", nav.uname);
    }
}
