//! 115 Netdisk protocol client matching `SheltonZhu/115driver`.
//!
//! Covers:
//! - Strict dual-directory persistence (`data_dir/settings.json` vs `secret_dir/credential.json`)
//! - QR code login (`alipaymini`/`wechatmini`/`qandroid`/`tv`/`web`) & Cookie fallback verification
//! - `uploadinfo` (`POST` with automatic `GET` fallback on HTTP 405)
//! - Subfolder resolution & creation (`webapi.115.com/files` & `/files/add`)
//! - Streaming SHA1 (`fileid` + 128 KiB `preid`) & range SHA1 (`sign_check`)
//! - `ec115`-encrypted `initupload.php` v4.0 (`status == 7` retry, `status == 2` rapid hit,
//!   `status == 1` OSS handoff)
//! - STS token fetch (`gettoken.php`) & Aliyun OSS V1 signed Multipart Upload

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Utc;
use md5::{Digest as Md5Digest, Md5};
use reqwest::header::{CONTENT_TYPE, COOKIE, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::Sha1;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio_util::sync::CancellationToken;

use pubgautorec_plugin_sdk::{
    read_json_optional, write_json_atomic, PluginEnv, PluginEvent, PluginRequest,
};

use crate::ec115::{self, EcdhCipher};
use crate::oss::{self, OssCredentials, OssError, OssUploadParams};

pub const UA_115_BROWSER: &str = "Mozilla/5.0 115Browser/27.0.5.7";
pub const APP_VERSION: &str = "27.0.5.7";
pub const MD5_SALT: &str = "Qclm8MGWUv59TnrR0XPg";
pub const HASH_PRE_SIZE: u64 = 128 * 1024;
const HASH_BUF_SIZE: usize = 64 * 1024;
const HASH_PROGRESS_MIN_BYTES: u64 = 512 * 1024;
const HASH_PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(200);
const QR_LOGIN_TIMEOUT: Duration = Duration::from_secs(165);
const MAX_INIT_UPLOAD_ATTEMPTS: usize = 5;

const SETTINGS_FILE: &str = "settings.json";
const CREDENTIAL_FILE: &str = "credential.json";
const ALLOWED_LOGIN_APPS: &[&str] = &[
    "alipaymini",
    "wechatmini",
    "qandroid",
    "tv",
    "web",
    "android",
    "ios",
];

#[derive(Debug, Clone)]
pub struct Pan115Endpoints {
    pub qrcode_token: String,
    pub qrcode_status: String,
    pub qrcode_login_base: String,
    pub user_info: String,
    pub upload_info: String,
    pub upload_init: String,
    pub oss_token: String,
    pub file_list: String,
    pub dir_add: String,
    pub oss_endpoint: String,
    pub ec115_remote_pubkey: [u8; 56],
    pub oss_part_size: u64,
    pub qr_poll_interval: Duration,
}

impl Default for Pan115Endpoints {
    fn default() -> Self {
        Self {
            qrcode_token: "https://qrcodeapi.115.com/api/1.0/web/1.0/token".to_string(),
            qrcode_status: "https://qrcodeapi.115.com/get/status/".to_string(),
            qrcode_login_base: "https://passportapi.115.com/app/1.0".to_string(),
            user_info: "https://my.115.com/?ct=ajax&ac=nav".to_string(),
            upload_info: "https://proapi.115.com/app/uploadinfo".to_string(),
            upload_init: "https://uplb.115.com/4.0/initupload.php".to_string(),
            oss_token: "https://uplb.115.com/3.0/gettoken.php".to_string(),
            file_list: "https://webapi.115.com/files".to_string(),
            dir_add: "https://webapi.115.com/files/add".to_string(),
            oss_endpoint: oss::DEFAULT_OSS_ENDPOINT.to_string(),
            ec115_remote_pubkey: ec115::REMOTE_PUB_KEY,
            oss_part_size: oss::DEFAULT_PART_SIZE,
            qr_poll_interval: Duration::from_secs(1),
        }
    }
}

/// Non-secret user preferences stored strictly in `PUBGAUTOREC_PLUGIN_DATA_DIR/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pan115Settings {
    pub login_app: String,
    pub target_cid: String,
    pub subfolder_name: String,
}

impl Default for Pan115Settings {
    fn default() -> Self {
        Self {
            login_app: "alipaymini".to_string(),
            target_cid: "0".to_string(),
            subfolder_name: String::new(),
        }
    }
}

/// Sensitive 115 session cookies stored strictly in `PUBGAUTOREC_PLUGIN_SECRET_DIR/credential.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pan115Credential {
    #[serde(rename = "UID")]
    pub uid: String,
    #[serde(rename = "CID")]
    pub cid: String,
    #[serde(rename = "SEID")]
    pub seid: String,
    #[serde(rename = "KID", default)]
    pub kid: String,
}

impl Pan115Credential {
    /// Parses a `UID=...; CID=...; SEID=...; KID=...` cookie header string.
    pub fn from_cookie_str(raw: &str) -> Result<Self, Pan115Error> {
        let mut uid = String::new();
        let mut cid = String::new();
        let mut seid = String::new();
        let mut kid = String::new();

        for part in raw.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                return Err(Pan115Error::InvalidInput(
                    "Cookie 格式无效，应包含 UID=...; CID=...; SEID=...; KID=...".to_string(),
                ));
            };
            let val = v.trim().to_string();
            match k.trim().to_ascii_uppercase().as_str() {
                "UID" => uid = val,
                "CID" => cid = val,
                "SEID" => seid = val,
                "KID" => kid = val,
                _ => {}
            }
        }

        if uid.is_empty() || cid.is_empty() || seid.is_empty() {
            return Err(Pan115Error::InvalidInput(
                "Cookie 缺少必要字段（必须包含 UID、CID、SEID）".to_string(),
            ));
        }

        Ok(Self {
            uid,
            cid,
            seid,
            kid,
        })
    }

    pub fn to_cookie_header(&self) -> String {
        if self.kid.is_empty() {
            format!("UID={}; CID={}; SEID={}", self.uid, self.cid, self.seid)
        } else {
            format!(
                "UID={}; CID={}; SEID={}; KID={}",
                self.uid, self.cid, self.seid, self.kid
            )
        }
    }
}

#[derive(Debug, Clone)]
pub struct QrCodeSession {
    pub uid: String,
    pub time: i64,
    pub sign: String,
    pub qrcode: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrPollState {
    Waiting,
    Scanned,
    Confirmed,
    Expired,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct QrLoginResult {
    pub credential: Pan115Credential,
    pub user_id: i64,
    pub user_name: String,
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub user_id: i64,
    pub user_name: String,
}

impl UserInfo {
    pub fn display_name(&self) -> String {
        if !self.user_name.trim().is_empty() {
            self.user_name.trim().to_string()
        } else if self.user_id > 0 {
            format!("115用户_{}", self.user_id)
        } else {
            "115用户".to_string()
        }
    }
}

#[derive(Debug, Clone)]
pub struct UploadInfo {
    pub user_id: i64,
    pub userkey: String,
    pub size_limit: u64,
    pub upload_allowed: bool,
    pub upload_allowed_msg: String,
}

#[derive(Debug, Clone)]
pub struct FileDigest {
    pub size: u64,
    pub pre_id: String,
    pub file_id: String,
}

#[derive(Debug, Clone)]
pub enum InitUploadOutcome {
    RapidHit {
        #[allow(dead_code)]
        pick_code: Option<String>,
        #[allow(dead_code)]
        target: String,
    },
    NeedOss {
        bucket: String,
        object: String,
        callback: String,
        callback_var: String,
    },
}

#[derive(Debug)]
pub enum Pan115Error {
    AuthRequired(String),
    RateLimited(String),
    RiskControl(String),
    Network(String),
    Cancelled,
    InvalidInput(String),
    Other(String),
}

impl Pan115Error {
    pub fn error_code(&self) -> &'static str {
        match self {
            Pan115Error::AuthRequired(_) => "auth_required",
            Pan115Error::RateLimited(_) => "rate_limited",
            Pan115Error::RiskControl(_) => "risk_control",
            Pan115Error::Network(_) => "network",
            Pan115Error::Cancelled => "cancelled",
            Pan115Error::InvalidInput(_) => "invalid_input",
            Pan115Error::Other(_) => "unknown",
        }
    }

    pub fn to_plugin_event(&self) -> PluginEvent {
        PluginEvent::Error {
            code: self.error_code().to_string(),
            message: self.to_string(),
        }
    }
}

impl std::fmt::Display for Pan115Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pan115Error::AuthRequired(m) => write!(f, "{m}"),
            Pan115Error::RateLimited(m) => write!(f, "{m}"),
            Pan115Error::RiskControl(m) => write!(f, "{m}"),
            Pan115Error::Network(m) => write!(f, "{m}"),
            Pan115Error::Cancelled => write!(f, "操作已取消"),
            Pan115Error::InvalidInput(m) => write!(f, "{m}"),
            Pan115Error::Other(m) => write!(f, "{m}"),
        }
    }
}

impl From<OssError> for Pan115Error {
    fn from(value: OssError) -> Self {
        match value {
            OssError::Cancelled => Pan115Error::Cancelled,
            OssError::Auth(m) => Pan115Error::AuthRequired(m),
            OssError::Network(m) => Pan115Error::Network(m),
            OssError::Protocol(m) => Pan115Error::Other(m),
        }
    }
}

pub fn settings_path(env: &PluginEnv) -> PathBuf {
    env.data_dir.join(SETTINGS_FILE)
}

pub fn credential_path(env: &PluginEnv) -> PathBuf {
    env.secret_dir.join(CREDENTIAL_FILE)
}

pub fn load_settings(env: &PluginEnv) -> Pan115Settings {
    read_json_optional::<Pan115Settings>(&settings_path(env))
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub fn save_settings(env: &PluginEnv, settings: &Pan115Settings) -> Result<(), Pan115Error> {
    write_json_atomic(&settings_path(env), settings).map_err(Pan115Error::Other)
}

pub fn load_credential(env: &PluginEnv) -> Result<Option<Pan115Credential>, Pan115Error> {
    read_json_optional::<Pan115Credential>(&credential_path(env)).map_err(Pan115Error::Other)
}

pub fn save_credential(env: &PluginEnv, cred: &Pan115Credential) -> Result<(), Pan115Error> {
    write_json_atomic(&credential_path(env), cred).map_err(Pan115Error::Other)
}

pub fn clear_credential(env: &PluginEnv) -> Result<(), Pan115Error> {
    let path = credential_path(env);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Pan115Error::Other(format!(
            "删除凭证文件 {} 失败: {e}",
            path.display()
        ))),
    }
}

/// Computes 115 upload v4.0 `sig` matching `SheltonZhu/115driver` `GenerateSignature`:
/// `UPPER(SHA1(userkey + lower(SHA1(userid + fileid + target + "0")) + "000000"))`.
pub fn generate_signature(user_id: i64, userkey: &str, file_id: &str, target: &str) -> String {
    let inner_input = format!("{user_id}{file_id}{target}0");
    let inner_hex = hex_lower(&Sha1::digest(inner_input.as_bytes()));
    let outer_input = format!("{userkey}{inner_hex}000000");
    hex_upper(&Sha1::digest(outer_input.as_bytes()))
}

/// Computes 115 upload v4.0 `token` matching `SheltonZhu/115driver` `GenerateToken`:
/// `lower(MD5(md5Salt + fileid + filesize + signKey + signVal + userid + timestamp + lower(MD5(userid)) + appVer))`.
pub fn generate_token(
    user_id: i64,
    file_id: &str,
    _pre_id: &str,
    timestamp: &str,
    file_size: &str,
    sign_key: &str,
    sign_val: &str,
) -> String {
    generate_token_with_appver(
        user_id,
        file_id,
        timestamp,
        file_size,
        sign_key,
        sign_val,
        APP_VERSION,
    )
}

pub fn generate_token_with_appver(
    user_id: i64,
    file_id: &str,
    timestamp: &str,
    file_size: &str,
    sign_key: &str,
    sign_val: &str,
    app_ver: &str,
) -> String {
    let uid_str = user_id.to_string();
    let uid_md5 = hex_lower(&Md5::digest(uid_str.as_bytes()));
    let payload =
        format!("{MD5_SALT}{file_id}{file_size}{sign_key}{sign_val}{uid_str}{timestamp}{uid_md5}{app_ver}");
    hex_lower(&Md5::digest(payload.as_bytes()))
}

/// Computes streaming full-file uppercase SHA1 (`file_id`) and first-128KiB uppercase SHA1 (`pre_id`).
pub async fn compute_file_digest<F>(
    file_path: &Path,
    cancel: &CancellationToken,
    mut on_progress: F,
) -> Result<FileDigest, Pan115Error>
where
    F: FnMut(u64, u64, u64),
{
    let meta = tokio::fs::metadata(file_path).await.map_err(|e| {
        Pan115Error::InvalidInput(format!("无法读取本地文件 {}: {e}", file_path.display()))
    })?;
    let total_size = meta.len();

    let mut file = File::open(file_path).await.map_err(|e| {
        Pan115Error::InvalidInput(format!("无法打开本地文件 {}: {e}", file_path.display()))
    })?;

    let mut hasher = Sha1::new();
    let mut pre_id: Option<String> = None;
    let mut hashed: u64 = 0;
    let mut buf = vec![0u8; HASH_BUF_SIZE];

    let started = Instant::now();
    let mut last_emit_at = started;
    let mut last_emit_bytes: u64 = 0;

    on_progress(0, total_size, 0);

    loop {
        if cancel.is_cancelled() {
            return Err(Pan115Error::Cancelled);
        }

        let max_read = if pre_id.is_none() && hashed < HASH_PRE_SIZE {
            ((HASH_PRE_SIZE - hashed) as usize).min(buf.len())
        } else {
            buf.len()
        };

        let n = file.read(&mut buf[..max_read]).await.map_err(|e| {
            Pan115Error::Other(format!("计算 SHA1 时读取文件失败: {e}"))
        })?;
        if n == 0 {
            break;
        }

        hasher.update(&buf[..n]);
        hashed += n as u64;

        if pre_id.is_none() && hashed >= HASH_PRE_SIZE {
            pre_id = Some(hex_upper(&hasher.clone().finalize()));
        }

        let now = Instant::now();
        if hashed.saturating_sub(last_emit_bytes) >= HASH_PROGRESS_MIN_BYTES
            || now.duration_since(last_emit_at) >= HASH_PROGRESS_MIN_INTERVAL
        {
            last_emit_at = now;
            last_emit_bytes = hashed;
            let secs = started.elapsed().as_secs_f64();
            let speed_bps = if secs > 0.001 {
                (hashed as f64 / secs) as u64
            } else {
                0
            };
            on_progress(hashed, total_size, speed_bps);
        }
    }

    let file_id = hex_upper(&hasher.finalize());
    let final_pre_id = pre_id.unwrap_or_else(|| file_id.clone());

    let secs = started.elapsed().as_secs_f64();
    let speed_bps = if secs > 0.001 {
        (hashed as f64 / secs) as u64
    } else {
        0
    };
    on_progress(hashed, total_size, speed_bps);

    Ok(FileDigest {
        size: hashed,
        pre_id: final_pre_id,
        file_id,
    })
}

/// Computes uppercase SHA1 of inclusive byte range `"start-end"` (matching `115driver` `UploadDigestRange`).
pub async fn compute_range_sha1(file_path: &Path, range_spec: &str) -> Result<String, Pan115Error> {
    let (start_s, end_s) = range_spec.trim().split_once('-').ok_or_else(|| {
        Pan115Error::Other(format!("115 返回的 sign_check 区间格式无效: {range_spec}"))
    })?;
    let start: u64 = start_s.trim().parse().map_err(|_| {
        Pan115Error::Other(format!("sign_check 起始偏移无效: {range_spec}"))
    })?;
    let end: u64 = end_s.trim().parse().map_err(|_| {
        Pan115Error::Other(format!("sign_check 结束偏移无效: {range_spec}"))
    })?;
    if end < start {
        return Err(Pan115Error::Other(format!(
            "sign_check 区间非法: {range_spec}"
        )));
    }
    let mut remaining = end - start + 1;

    let mut file = File::open(file_path).await.map_err(|e| {
        Pan115Error::Other(format!("二次校验打开文件失败: {e}"))
    })?;
    file.seek(SeekFrom::Start(start)).await.map_err(|e| {
        Pan115Error::Other(format!("二次校验定位文件偏移失败: {e}"))
    })?;

    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 32 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = file.read(&mut buf[..to_read]).await.map_err(|e| {
            Pan115Error::Other(format!("二次校验读取文件失败: {e}"))
        })?;
        if n == 0 {
            return Err(Pan115Error::Other(format!(
                "二次校验遇到意外 EOF（区间 {range_spec}）"
            )));
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }

    Ok(hex_upper(&hasher.finalize()))
}

pub struct Pan115Client {
    http: Client,
    endpoints: Pan115Endpoints,
}

impl Pan115Client {
    pub fn new(endpoints: Pan115Endpoints) -> Result<Self, Pan115Error> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| Pan115Error::Network(format!("初始化 HTTP 客户端失败: {e}")))?;
        Ok(Self { http, endpoints })
    }

    /// Starts a 115 QR login session (`GET qrcodeapi.115.com/api/1.0/web/1.0/token`).
    pub async fn qr_start(&self) -> Result<QrCodeSession, Pan115Error> {
        let resp = self
            .http
            .get(&self.endpoints.qrcode_token)
            .header(USER_AGENT, UA_115_BROWSER)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("获取 115 登录二维码失败: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取二维码响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("获取二维码", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析二维码 JSON 失败: {e}")))?;
        if val_as_i64(json.get("state")).unwrap_or(0) != 1 {
            return Err(map_115_api_error(&json, "获取 115 二维码失败"));
        }
        let data = json
            .get("data")
            .ok_or_else(|| Pan115Error::Other("二维码响应缺少 data 字段".to_string()))?;

        let uid = val_as_string(data.get("uid")).unwrap_or_default();
        let sign = val_as_string(data.get("sign")).unwrap_or_default();
        let qrcode = val_as_string(data.get("qrcode")).unwrap_or_default();
        let time = val_as_i64(data.get("time")).unwrap_or(0);

        if uid.is_empty() || qrcode.is_empty() {
            return Err(Pan115Error::Other(
                "115 二维码响应缺少 uid 或 qrcode 内容".to_string(),
            ));
        }

        Ok(QrCodeSession {
            uid,
            time,
            sign,
            qrcode,
        })
    }

    /// Polls QR code status (`GET qrcodeapi.115.com/get/status/`).
    pub async fn qr_poll(
        &self,
        session: &QrCodeSession,
        cancel: &CancellationToken,
    ) -> Result<QrPollState, Pan115Error> {
        let now_sec = Utc::now().timestamp().to_string();
        let time_str = session.time.to_string();
        let req = self
            .http
            .get(&self.endpoints.qrcode_status)
            .header(USER_AGENT, UA_115_BROWSER)
            .query(&[
                ("uid", session.uid.as_str()),
                ("time", time_str.as_str()),
                ("sign", session.sign.as_str()),
                ("_", now_sec.as_str()),
            ])
            .timeout(Duration::from_secs(35));

        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(Pan115Error::Cancelled),
            res = req.send() => {
                match res {
                    Ok(r) => r,
                    Err(e) if e.is_timeout() => return Ok(QrPollState::Waiting),
                    Err(e) => return Err(Pan115Error::Network(format!("轮询扫码状态失败: {e}"))),
                }
            }
        };

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取扫码状态响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("轮询扫码状态", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析扫码状态 JSON 失败: {e}")))?;

        let code = val_as_i64(json.get("code")).unwrap_or(0);
        if code == 40_199_002 {
            return Ok(QrPollState::Expired);
        }
        if val_as_i64(json.get("state")).unwrap_or(0) != 1 {
            return Err(map_115_api_error(&json, "轮询 115 扫码状态失败"));
        }

        let Some(data) = json.get("data").filter(|d| d.is_object()) else {
            return Ok(QrPollState::Waiting);
        };
        let qr_status = val_as_i64(data.get("status")).unwrap_or(0);
        Ok(match qr_status {
            0 => QrPollState::Waiting,
            1 => QrPollState::Scanned,
            2 => QrPollState::Confirmed,
            -1 => QrPollState::Expired,
            -2 => QrPollState::Cancelled,
            _ => QrPollState::Waiting,
        })
    }

    /// Exchanges a confirmed QR session for 115 cookies under the chosen `login_app` terminal.
    pub async fn qr_login_with_app(
        &self,
        session: &QrCodeSession,
        login_app: &str,
    ) -> Result<QrLoginResult, Pan115Error> {
        let app = normalize_login_app(login_app);
        let url = format!(
            "{}/{}/1.0/login/qrcode",
            self.endpoints.qrcode_login_base.trim_end_matches('/'),
            app
        );
        let form = format!(
            "account={}&app={}",
            urlencoding::encode(&session.uid),
            urlencoding::encode(app)
        );

        let resp = self
            .http
            .post(&url)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("换取 115 登录凭证失败: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取登录响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("二维码登录", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析登录 JSON 失败: {e}")))?;
        if val_as_i64(json.get("state")).unwrap_or(0) != 1 {
            return Err(map_115_api_error(&json, "115 二维码换取凭证失败"));
        }

        let data = json
            .get("data")
            .ok_or_else(|| Pan115Error::Other("登录响应缺少 data 字段".to_string()))?;
        let cookie_obj = data
            .get("cookie")
            .ok_or_else(|| Pan115Error::Other("登录响应缺少 cookie 字段".to_string()))?;

        let uid = val_as_string(cookie_obj.get("UID")).unwrap_or_default();
        let cid = val_as_string(cookie_obj.get("CID")).unwrap_or_default();
        let seid = val_as_string(cookie_obj.get("SEID")).unwrap_or_default();
        let kid = val_as_string(cookie_obj.get("KID")).unwrap_or_default();
        if uid.is_empty() || cid.is_empty() || seid.is_empty() {
            return Err(Pan115Error::AuthRequired(
                "115 登录响应未返回完整的 UID/CID/SEID Cookie".to_string(),
            ));
        }

        let user_id = val_as_i64(data.get("user_id")).unwrap_or(0);
        let user_name = val_as_string(data.get("user_name")).unwrap_or_default();

        Ok(QrLoginResult {
            credential: Pan115Credential {
                uid,
                cid,
                seid,
                kid,
            },
            user_id,
            user_name,
        })
    }

    /// Validates a 115 cookie via `GET my.115.com/?ct=ajax&ac=nav` and retrieves user info.
    pub async fn verify_cookie(&self, cred: &Pan115Credential) -> Result<UserInfo, Pan115Error> {
        let now_sec = Utc::now().timestamp().to_string();
        let resp = self
            .http
            .get(&self.endpoints.user_info)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(COOKIE, cred.to_cookie_header())
            .query(&[("_", now_sec.as_str())])
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("校验 115 登录态网络错误: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取用户信息响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("校验登录态", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析用户信息 JSON 失败: {e}")))?;
        if !val_as_bool(json.get("state")).unwrap_or(false) {
            let err = map_115_api_error(&json, "115 Cookie 已失效或未登录");
            return Err(match err {
                Pan115Error::Other(m) => Pan115Error::AuthRequired(m),
                other => other,
            });
        }

        let data = json.get("data").unwrap_or(&Value::Null);
        let user_id = val_as_i64(data.get("user_id")).unwrap_or(0);
        let user_name = val_as_string(data.get("user_name")).unwrap_or_default();

        Ok(UserInfo { user_id, user_name })
    }

    /// Fetches `user_id`, `userkey`, and size limits via `POST proapi.115.com/app/uploadinfo`
    /// with automatic fallback to `GET` if the server responds with `405 Method Not Allowed`.
    pub async fn upload_info(&self, cred: &Pan115Credential) -> Result<UploadInfo, Pan115Error> {
        let cookie_hdr = cred.to_cookie_header();
        let mut resp = self
            .http
            .post(&self.endpoints.upload_info)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(COOKIE, &cookie_hdr)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("获取 115 上传参数失败: {e}")))?;

        if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
            resp = self
                .http
                .get(&self.endpoints.upload_info)
                .header(USER_AGENT, UA_115_BROWSER)
                .header(COOKIE, &cookie_hdr)
                .timeout(Duration::from_secs(15))
                .send()
                .await
                .map_err(|e| Pan115Error::Network(format!("GET 降级获取上传参数失败: {e}")))?;
        }

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取上传参数响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("获取上传参数", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析 uploadinfo JSON 失败: {e}")))?;

        let user_id = val_as_i64(json.get("user_id")).unwrap_or(0);
        let userkey = val_as_string(json.get("userkey")).unwrap_or_default();
        let state = val_as_bool(json.get("state"));
        let errno = val_as_i64(json.get("errno"))
            .or_else(|| val_as_i64(json.get("errNo")))
            .unwrap_or(0);

        if errno == 99 || errno == 990_001 || (state == Some(false) && userkey.is_empty()) {
            return Err(Pan115Error::AuthRequired(
                "115 登录已过期，无法获取上传凭证，请重新绑定".to_string(),
            ));
        }
        if user_id <= 0 || userkey.is_empty() {
            return Err(map_115_api_error(&json, "115 uploadinfo 未返回有效 user_id/userkey"));
        }

        let size_limit = val_as_i64(json.get("size_limit")).unwrap_or(0).max(0) as u64;
        let upload_allowed = val_as_bool(json.get("upload_allowed")).unwrap_or(true);
        let upload_allowed_msg =
            val_as_string(json.get("upload_allowed_msg")).unwrap_or_default();

        Ok(UploadInfo {
            user_id,
            userkey,
            size_limit,
            upload_allowed,
            upload_allowed_msg,
        })
    }

    /// Resolves (or creates) an optional subfolder path under `parent_cid`.
    pub async fn ensure_subfolder(
        &self,
        cred: &Pan115Credential,
        parent_cid: &str,
        subfolder_name: &str,
    ) -> Result<String, Pan115Error> {
        let segments: Vec<&str> = subfolder_name
            .split(['/', '\\'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if segments.is_empty() {
            return Ok(parent_cid.to_string());
        }

        let mut current_cid = parent_cid.to_string();
        for seg in segments {
            if seg == "." || seg == ".." {
                return Err(Pan115Error::InvalidInput(format!(
                    "子目录名非法：{subfolder_name}"
                )));
            }
            if let Some(existing) = self.find_child_folder(cred, &current_cid, seg).await? {
                current_cid = existing;
                continue;
            }
            match self.create_folder(cred, &current_cid, seg).await {
                Ok(new_cid) => current_cid = new_cid,
                Err(CreateFolderOutcome::AlreadyExists) => {
                    current_cid = self
                        .find_child_folder(cred, &current_cid, seg)
                        .await?
                        .ok_or_else(|| {
                            Pan115Error::Other(format!("子目录 {seg} 已存在但无法定位 CID"))
                        })?;
                }
                Err(CreateFolderOutcome::Err(e)) => return Err(e),
            }
        }
        Ok(current_cid)
    }

    async fn find_child_folder(
        &self,
        cred: &Pan115Credential,
        parent_cid: &str,
        folder_name: &str,
    ) -> Result<Option<String>, Pan115Error> {
        let resp = self
            .http
            .get(&self.endpoints.file_list)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(COOKIE, cred.to_cookie_header())
            .query(&[
                ("aid", "1"),
                ("cid", parent_cid),
                ("o", "user_ptime"),
                ("asc", "1"),
                ("offset", "0"),
                ("show_dir", "1"),
                ("limit", "1150"),
                ("snap", "0"),
                ("natsort", "0"),
                ("record_open_time", "1"),
                ("format", "json"),
                ("fc_mix", "0"),
            ])
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("查询 115 目录列表失败: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取目录列表响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("查询目录列表", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析目录列表 JSON 失败: {e}")))?;
        if !val_as_bool(json.get("state")).unwrap_or(false) {
            return Err(map_115_api_error(&json, "查询 115 目录列表失败"));
        }

        if let Some(items) = json.get("data").and_then(|v| v.as_array()) {
            for item in items {
                // In 115 `/files`, directories have empty/absent `fid`, name `n`, and folder CID in `cid`.
                let fid = val_as_string(item.get("fid")).unwrap_or_default();
                let name = val_as_string(item.get("n")).unwrap_or_default();
                if fid.is_empty() && name == folder_name {
                    if let Some(cid) = val_as_string(item.get("cid")).filter(|s| !s.is_empty()) {
                        return Ok(Some(cid));
                    }
                }
            }
        }
        Ok(None)
    }

    async fn create_folder(
        &self,
        cred: &Pan115Credential,
        parent_cid: &str,
        folder_name: &str,
    ) -> Result<String, CreateFolderOutcome> {
        let form = format!(
            "pid={}&cname={}",
            urlencoding::encode(parent_cid),
            urlencoding::encode(folder_name)
        );
        let resp = self
            .http
            .post(&self.endpoints.dir_add)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(COOKIE, cred.to_cookie_header())
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| {
                CreateFolderOutcome::Err(Pan115Error::Network(format!("创建 115 子目录失败: {e}")))
            })?;

        let status = resp.status();
        let body = resp.text().await.map_err(|e| {
            CreateFolderOutcome::Err(Pan115Error::Network(format!("读取创建目录响应失败: {e}")))
        })?;
        if !status.is_success() {
            return Err(CreateFolderOutcome::Err(map_http_status(
                "创建子目录",
                status,
                &body,
            )));
        }

        let json: Value = serde_json::from_str(&body).map_err(|e| {
            CreateFolderOutcome::Err(Pan115Error::Other(format!("解析创建目录 JSON 失败: {e}")))
        })?;
        let errno = val_as_i64(json.get("errno"))
            .or_else(|| val_as_i64(json.get("errNo")))
            .unwrap_or(0);
        if errno == 20_004 {
            return Err(CreateFolderOutcome::AlreadyExists);
        }
        if !val_as_bool(json.get("state")).unwrap_or(false) {
            return Err(CreateFolderOutcome::Err(map_115_api_error(
                &json,
                "创建 115 子目录失败",
            )));
        }
        let cid = val_as_string(json.get("cid"))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CreateFolderOutcome::Err(Pan115Error::Other(
                    "115 创建子目录响应缺少 cid 字段".to_string(),
                ))
            })?;
        Ok(cid)
    }

    /// Executes `POST uplb.115.com/4.0/initupload.php?k_ec=<token>` with `ec115` wire encryption,
    /// handling `status == 7` (`sign_check` range SHA1 secondary verification), `status == 2`
    /// rapid instant upload, and `status == 1` OSS handoff.
    #[allow(clippy::too_many_arguments)]
    pub async fn init_upload(
        &self,
        cred: &Pan115Credential,
        info: &UploadInfo,
        target_cid: &str,
        remote_name: &str,
        digest: &FileDigest,
        file_path: &Path,
        cancel: &CancellationToken,
    ) -> Result<InitUploadOutcome, Pan115Error> {
        let cipher = EcdhCipher::with_remote_pubkey(&self.endpoints.ec115_remote_pubkey)
            .map_err(Pan115Error::Other)?;
        let target = format!("U_1_{target_cid}");
        let user_id_str = info.user_id.to_string();
        let file_size_str = digest.size.to_string();
        let sig = generate_signature(info.user_id, &info.userkey, &digest.file_id, &target);

        let mut sign_key = String::new();
        let mut sign_val = String::new();

        for _attempt in 0..MAX_INIT_UPLOAD_ATTEMPTS {
            if cancel.is_cancelled() {
                return Err(Pan115Error::Cancelled);
            }

            let now_ms = Utc::now().timestamp_millis();
            let ts_str = now_ms.to_string();
            let k_ec = cipher.encode_token(now_ms);
            let token = generate_token(
                info.user_id,
                &digest.file_id,
                &digest.pre_id,
                &ts_str,
                &file_size_str,
                &sign_key,
                &sign_val,
            );

            let mut form_pairs: Vec<(&str, &str)> = vec![
                ("appid", "0"),
                ("appversion", APP_VERSION),
                ("fileid", &digest.file_id),
                ("filename", remote_name),
                ("filesize", &file_size_str),
                ("sig", &sig),
                ("t", &ts_str),
                ("target", &target),
                ("token", &token),
                ("topupload", "true"),
                ("userid", &user_id_str),
            ];
            if !sign_key.is_empty() && !sign_val.is_empty() {
                form_pairs.push(("sign_key", &sign_key));
                form_pairs.push(("sign_val", &sign_val));
            }
            let form_encoded = encode_form(&form_pairs);
            let encrypted_body = cipher.encrypt(form_encoded.as_bytes());

            let req = self
                .http
                .post(&self.endpoints.upload_init)
                .header(USER_AGENT, UA_115_BROWSER)
                .header(COOKIE, cred.to_cookie_header())
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .query(&[("k_ec", k_ec.as_str())])
                .body(encrypted_body)
                .timeout(Duration::from_secs(30));

            let resp = tokio::select! {
                _ = cancel.cancelled() => return Err(Pan115Error::Cancelled),
                res = req.send() => {
                    res.map_err(|e| Pan115Error::Network(format!("请求 115 initupload 失败: {e}")))?
                }
            };

            let http_status = resp.status();
            let raw_bytes = resp
                .bytes()
                .await
                .map_err(|e| Pan115Error::Network(format!("读取 initupload 响应失败: {e}")))?;
            if !http_status.is_success() {
                let preview = String::from_utf8_lossy(&raw_bytes);
                return Err(map_http_status("initupload", http_status, &preview));
            }

            let decrypted = cipher.decrypt(&raw_bytes).map_err(|e| {
                let preview = String::from_utf8_lossy(&raw_bytes);
                if preview.contains("910001") || preview.contains("too frequent") {
                    Pan115Error::RateLimited(format!("115 请求频率受限: {preview}"))
                } else {
                    Pan115Error::Other(format!("解密 115 initupload 响应失败: {e}"))
                }
            })?;

            let json: Value = serde_json::from_slice(&decrypted).map_err(|e| {
                Pan115Error::Other(format!(
                    "解析 initupload 解密 JSON 失败: {e}: {}",
                    String::from_utf8_lossy(&decrypted)
                ))
            })?;

            let statuscode = val_as_i64(json.get("statuscode")).unwrap_or(0);
            if statuscode != 0 && statuscode != 701 {
                let msg = val_as_string(json.get("statusmsg"))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("initupload 错误码 {statuscode}"));
                return Err(map_115_errno(statuscode, &msg));
            }

            let upload_status = val_as_bool_int(json.get("status")).unwrap_or(-1);
            match upload_status {
                7 => {
                    let next_key = val_as_string(json.get("sign_key")).unwrap_or_default();
                    let range_spec = val_as_string(json.get("sign_check")).unwrap_or_default();
                    if next_key.is_empty() || range_spec.is_empty() {
                        return Err(Pan115Error::Other(
                            "115 返回 status=7 但缺少 sign_key 或 sign_check".to_string(),
                        ));
                    }
                    sign_key = next_key;
                    sign_val = compute_range_sha1(file_path, &range_spec).await?;
                }
                2 => {
                    let pick_code =
                        val_as_string(json.get("pickcode")).filter(|s| !s.is_empty());
                    return Ok(InitUploadOutcome::RapidHit { pick_code, target });
                }
                1 => {
                    let bucket = val_as_string(json.get("bucket")).unwrap_or_default();
                    let object = val_as_string(json.get("object")).unwrap_or_default();
                    let cb_obj = json.get("callback").unwrap_or(&Value::Null);
                    let callback = val_as_string(cb_obj.get("callback")).unwrap_or_default();
                    let callback_var =
                        val_as_string(cb_obj.get("callback_var")).unwrap_or_default();
                    if bucket.is_empty() || object.is_empty() {
                        return Err(Pan115Error::Other(
                            "115 返回 status=1 但缺少 OSS bucket/object 参数".to_string(),
                        ));
                    }
                    return Ok(InitUploadOutcome::NeedOss {
                        bucket,
                        object,
                        callback,
                        callback_var,
                    });
                }
                other => {
                    let msg = val_as_string(json.get("statusmsg"))
                        .or_else(|| val_as_string(json.get("error")))
                        .unwrap_or_else(|| format!("未知 initupload status={other}"));
                    return Err(Pan115Error::Other(format!(
                        "115 initupload 返回异常状态 (status={other}): {msg}"
                    )));
                }
            }
        }

        Err(Pan115Error::Other(
            "115 二次抽样校验重试次数过多，请稍后重试".to_string(),
        ))
    }

    /// Fetches Aliyun OSS STS temporary credentials (`GET uplb.115.com/3.0/gettoken.php`).
    pub async fn get_oss_token(
        &self,
        cred: &Pan115Credential,
    ) -> Result<OssCredentials, Pan115Error> {
        let resp = self
            .http
            .get(&self.endpoints.oss_token)
            .header(USER_AGENT, UA_115_BROWSER)
            .header(COOKIE, cred.to_cookie_header())
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Pan115Error::Network(format!("获取 115 OSS STS Token 失败: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| Pan115Error::Network(format!("读取 OSS Token 响应失败: {e}")))?;
        if !status.is_success() {
            return Err(map_http_status("获取 OSS Token", status, &body));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| Pan115Error::Other(format!("解析 OSS Token JSON 失败: {e}")))?;

        let status_code = val_as_string(json.get("StatusCode")).unwrap_or_default();
        let ak = val_as_string(json.get("AccessKeyID"))
            .or_else(|| val_as_string(json.get("AccessKeyId")))
            .unwrap_or_default();
        let sk = val_as_string(json.get("AccessKeySecret")).unwrap_or_default();
        let token = val_as_string(json.get("SecurityToken")).unwrap_or_default();

        if (!status_code.is_empty() && status_code != "200")
            || ak.is_empty()
            || sk.is_empty()
            || token.is_empty()
        {
            return Err(Pan115Error::AuthRequired(format!(
                "获取 115 OSS 临时凭证失败（StatusCode={status_code}）"
            )));
        }

        Ok(OssCredentials {
            access_key_id: ak,
            access_key_secret: sk,
            security_token: token,
        })
    }

    /// Executes any Protocol v1 [`PluginRequest`], emitting all intermediate and terminal
    /// [`PluginEvent`] messages via `on_event`.
    pub async fn execute_request<F>(
        &self,
        env: &PluginEnv,
        request: PluginRequest,
        cancel: &CancellationToken,
        mut on_event: F,
    ) where
        F: FnMut(PluginEvent) + Send + 'static,
    {
        match request {
            PluginRequest::AuthStatus => {
                let evt = self.handle_auth_status(env).await;
                on_event(evt);
            }
            PluginRequest::AuthLogin { auth_fields } => {
                self.handle_auth_login(env, &auth_fields, cancel, &mut on_event)
                    .await;
            }
            PluginRequest::AuthLogout => {
                let evt = self.handle_auth_logout(env);
                on_event(evt);
            }
            PluginRequest::Upload {
                file_path, fields, ..
            } => {
                self.handle_upload(env, Path::new(&file_path), &fields, cancel, on_event)
                    .await;
            }
            PluginRequest::Cancel => {
                on_event(Pan115Error::Cancelled.to_plugin_event());
            }
        }
    }

    async fn handle_auth_status(&self, env: &PluginEnv) -> PluginEvent {
        let cred = match load_credential(env) {
            Ok(Some(c)) => c,
            Ok(None) => {
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some("尚未绑定 115 网盘账号".to_string()),
                };
            }
            Err(e) => {
                return PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some(format!("读取 115 凭证失败：{e}")),
                };
            }
        };

        match self.verify_cookie(&cred).await {
            Ok(user) => PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(user.display_name()),
                message: Some("115 登录有效".to_string()),
            },
            Err(Pan115Error::AuthRequired(msg)) => PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(format!("登录已失效，请重新扫码绑定（{msg}）")),
            },
            Err(e) => PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(format!("校验 115 登录状态失败：{e}")),
            },
        }
    }

    async fn handle_auth_login<F>(
        &self,
        env: &PluginEnv,
        auth_fields: &Value,
        cancel: &CancellationToken,
        on_event: &mut F,
    ) where
        F: FnMut(PluginEvent),
    {
        if cancel.is_cancelled() {
            on_event(Pan115Error::Cancelled.to_plugin_event());
            return;
        }

        let mut settings = load_settings(env);
        let requested_app = auth_fields
            .get("login_app")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.login_app);
        let login_app = normalize_login_app(requested_app).to_string();
        settings.login_app = login_app.clone();
        if let Err(e) = save_settings(env, &settings) {
            on_event(e.to_plugin_event());
            return;
        }

        // Branch 1: Cookie paste fallback
        let cookie_override = auth_fields
            .get("cookie_override")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if !cookie_override.is_empty() {
            let cred = match Pan115Credential::from_cookie_str(cookie_override) {
                Ok(c) => c,
                Err(e) => {
                    on_event(e.to_plugin_event());
                    return;
                }
            };
            match run_cancellable(cancel, self.verify_cookie(&cred)).await {
                Ok(user) => {
                    if let Err(e) = save_credential(env, &cred) {
                        on_event(e.to_plugin_event());
                        return;
                    }
                    on_event(PluginEvent::AuthResult {
                        logged_in: true,
                        account_name: Some(user.display_name()),
                        message: Some("115 Cookie 验证通过并已绑定".to_string()),
                    });
                }
                Err(e) => {
                    on_event(e.to_plugin_event());
                }
            }
            return;
        }

        // Branch 2: QR code login
        let session = match run_cancellable(cancel, self.qr_start()).await {
            Ok(s) => s,
            Err(e) => {
                on_event(e.to_plugin_event());
                return;
            }
        };

        on_event(PluginEvent::Qr {
            qr_content: session.qrcode.clone(),
            hint: Some(format!("请使用 115 App 扫描二维码（终端：{login_app}）")),
            expires_in_sec: Some(120),
        });
        on_event(PluginEvent::QrStatus {
            status: "waiting".to_string(),
            message: Some("等待使用 115 App 扫码...".to_string()),
        });

        let deadline = Instant::now() + QR_LOGIN_TIMEOUT;
        let mut last_state = QrPollState::Waiting;

        loop {
            if cancel.is_cancelled() {
                on_event(Pan115Error::Cancelled.to_plugin_event());
                return;
            }
            if Instant::now() >= deadline {
                on_event(PluginEvent::QrStatus {
                    status: "expired".to_string(),
                    message: Some("二维码已超时过期，请重新扫码".to_string()),
                });
                on_event(PluginEvent::AuthResult {
                    logged_in: false,
                    account_name: None,
                    message: Some("二维码已过期，请重试".to_string()),
                });
                return;
            }

            match self.qr_poll(&session, cancel).await {
                Ok(QrPollState::Waiting) => {
                    last_state = QrPollState::Waiting;
                }
                Ok(QrPollState::Scanned) => {
                    if last_state != QrPollState::Scanned {
                        on_event(PluginEvent::QrStatus {
                            status: "scanned".to_string(),
                            message: Some("已扫码，请在手机 115 App 中点击确认登录".to_string()),
                        });
                        last_state = QrPollState::Scanned;
                    }
                }
                Ok(QrPollState::Confirmed) => {
                    on_event(PluginEvent::QrStatus {
                        status: "confirmed".to_string(),
                        message: Some("已确认，正在换取 115 登录凭证...".to_string()),
                    });
                    match run_cancellable(cancel, self.qr_login_with_app(&session, &login_app))
                        .await
                    {
                        Ok(login_res) => {
                            if let Err(e) = save_credential(env, &login_res.credential) {
                                on_event(e.to_plugin_event());
                                return;
                            }
                            let display_name = if !login_res.user_name.trim().is_empty() {
                                login_res.user_name.trim().to_string()
                            } else if let Ok(info) =
                                run_cancellable(cancel, self.verify_cookie(&login_res.credential))
                                    .await
                            {
                                info.display_name()
                            } else if login_res.user_id > 0 {
                                format!("115用户_{}", login_res.user_id)
                            } else {
                                "115用户".to_string()
                            };
                            on_event(PluginEvent::AuthResult {
                                logged_in: true,
                                account_name: Some(display_name),
                                message: Some(format!("115 扫码绑定成功（终端：{login_app}）")),
                            });
                        }
                        Err(e) => {
                            on_event(e.to_plugin_event());
                        }
                    }
                    return;
                }
                Ok(QrPollState::Expired) => {
                    on_event(PluginEvent::QrStatus {
                        status: "expired".to_string(),
                        message: Some("二维码已过期，请重新扫码".to_string()),
                    });
                    on_event(PluginEvent::AuthResult {
                        logged_in: false,
                        account_name: None,
                        message: Some("二维码已过期，请重试".to_string()),
                    });
                    return;
                }
                Ok(QrPollState::Cancelled) => {
                    on_event(PluginEvent::QrStatus {
                        status: "cancelled".to_string(),
                        message: Some("已在手机端取消本次登录".to_string()),
                    });
                    on_event(PluginEvent::AuthResult {
                        logged_in: false,
                        account_name: None,
                        message: Some("用户已取消扫码登录".to_string()),
                    });
                    return;
                }
                Err(Pan115Error::Cancelled) => {
                    on_event(Pan115Error::Cancelled.to_plugin_event());
                    return;
                }
                Err(e) => {
                    on_event(e.to_plugin_event());
                    return;
                }
            }

            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    on_event(Pan115Error::Cancelled.to_plugin_event());
                    return;
                }
                _ = tokio::time::sleep(self.endpoints.qr_poll_interval) => {}
            }
        }
    }

    fn handle_auth_logout(&self, env: &PluginEnv) -> PluginEvent {
        match clear_credential(env) {
            Ok(()) => PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("已清除 115 登录凭证".to_string()),
            },
            Err(e) => e.to_plugin_event(),
        }
    }

    async fn handle_upload<F>(
        &self,
        env: &PluginEnv,
        file_path: &Path,
        fields: &Value,
        cancel: &CancellationToken,
        mut on_event: F,
    ) where
        F: FnMut(PluginEvent) + Send + 'static,
    {
        if cancel.is_cancelled() {
            on_event(Pan115Error::Cancelled.to_plugin_event());
            return;
        }

        let cred = match load_credential(env) {
            Ok(Some(c)) => c,
            Ok(None) => {
                on_event(
                    Pan115Error::AuthRequired("尚未登录 115 网盘，请先扫码绑定账号".to_string())
                        .to_plugin_event(),
                );
                return;
            }
            Err(e) => {
                on_event(e.to_plugin_event());
                return;
            }
        };

        let mut settings = load_settings(env);
        let target_cid = fields
            .get("target_cid")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.target_cid)
            .to_string();
        if !target_cid.chars().all(|c| c.is_ascii_digit()) {
            on_event(
                Pan115Error::InvalidInput(format!(
                    "目标目录 CID 格式无效（应为纯数字，0 为根目录）：{target_cid}"
                ))
                .to_plugin_event(),
            );
            return;
        }

        let subfolder_name = match fields.get("subfolder_name").and_then(|v| v.as_str()) {
            Some(s) => s.trim().to_string(),
            None => settings.subfolder_name.clone(),
        };

        let default_name = file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("video.mp4");
        let remote_name = fields
            .get("remote_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_name)
            .to_string();
        if remote_name.contains('/') || remote_name.contains('\\') {
            on_event(
                Pan115Error::InvalidInput(format!("远端文件名不能包含路径分隔符：{remote_name}"))
                    .to_plugin_event(),
            );
            return;
        }

        // Persist updated non-secret defaults in data_dir/settings.json
        settings.target_cid = target_cid.clone();
        settings.subfolder_name = subfolder_name.clone();
        let _ = save_settings(env, &settings);

        let meta = match tokio::fs::metadata(file_path).await {
            Ok(m) if m.is_file() => m,
            Ok(_) => {
                on_event(
                    Pan115Error::InvalidInput(format!(
                        "目标路径不是有效文件：{}",
                        file_path.display()
                    ))
                    .to_plugin_event(),
                );
                return;
            }
            Err(e) => {
                on_event(
                    Pan115Error::InvalidInput(format!(
                        "找不到待上传视频文件 {}：{e}",
                        file_path.display()
                    ))
                    .to_plugin_event(),
                );
                return;
            }
        };
        let total_size = meta.len();

        let upload_info = match run_cancellable(cancel, self.upload_info(&cred)).await {
            Ok(info) => info,
            Err(e) => {
                on_event(e.to_plugin_event());
                return;
            }
        };
        if !upload_info.upload_allowed {
            let reason = if upload_info.upload_allowed_msg.is_empty() {
                "当前 115 账号被限制上传".to_string()
            } else {
                upload_info.upload_allowed_msg
            };
            on_event(Pan115Error::RiskControl(reason).to_plugin_event());
            return;
        }
        if upload_info.size_limit > 0 && total_size > upload_info.size_limit {
            on_event(
                Pan115Error::InvalidInput(format!(
                    "文件大小 ({total_size} 字节) 超出 115 单文件上限 ({} 字节)",
                    upload_info.size_limit
                ))
                .to_plugin_event(),
            );
            return;
        }

        let effective_cid = if subfolder_name.is_empty() {
            target_cid.clone()
        } else {
            match run_cancellable(
                cancel,
                self.ensure_subfolder(&cred, &target_cid, &subfolder_name),
            )
            .await
            {
                Ok(cid) => cid,
                Err(e) => {
                    on_event(e.to_plugin_event());
                    return;
                }
            }
        };

        // Stage 1: Hashing (SHA1 + 128 KiB PreID)
        let digest = match compute_file_digest(file_path, cancel, |hashed, total, speed_bps| {
            let pct = if total == 0 {
                100.0
            } else {
                ((hashed as f64 / total as f64) * 100.0).min(100.0) as f32
            };
            on_event(PluginEvent::Progress {
                percent: pct,
                uploaded_bytes: hashed,
                total_bytes: total,
                speed_bps,
                stage: "hashing".to_string(),
                message: Some("正在计算秒传 SHA1 校验...".to_string()),
            });
        })
        .await
        {
            Ok(d) => d,
            Err(e) => {
                on_event(e.to_plugin_event());
                return;
            }
        };

        // Stage 2: initupload.php (rapid upload / status==7 retry / OSS handoff)
        let init_outcome = match self
            .init_upload(
                &cred,
                &upload_info,
                &effective_cid,
                &remote_name,
                &digest,
                file_path,
                cancel,
            )
            .await
        {
            Ok(o) => o,
            Err(e) => {
                on_event(e.to_plugin_event());
                return;
            }
        };

        let folder_url = format!("https://115.com/?cid={effective_cid}&offset=0&mode=wangpan");

        match init_outcome {
            InitUploadOutcome::RapidHit { .. } => {
                on_event(PluginEvent::Progress {
                    percent: 100.0,
                    uploaded_bytes: total_size,
                    total_bytes: total_size,
                    speed_bps: 0,
                    stage: "finalizing".to_string(),
                    message: Some("秒传命中，已完成".to_string()),
                });
                on_event(PluginEvent::Done {
                    url: Some(folder_url),
                    message: Some(format!("上传成功（秒传）：{remote_name}")),
                });
            }
            InitUploadOutcome::NeedOss {
                bucket,
                object,
                callback,
                callback_var,
            } => {
                let oss_creds = match run_cancellable(cancel, self.get_oss_token(&cred)).await {
                    Ok(c) => c,
                    Err(e) => {
                        on_event(e.to_plugin_event());
                        return;
                    }
                };

                let mut oss_params = OssUploadParams::new(
                    &self.endpoints.oss_endpoint,
                    bucket,
                    object,
                    callback,
                    callback_var,
                );
                oss_params.part_size = self.endpoints.oss_part_size;

                let on_event = std::sync::Arc::new(std::sync::Mutex::new(on_event));
                let cb_ref = std::sync::Arc::clone(&on_event);
                let oss_res = oss::upload_multipart(
                    &self.http,
                    &oss_creds,
                    &oss_params,
                    file_path,
                    cancel,
                    move |prog| {
                        let pct = if prog.total_bytes == 0 {
                            100.0
                        } else if prog.stage == "finalizing" {
                            99.5
                        } else {
                            ((prog.uploaded_bytes as f64 / prog.total_bytes as f64) * 99.0)
                                .min(99.0) as f32
                        };
                        if let Ok(mut f) = cb_ref.lock() {
                            f(PluginEvent::Progress {
                                percent: pct,
                                uploaded_bytes: prog.uploaded_bytes,
                                total_bytes: prog.total_bytes,
                                speed_bps: prog.speed_bps,
                                stage: prog.stage.to_string(),
                                message: Some(prog.message),
                            });
                        }
                    },
                )
                .await;

                let mut emit = match on_event.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                match oss_res {
                    Ok(_) => {
                        emit(PluginEvent::Progress {
                            percent: 100.0,
                            uploaded_bytes: total_size,
                            total_bytes: total_size,
                            speed_bps: 0,
                            stage: "finalizing".to_string(),
                            message: Some("分片上传与入库完成".to_string()),
                        });
                        emit(PluginEvent::Done {
                            url: Some(folder_url),
                            message: Some(format!("上传成功：{remote_name}")),
                        });
                    }
                    Err(e) => {
                        let mapped: Pan115Error = e.into();
                        emit(mapped.to_plugin_event());
                    }
                }
            }
        }
    }
}

async fn run_cancellable<T, F>(cancel: &CancellationToken, fut: F) -> Result<T, Pan115Error>
where
    F: std::future::Future<Output = Result<T, Pan115Error>>,
{
    if cancel.is_cancelled() {
        return Err(Pan115Error::Cancelled);
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(Pan115Error::Cancelled),
        res = fut => res,
    }
}

enum CreateFolderOutcome {
    AlreadyExists,
    Err(Pan115Error),
}

fn normalize_login_app(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    for &allowed in ALLOWED_LOGIN_APPS {
        if lower == allowed {
            return allowed;
        }
    }
    "alipaymini"
}

fn encode_form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02X}"));
    }
    s
}

fn val_as_i64(val: Option<&Value>) -> Option<i64> {
    match val? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn val_as_bool_int(val: Option<&Value>) -> Option<i64> {
    match val? {
        Value::Bool(false) => Some(-1),
        Value::Bool(true) => Some(1),
        other => val_as_i64(Some(other)),
    }
}

fn val_as_bool(val: Option<&Value>) -> Option<bool> {
    match val? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn val_as_string(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn map_http_status(op: &str, status: StatusCode, body: &str) -> Pan115Error {
    let code = status.as_u16();
    if code == 401 || code == 403 {
        Pan115Error::AuthRequired(format!("{op} 鉴权失败 (HTTP {code})"))
    } else if code == 429 {
        Pan115Error::RateLimited(format!("{op} 请求过于频繁 (HTTP 429)"))
    } else if code >= 500 {
        Pan115Error::Network(format!("{op} 服务端异常 (HTTP {code}): {body}"))
    } else {
        Pan115Error::Other(format!("{op} 返回 HTTP {code}: {body}"))
    }
}

fn map_115_errno(errno: i64, msg: &str) -> Pan115Error {
    match errno {
        99 | 990_001 | 40_101_032 | 40_101_035 | 40_101_037 => {
            Pan115Error::AuthRequired(format!("115 登录态失效 (errno={errno}): {msg}"))
        }
        910_001 => Pan115Error::RateLimited(format!("115 接口限流 (errno={errno}): {msg}")),
        400 | 402 | 1001 | 200_900 | 990_002 => {
            Pan115Error::InvalidInput(format!("115 参数校验失败 (errno={errno}): {msg}"))
        }
        _ => Pan115Error::Other(format!("115 接口错误 (errno={errno}): {msg}")),
    }
}

fn map_115_api_error(json: &Value, default_msg: &str) -> Pan115Error {
    let errno = val_as_i64(json.get("errno"))
        .or_else(|| val_as_i64(json.get("errNo")))
        .or_else(|| val_as_i64(json.get("code")))
        .unwrap_or(0);
    let msg = val_as_string(json.get("error"))
        .or_else(|| val_as_string(json.get("message")))
        .or_else(|| val_as_string(json.get("msg")))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_msg.to_string());
    if errno != 0 {
        map_115_errno(errno, &msg)
    } else {
        Pan115Error::Other(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use p224::SecretKey;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Debug, Clone)]
    struct MockHttpReq {
        method: String,
        path: String,
        query: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    struct MockHttpResp {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl MockHttpResp {
        fn json(status: u16, body: serde_json::Value) -> Self {
            Self {
                status,
                headers: vec![("Content-Type".to_string(), "application/json".to_string())],
                body: body.to_string().into_bytes(),
            }
        }

        fn raw(status: u16, content_type: &str, body: Vec<u8>) -> Self {
            Self {
                status,
                headers: vec![("Content-Type".to_string(), content_type.to_string())],
                body,
            }
        }
    }

    async fn read_mock_http_request<S: tokio::io::AsyncRead + Unpin>(
        stream: &mut S,
    ) -> Option<MockHttpReq> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end;
        loop {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = pos + 4;
                break;
            }
        }

        let head_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = head_str.split("\r\n");
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let target = parts.next()?.to_string();
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (target, String::new()),
        };

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }

        let mut body = buf[header_end..].to_vec();
        let is_chunked = headers
            .get("transfer-encoding")
            .map(|v| v.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false);

        if is_chunked {
            let decoded = read_chunked_body(stream, body).await?;
            body = decoded;
        } else if let Some(cl) = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
        {
            while body.len() < cl {
                let n = stream.read(&mut tmp).await.ok()?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(cl);
        }

        Some(MockHttpReq {
            method,
            path,
            query,
            headers,
            body,
        })
    }

    async fn read_chunked_body<S: tokio::io::AsyncRead + Unpin>(
        stream: &mut S,
        mut buf: Vec<u8>,
    ) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            while !buf.windows(2).any(|w| w == b"\r\n") {
                let n = stream.read(&mut tmp).await.ok()?;
                if n == 0 {
                    return Some(out);
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let pos = buf.windows(2).position(|w| w == b"\r\n")?;
            let size_line = String::from_utf8_lossy(&buf[..pos]).to_string();
            let size_hex = size_line.split(';').next().unwrap_or("").trim();
            let chunk_size = usize::from_str_radix(size_hex, 16).ok()?;
            buf.drain(..pos + 2);
            if chunk_size == 0 {
                return Some(out);
            }
            while buf.len() < chunk_size + 2 {
                let n = stream.read(&mut tmp).await.ok()?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            out.extend_from_slice(&buf[..chunk_size]);
            let drain_len = (chunk_size + 2).min(buf.len());
            buf.drain(..drain_len);
        }
    }

    async fn spawn_mock_server<F>(handler: F) -> String
    where
        F: Fn(MockHttpReq) -> MockHttpResp + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let h = Arc::clone(&handler);
                tokio::spawn(async move {
                    if let Some(req) = read_mock_http_request(&mut stream).await {
                        let resp = h(req);
                        let reason = match resp.status {
                            200 => "OK",
                            203 => "Non-Authoritative Information",
                            405 => "Method Not Allowed",
                            403 => "Forbidden",
                            _ => "Error",
                        };
                        let mut head = format!(
                            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                            resp.status,
                            reason,
                            resp.body.len()
                        );
                        for (k, v) in resp.headers {
                            head.push_str(&format!("{k}: {v}\r\n"));
                        }
                        head.push_str("\r\n");
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&resp.body).await;
                        let _ = stream.shutdown().await;
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    fn parse_query_map(query: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let dk = urlencoding::decode(k).unwrap_or_else(|_| k.into()).into_owned();
            let dv = urlencoding::decode(v).unwrap_or_else(|_| v.into()).into_owned();
            map.insert(dk, dv);
        }
        map
    }

    fn test_endpoints(base: &str, remote_pubkey: [u8; 56]) -> Pan115Endpoints {
        Pan115Endpoints {
            qrcode_token: format!("{base}/api/1.0/web/1.0/token"),
            qrcode_status: format!("{base}/get/status/"),
            qrcode_login_base: format!("{base}/app/1.0"),
            user_info: format!("{base}/nav"),
            upload_info: format!("{base}/app/uploadinfo"),
            upload_init: format!("{base}/4.0/initupload.php"),
            oss_token: format!("{base}/3.0/gettoken.php"),
            file_list: format!("{base}/files"),
            dir_add: format!("{base}/files/add"),
            oss_endpoint: base.to_string(),
            ec115_remote_pubkey: remote_pubkey,
            oss_part_size: 64 * 1024,
            qr_poll_interval: Duration::from_millis(10),
        }
    }

    fn test_env(tmp: &tempfile::TempDir) -> PluginEnv {
        PluginEnv {
            data_dir: tmp.path().join("data"),
            secret_dir: tmp.path().join("secret"),
            ffmpeg_bin: None,
        }
    }

    #[test]
    fn signature_and_token_match_115driver_golden_vectors() {
        let user_id = 123_456_789_i64;
        let userkey = "0123456789ABCDEF0123456789ABCDEF";
        let file_id = "2FD4E1C67A2D28FCED849EE1BB76E7391B93EB12";
        let target = "U_1_0";

        assert_eq!(
            generate_signature(user_id, userkey, file_id, target),
            "2C91E2446F8254038CB5BE22B5D7FEAFE098A239"
        );

        assert_eq!(
            generate_token(user_id, file_id, "", "1735392000123", "104857600", "", ""),
            "def607ed5dec43176d3feb0ce4cc24e6"
        );

        assert_eq!(
            generate_token(
                user_id,
                file_id,
                "",
                "1735392000123",
                "104857600",
                "SIGNKEY123",
                "AAF4C61DDCC5E8A2DABEDE0F3B482CD9AEA9434D"
            ),
            "e56bcf4673e707077b7570ed38793649"
        );
    }

    #[tokio::test]
    async fn qr_login_emits_qr_and_saves_cookie_only_in_secret_dir() {
        let poll_count = Arc::new(Mutex::new(0usize));
        let poll_ref = Arc::clone(&poll_count);

        let base = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/1.0/web/1.0/token") => MockHttpResp::json(
                200,
                serde_json::json!({
                    "state": 1,
                    "data": {
                        "uid": "QR_UID_001",
                        "time": 1735392000,
                        "sign": "QR_SIGN_ABC",
                        "qrcode": "https://115.com/scan/dg-QR_UID_001"
                    }
                }),
            ),
            ("GET", "/get/status/") => {
                let q = parse_query_map(&req.query);
                assert_eq!(q.get("uid").map(String::as_str), Some("QR_UID_001"));
                let mut count = poll_ref.lock().unwrap();
                let status_code = match *count {
                    0 => 0, // waiting
                    1 => 1, // scanned
                    _ => 2, // confirmed
                };
                *count += 1;
                MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": 1,
                        "data": { "status": status_code, "msg": "ok", "version": "1.0" }
                    }),
                )
            }
            ("POST", "/app/1.0/alipaymini/1.0/login/qrcode") => {
                let form = parse_query_map(&String::from_utf8_lossy(&req.body));
                assert_eq!(form.get("account").map(String::as_str), Some("QR_UID_001"));
                assert_eq!(form.get("app").map(String::as_str), Some("alipaymini"));
                MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": 1,
                        "data": {
                            "user_id": 888666,
                            "user_name": "PUBG枪神",
                            "cookie": {
                                "UID": "888666_A1_1735392000",
                                "CID": "CID_SECRET_VAL",
                                "SEID": "SEID_SECRET_VAL",
                                "KID": "KID_SECRET_VAL"
                            }
                        }
                    }),
                )
            }
            ("GET", "/nav") => {
                let cookie = req.headers.get("cookie").cloned().unwrap_or_default();
                assert!(cookie.contains("SEID=SEID_SECRET_VAL"));
                MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": true,
                        "data": { "user_id": 888666, "user_name": "PUBG枪神" }
                    }),
                )
            }
            _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
        })
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        let client = Pan115Client::new(test_endpoints(&base, ec115::REMOTE_PUB_KEY)).unwrap();
        let cancel = CancellationToken::new();

        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);
        client
            .execute_request(
                &env,
                PluginRequest::AuthLogin {
                    auth_fields: serde_json::json!({ "login_app": "alipaymini" }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            PluginEvent::Qr { qr_content, .. } if qr_content == "https://115.com/scan/dg-QR_UID_001"
        )));
        let statuses: Vec<String> = captured
            .iter()
            .filter_map(|e| match e {
                PluginEvent::QrStatus { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, vec!["waiting", "scanned", "confirmed"]);
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(name),
                ..
            }) if name == "PUBG枪神"
        ));

        // Verify strict dual-directory isolation
        let settings_raw = std::fs::read_to_string(settings_path(&env)).unwrap();
        assert!(settings_raw.contains("alipaymini"));
        assert!(!settings_raw.contains("SEID_SECRET_VAL"));
        assert!(!settings_raw.contains("CID_SECRET_VAL"));

        let cred_raw = std::fs::read_to_string(credential_path(&env)).unwrap();
        assert!(cred_raw.contains("SEID_SECRET_VAL"));
        assert!(cred_raw.contains("KID_SECRET_VAL"));

        // Verify auth_status succeeds against mock /nav
        let status_evt = client.handle_auth_status(&env).await;
        assert!(matches!(
            status_evt,
            PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(name),
                ..
            } if name == "PUBG枪神"
        ));

        // Verify logout removes credential.json while preserving settings.json
        let logout_evt = client.handle_auth_logout(&env);
        assert!(matches!(
            logout_evt,
            PluginEvent::AuthResult { logged_in: false, .. }
        ));
        assert!(!credential_path(&env).exists());
        assert!(settings_path(&env).exists());
    }

    #[tokio::test]
    async fn init_upload_handles_status_7_range_sha1_then_status_2_rapid_hit() {
        let server_secret = SecretKey::from_slice(&[0x33u8; 28]).unwrap();
        let server_pub56 = ec115::public_key_to_raw56(&server_secret.public_key());

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        save_credential(
            &env,
            &Pan115Credential {
                uid: "1001".into(),
                cid: "C1".into(),
                seid: "S1".into(),
                kid: "K1".into(),
            },
        )
        .unwrap();

        // Create a 200 KiB deterministic sample file (> 128 KiB preid boundary)
        let video_path = tmp.path().join("erangel_clip.mp4");
        let mut content = vec![0u8; 200 * 1024];
        for (i, b) in content.iter_mut().enumerate() {
            *b = ((i * 31 + 7) % 251) as u8;
        }
        std::fs::write(&video_path, &content).unwrap();
        let expected_range_sha1 = hex_upper(&Sha1::digest(&content[0..=1023]));
        let expected_full_sha1 = hex_upper(&Sha1::digest(&content));

        let init_calls = Arc::new(Mutex::new(0usize));
        let init_calls_ref = Arc::clone(&init_calls);
        let saw_uploadinfo_get_fallback = Arc::new(Mutex::new(false));
        let fallback_ref = Arc::clone(&saw_uploadinfo_get_fallback);

        let base = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            // Test POST -> 405 -> GET fallback for uploadinfo
            ("POST", "/app/uploadinfo") => {
                MockHttpResp::raw(405, "text/plain", b"Method Not Allowed".to_vec())
            }
            ("GET", "/app/uploadinfo") => {
                *fallback_ref.lock().unwrap() = true;
                MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": true,
                        "user_id": 123456789,
                        "userkey": "0123456789ABCDEF0123456789ABCDEF",
                        "size_limit": 10737418240_i64,
                        "upload_allowed": true
                    }),
                )
            }
            ("POST", "/4.0/initupload.php") => {
                let q = parse_query_map(&req.query);
                let k_ec = q.get("k_ec").expect("missing k_ec query param");
                let (client_pub, _ts) = ec115::decode_and_verify_token(k_ec).expect("valid k_ec");
                let srv_cipher =
                    ec115::derive_server_cipher(&server_secret, &client_pub).expect("ecdh");

                let dec_req = srv_cipher.decrypt_request(&req.body).expect("decrypt form");
                let form = parse_query_map(&String::from_utf8_lossy(&dec_req));

                assert_eq!(form.get("fileid").map(String::as_str), Some(expected_full_sha1.as_str()));
                assert_eq!(form.get("target").map(String::as_str), Some("U_1_0"));
                let expected_sig = generate_signature(
                    123_456_789,
                    "0123456789ABCDEF0123456789ABCDEF",
                    &expected_full_sha1,
                    "U_1_0",
                );
                assert_eq!(form.get("sig").map(String::as_str), Some(expected_sig.as_str()));

                let mut calls = init_calls_ref.lock().unwrap();
                *calls += 1;
                let resp_json = if *calls == 1 {
                    let expected_tok = generate_token(
                        123_456_789,
                        &expected_full_sha1,
                        "",
                        form.get("t").unwrap(),
                        form.get("filesize").unwrap(),
                        "",
                        "",
                    );
                    assert_eq!(form.get("token").map(String::as_str), Some(expected_tok.as_str()));
                    serde_json::json!({
                        "status": 7,
                        "statuscode": 701,
                        "sign_key": "RANGE_KEY_01",
                        "sign_check": "0-1023"
                    })
                } else {
                    assert_eq!(form.get("sign_key").map(String::as_str), Some("RANGE_KEY_01"));
                    assert_eq!(
                        form.get("sign_val").map(String::as_str),
                        Some(expected_range_sha1.as_str())
                    );
                    let expected_tok = generate_token(
                        123_456_789,
                        &expected_full_sha1,
                        "",
                        form.get("t").unwrap(),
                        form.get("filesize").unwrap(),
                        "RANGE_KEY_01",
                        &expected_range_sha1,
                    );
                    assert_eq!(form.get("token").map(String::as_str), Some(expected_tok.as_str()));
                    serde_json::json!({
                        "status": 2,
                        "statuscode": 0,
                        "pickcode": "rapid_pick_999",
                        "target": "U_1_0"
                    })
                };

                let enc = srv_cipher
                    .compress_and_encrypt(resp_json.to_string().as_bytes())
                    .expect("encrypt resp");
                MockHttpResp::raw(200, "application/octet-stream", enc)
            }
            _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
        })
        .await;

        let client = Pan115Client::new(test_endpoints(&base, server_pub56)).unwrap();
        let cancel = CancellationToken::new();
        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);

        client
            .execute_request(
                &env,
                PluginRequest::Upload {
                    file_path: video_path.to_string_lossy().to_string(),
                    file_size: content.len() as u64,
                    match_meta: None,
                    fields: serde_json::json!({
                        "target_cid": "0",
                        "remote_name": "erangel_clip.mp4"
                    }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        assert!(*saw_uploadinfo_get_fallback.lock().unwrap());
        assert_eq!(*init_calls.lock().unwrap(), 2);

        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            PluginEvent::Progress { stage, .. } if stage == "hashing"
        )));
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::Done {
                url: Some(u),
                message: Some(m)
            }) if u.contains("cid=0") && m.contains("秒传")
        ));
    }

    #[tokio::test]
    async fn non_rapid_upload_streams_aliyun_oss_multipart_with_callback() {
        let server_secret = SecretKey::from_slice(&[0x55u8; 28]).unwrap();
        let server_pub56 = ec115::public_key_to_raw56(&server_secret.public_key());

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        save_credential(
            &env,
            &Pan115Credential {
                uid: "1001".into(),
                cid: "C1".into(),
                seid: "S1".into(),
                kid: "K1".into(),
            },
        )
        .unwrap();

        // 150 KiB file with 64 KiB test part size -> 3 OSS parts (64K + 64K + 22K)
        let video_path = tmp.path().join("miramar_win.mp4");
        let mut content = vec![0u8; 150 * 1024];
        for (i, b) in content.iter_mut().enumerate() {
            *b = ((i * 17 + 13) % 253) as u8;
        }
        std::fs::write(&video_path, &content).unwrap();

        let expected_ak = "STS.TEST_AK";
        let expected_sk = "TEST_SECRET_KEY_12345";
        let expected_sts = "STS_TOKEN_XYZ";
        let bucket_name = "fhnfile";
        let object_key = "115obj/abc999.mp4";
        let cb_raw = r#"{"callbackUrl":"https://uplb.115.com/cb","callbackBody":"a=1"}"#;
        let cb_var_raw = r#"{"x:file_name":"miramar_win.mp4"}"#;

        let uploaded_parts = Arc::new(Mutex::new(HashMap::<usize, Vec<u8>>::new()));
        let uploaded_parts_ref = Arc::clone(&uploaded_parts);
        let saw_complete = Arc::new(Mutex::new(false));
        let saw_complete_ref = Arc::clone(&saw_complete);

        let base = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/app/uploadinfo") => MockHttpResp::json(
                200,
                serde_json::json!({
                    "state": true,
                    "user_id": 555001,
                    "userkey": "AABBCCDDEEFF00112233445566778899",
                    "size_limit": 10737418240_i64,
                    "upload_allowed": true
                }),
            ),
            ("GET", "/files") => MockHttpResp::json(
                200,
                serde_json::json!({ "state": true, "data": [] }),
            ),
            ("POST", "/files/add") => {
                let form = parse_query_map(&String::from_utf8_lossy(&req.body));
                assert_eq!(form.get("pid").map(String::as_str), Some("0"));
                assert_eq!(form.get("cname").map(String::as_str), Some("PUBGAutoRec"));
                MockHttpResp::json(
                    200,
                    serde_json::json!({ "state": true, "cid": "777888", "cname": "PUBGAutoRec" }),
                )
            }
            ("POST", "/4.0/initupload.php") => {
                let q = parse_query_map(&req.query);
                let (client_pub, _) =
                    ec115::decode_and_verify_token(q.get("k_ec").unwrap()).unwrap();
                let srv_cipher =
                    ec115::derive_server_cipher(&server_secret, &client_pub).unwrap();
                let dec_req = srv_cipher.decrypt_request(&req.body).unwrap();
                let form = parse_query_map(&String::from_utf8_lossy(&dec_req));
                assert_eq!(form.get("target").map(String::as_str), Some("U_1_777888"));

                let resp_json = serde_json::json!({
                    "status": 1,
                    "statuscode": 0,
                    "bucket": bucket_name,
                    "object": object_key,
                    "callback": {
                        "callback": cb_raw,
                        "callback_var": cb_var_raw
                    }
                });
                let enc = srv_cipher
                    .compress_and_encrypt(resp_json.to_string().as_bytes())
                    .unwrap();
                MockHttpResp::raw(200, "application/octet-stream", enc)
            }
            ("GET", "/3.0/gettoken.php") => MockHttpResp::json(
                200,
                serde_json::json!({
                    "StatusCode": "200",
                    "AccessKeyID": expected_ak,
                    "AccessKeySecret": expected_sk,
                    "SecurityToken": expected_sts
                }),
            ),
            ("POST", "/115obj/abc999.mp4") if req.query.contains("uploads") => {
                assert_eq!(
                    req.headers.get("x-oss-security-token").map(String::as_str),
                    Some(expected_sts)
                );
                let date = req.headers.get("date").unwrap();
                let expected_auth = oss::sign_v1_authorization(
                    expected_ak,
                    expected_sk,
                    "POST",
                    "",
                    "",
                    date,
                    &[("x-oss-security-token", expected_sts)],
                    &format!("/{bucket_name}/{object_key}?sequential&uploads&x-oss-enable-sha1"),
                );
                assert_eq!(
                    req.headers.get("authorization").map(String::as_str),
                    Some(expected_auth.as_str())
                );
                let xml = format!(
                    "<?xml version=\"1.0\"?><InitiateMultipartUploadResult><Bucket>{bucket_name}</Bucket><Key>{object_key}</Key><UploadId>UP_MOCK_001</UploadId></InitiateMultipartUploadResult>"
                );
                MockHttpResp::raw(200, "application/xml", xml.into_bytes())
            }
            ("PUT", "/115obj/abc999.mp4") => {
                let q = parse_query_map(&req.query);
                let part_num: usize = q.get("partNumber").unwrap().parse().unwrap();
                let upload_id = q.get("uploadId").unwrap();
                assert_eq!(upload_id, "UP_MOCK_001");
                assert_eq!(
                    req.headers.get("x-oss-security-token").map(String::as_str),
                    Some(expected_sts)
                );
                let content_md5 = req.headers.get("content-md5").unwrap();
                let date = req.headers.get("date").unwrap();
                let expected_auth = oss::sign_v1_authorization(
                    expected_ak,
                    expected_sk,
                    "PUT",
                    content_md5,
                    "",
                    date,
                    &[("x-oss-security-token", expected_sts)],
                    &format!("/{bucket_name}/{object_key}?partNumber={part_num}&uploadId={upload_id}"),
                );
                assert_eq!(
                    req.headers.get("authorization").map(String::as_str),
                    Some(expected_auth.as_str())
                );
                uploaded_parts_ref.lock().unwrap().insert(part_num, req.body);
                MockHttpResp {
                    status: 200,
                    headers: vec![("ETag".to_string(), format!("\"ETAG_PART_{part_num}\""))],
                    body: Vec::new(),
                }
            }
            ("POST", "/115obj/abc999.mp4") if req.query.contains("uploadId=") => {
                let q = parse_query_map(&req.query);
                let upload_id = q.get("uploadId").unwrap();
                assert_eq!(upload_id, "UP_MOCK_001");

                let cb_hdr = req.headers.get("x-oss-callback").unwrap();
                let cbv_hdr = req.headers.get("x-oss-callback-var").unwrap();
                assert_eq!(cb_hdr, &BASE64.encode(cb_raw.as_bytes()));
                assert_eq!(cbv_hdr, &BASE64.encode(cb_var_raw.as_bytes()));

                let content_md5 = req.headers.get("content-md5").unwrap();
                let content_type = req.headers.get("content-type").unwrap();
                let date = req.headers.get("date").unwrap();
                let expected_auth = oss::sign_v1_authorization(
                    expected_ak,
                    expected_sk,
                    "POST",
                    content_md5,
                    content_type,
                    date,
                    &[
                        ("x-oss-callback", cb_hdr),
                        ("x-oss-callback-var", cbv_hdr),
                        ("x-oss-security-token", expected_sts),
                    ],
                    &format!("/{bucket_name}/{object_key}?uploadId={upload_id}"),
                );
                assert_eq!(
                    req.headers.get("authorization").map(String::as_str),
                    Some(expected_auth.as_str())
                );

                let xml_body = String::from_utf8(req.body).unwrap();
                assert!(xml_body.contains("<PartNumber>1</PartNumber><ETag>\"ETAG_PART_1\"</ETag>"));
                assert!(xml_body.contains("<PartNumber>2</PartNumber><ETag>\"ETAG_PART_2\"</ETag>"));
                assert!(xml_body.contains("<PartNumber>3</PartNumber><ETag>\"ETAG_PART_3\"</ETag>"));
                *saw_complete_ref.lock().unwrap() = true;

                MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": true,
                        "data": {
                            "pick_code": "oss_done_115",
                            "file_id": "9990001",
                            "cid": "777888"
                        }
                    }),
                )
            }
            _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
        })
        .await;

        let client = Pan115Client::new(test_endpoints(&base, server_pub56)).unwrap();
        let cancel = CancellationToken::new();
        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);

        client
            .execute_request(
                &env,
                PluginRequest::Upload {
                    file_path: video_path.to_string_lossy().to_string(),
                    file_size: content.len() as u64,
                    match_meta: None,
                    fields: serde_json::json!({
                        "target_cid": "0",
                        "subfolder_name": "PUBGAutoRec",
                        "remote_name": "miramar_win.mp4"
                    }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        assert!(*saw_complete.lock().unwrap());

        // Reassemble uploaded parts and confirm exact byte equality with source file
        let parts_guard = uploaded_parts.lock().unwrap();
        assert_eq!(parts_guard.len(), 3);
        let mut reassembled = Vec::new();
        for p in 1..=3 {
            reassembled.extend_from_slice(parts_guard.get(&p).unwrap());
        }
        assert_eq!(reassembled, content);

        let captured = events.lock().unwrap().clone();
        let upload_bytes: Vec<u64> = captured
            .iter()
            .filter_map(|e| match e {
                PluginEvent::Progress {
                    stage,
                    uploaded_bytes,
                    ..
                } if stage == "uploading" => Some(*uploaded_bytes),
                _ => None,
            })
            .collect();
        assert!(!upload_bytes.is_empty());
        for w in upload_bytes.windows(2) {
            assert!(w[1] >= w[0], "uploading progress must be monotonic: {upload_bytes:?}");
        }
        assert!(captured.iter().any(|e| matches!(
            e,
            PluginEvent::Progress { stage, .. } if stage == "finalizing"
        )));
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::Done {
                url: Some(u),
                message: Some(m)
            }) if u.contains("cid=777888") && m.contains("miramar_win.mp4")
        ));

        // Verify source file untouched
        assert_eq!(std::fs::read(&video_path).unwrap(), content);
    }

    #[tokio::test]
    async fn cookie_override_login_validates_and_saves_only_to_secret_dir() {
        let base = spawn_mock_server(|req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/nav") => {
                let cookie = req.headers.get("cookie").cloned().unwrap_or_default();
                if cookie.contains("UID=u123") && cookie.contains("SEID=s789") {
                    MockHttpResp::json(
                        200,
                        serde_json::json!({
                            "state": true,
                            "data": { "user_id": 123, "user_name": "Cookie用户" }
                        }),
                    )
                } else {
                    MockHttpResp::json(200, serde_json::json!({ "state": false, "errno": 99 }))
                }
            }
            _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
        })
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        let client = Pan115Client::new(test_endpoints(&base, ec115::REMOTE_PUB_KEY)).unwrap();
        let cancel = CancellationToken::new();

        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);
        client
            .execute_request(
                &env,
                PluginRequest::AuthLogin {
                    auth_fields: serde_json::json!({
                        "login_app": "web",
                        "cookie_override": "UID=u123; CID=c456; SEID=s789; KID=k000"
                    }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        let captured = events.lock().unwrap().clone();
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::AuthResult {
                logged_in: true,
                account_name: Some(name),
                ..
            }) if name == "Cookie用户"
        ));

        let settings_raw = std::fs::read_to_string(settings_path(&env)).unwrap();
        assert!(!settings_raw.contains("s789"));
        let cred_raw = std::fs::read_to_string(credential_path(&env)).unwrap();
        assert!(cred_raw.contains("s789"));
    }

    #[tokio::test]
    async fn cancelled_upload_emits_cancelled_error_and_leaves_source_file_untouched() {
        let http_calls = Arc::new(Mutex::new(0usize));
        let http_calls_ref = Arc::clone(&http_calls);
        let base = spawn_mock_server(move |req| {
            *http_calls_ref.lock().unwrap() += 1;
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/app/uploadinfo") => MockHttpResp::json(
                    200,
                    serde_json::json!({
                        "state": true,
                        "user_id": 555001,
                        "userkey": "AABBCCDDEEFF00112233445566778899",
                        "size_limit": 10737418240_i64,
                        "upload_allowed": true
                    }),
                ),
                _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
            }
        })
        .await;

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        save_credential(
            &env,
            &Pan115Credential {
                uid: "1001".into(),
                cid: "C1".into(),
                seid: "S1".into(),
                kid: "K1".into(),
            },
        )
        .unwrap();

        let video_path = tmp.path().join("protected.mp4");
        let original = b"untouched-video-bytes-0123456789".to_vec();
        std::fs::write(&video_path, &original).unwrap();

        let client = Pan115Client::new(test_endpoints(&base, ec115::REMOTE_PUB_KEY)).unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();

        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);
        client
            .execute_request(
                &env,
                PluginRequest::Upload {
                    file_path: video_path.to_string_lossy().to_string(),
                    file_size: original.len() as u64,
                    match_meta: None,
                    fields: serde_json::json!({
                        "target_cid": "0",
                        "subfolder_name": "PUBGAutoRec",
                        "remote_name": "protected.mp4"
                    }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        let captured = events.lock().unwrap().clone();
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::Error { code, .. }) if code == "cancelled"
        ));
        assert_eq!(
            *http_calls.lock().unwrap(),
            0,
            "pre-cancelled upload must not fire any network requests"
        );
        assert_eq!(std::fs::read(&video_path).unwrap(), original);
    }

    #[tokio::test]
    async fn mid_flight_cancel_aborts_slow_upload_info_promptly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let _ = read_mock_http_request(&mut stream).await;
                // Stall for 5s so cancellation must interrupt mid-flight
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        save_credential(
            &env,
            &Pan115Credential {
                uid: "1001".into(),
                cid: "C1".into(),
                seid: "S1".into(),
                kid: "K1".into(),
            },
        )
        .unwrap();

        let video_path = tmp.path().join("slow.mp4");
        std::fs::write(&video_path, b"payload").unwrap();

        let client =
            Pan115Client::new(test_endpoints(&format!("http://{addr}"), ec115::REMOTE_PUB_KEY))
                .unwrap();
        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_trigger.cancel();
        });

        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);
        let started = Instant::now();
        client
            .execute_request(
                &env,
                PluginRequest::Upload {
                    file_path: video_path.to_string_lossy().to_string(),
                    file_size: 7,
                    match_meta: None,
                    fields: serde_json::json!({ "target_cid": "0", "remote_name": "slow.mp4" }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        assert!(
            started.elapsed() < Duration::from_secs(1),
            "mid-flight cancel should abort promptly, took {:?}",
            started.elapsed()
        );
        let captured = events.lock().unwrap().clone();
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::Error { code, .. }) if code == "cancelled"
        ));
        server_task.abort();
    }

    #[tokio::test]
    async fn oss_http_203_callback_failed_emits_error_not_done() {
        let server_secret = SecretKey::from_slice(&[0x66u8; 28]).unwrap();
        let server_pub56 = ec115::public_key_to_raw56(&server_secret.public_key());

        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(&tmp);
        save_credential(
            &env,
            &Pan115Credential {
                uid: "1001".into(),
                cid: "C1".into(),
                seid: "S1".into(),
                kid: "K1".into(),
            },
        )
        .unwrap();

        let video_path = tmp.path().join("cb_fail.mp4");
        let content = vec![0xABu8; 32 * 1024];
        std::fs::write(&video_path, &content).unwrap();

        let base = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/app/uploadinfo") => MockHttpResp::json(
                200,
                serde_json::json!({
                    "state": true,
                    "user_id": 555001,
                    "userkey": "AABBCCDDEEFF00112233445566778899",
                    "size_limit": 10737418240_i64,
                    "upload_allowed": true
                }),
            ),
            ("POST", "/4.0/initupload.php") => {
                let q = parse_query_map(&req.query);
                let (client_pub, _) =
                    ec115::decode_and_verify_token(q.get("k_ec").unwrap()).unwrap();
                let srv_cipher =
                    ec115::derive_server_cipher(&server_secret, &client_pub).unwrap();
                let resp_json = serde_json::json!({
                    "status": 1,
                    "statuscode": 0,
                    "bucket": "fhnfile",
                    "object": "115obj/cb_fail.mp4",
                    "callback": {
                        "callback": "{\"callbackUrl\":\"https://uplb.115.com/cb\"}",
                        "callback_var": "{\"x:file_name\":\"cb_fail.mp4\"}"
                    }
                });
                let enc = srv_cipher
                    .compress_and_encrypt(resp_json.to_string().as_bytes())
                    .unwrap();
                MockHttpResp::raw(200, "application/octet-stream", enc)
            }
            ("GET", "/3.0/gettoken.php") => MockHttpResp::json(
                200,
                serde_json::json!({
                    "StatusCode": "200",
                    "AccessKeyID": "STS.AK",
                    "AccessKeySecret": "SK",
                    "SecurityToken": "TOK"
                }),
            ),
            ("POST", "/115obj/cb_fail.mp4") if req.query.contains("uploads") => MockHttpResp::raw(
                200,
                "application/xml",
                b"<InitiateMultipartUploadResult><UploadId>UP_203</UploadId></InitiateMultipartUploadResult>".to_vec(),
            ),
            ("PUT", "/115obj/cb_fail.mp4") => MockHttpResp {
                status: 200,
                headers: vec![("ETag".to_string(), "\"ETAG1\"".to_string())],
                body: Vec::new(),
            },
            ("POST", "/115obj/cb_fail.mp4") if req.query.contains("uploadId=") => {
                MockHttpResp::raw(
                    203,
                    "application/xml",
                    b"<Error><Code>CallbackFailed</Code><Message>115 callback rejected</Message></Error>".to_vec(),
                )
            }
            _ => MockHttpResp::raw(404, "text/plain", b"not found".to_vec()),
        })
        .await;

        let client = Pan115Client::new(test_endpoints(&base, server_pub56)).unwrap();
        let cancel = CancellationToken::new();
        let events = Arc::new(Mutex::new(Vec::<PluginEvent>::new()));
        let events_ref = Arc::clone(&events);

        client
            .execute_request(
                &env,
                PluginRequest::Upload {
                    file_path: video_path.to_string_lossy().to_string(),
                    file_size: content.len() as u64,
                    match_meta: None,
                    fields: serde_json::json!({ "target_cid": "0", "remote_name": "cb_fail.mp4" }),
                },
                &cancel,
                move |evt| events_ref.lock().unwrap().push(evt),
            )
            .await;

        let captured = events.lock().unwrap().clone();
        assert!(
            !captured.iter().any(|e| matches!(e, PluginEvent::Done { .. })),
            "HTTP 203 CallbackFailed must never emit Done"
        );
        assert!(matches!(
            captured.last(),
            Some(PluginEvent::Error { message, .. })
                if message.contains("203") && message.contains("CallbackFailed")
        ));
    }

    #[tokio::test]
    #[ignore = "Requires live 115 cookie in PAN115_TEST_COOKIE env var"]
    async fn live_pan115_cookie_check() {
        let raw_cookie = std::env::var("PAN115_TEST_COOKIE")
            .expect("Set PAN115_TEST_COOKIE='UID=...; CID=...; SEID=...; KID=...' to run live test");
        let cred = Pan115Credential::from_cookie_str(&raw_cookie).expect("valid cookie format");
        let client = Pan115Client::new(Pan115Endpoints::default()).expect("client");
        let user = client.verify_cookie(&cred).await.expect("verify_cookie");
        assert!(!user.display_name().is_empty());
        let info = client.upload_info(&cred).await.expect("upload_info");
        assert!(info.user_id > 0);
        assert!(!info.userkey.is_empty());
    }
}
