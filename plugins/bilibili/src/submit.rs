use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use reqwest::header::{COOKIE, ORIGIN, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::auth::{
    map_bili_api_error, map_http_rate_limit, now_unix_secs, sign_bilitv_query, BiliCredential,
    BiliEndpoints, BiliError, BILITV_APPKEY, BILITV_APPSEC, BILITV_APP_USER_AGENT, WEB_USER_AGENT,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitApi {
    App,
    Web,
}

impl SubmitApi {
    pub fn from_str_lossy(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("web") {
            Self::Web
        } else {
            Self::App
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StudioVideo {
    pub filename: String,
    pub title: String,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StudioSubtitle {
    pub open: i8,
    pub lan: String,
}

/// Submission payload aligned with upstream `biliup/biliup` `Studio` JSON schema.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StudioPayload {
    pub copyright: u8,
    pub source: String,
    pub tid: u16,
    pub cover: String,
    pub title: String,
    pub desc_format_id: u32,
    pub desc: String,
    pub dynamic: String,
    pub subtitle: StudioSubtitle,
    pub tag: String,
    pub videos: Vec<StudioVideo>,
    pub open_subtitle: bool,
    pub interactive: u8,
    pub dolby: u8,
    pub lossless_music: u8,
    pub no_reprint: u8,
    pub charging_pay: u8,
    pub up_selection_reply: bool,
    pub up_close_reply: bool,
    pub up_close_danmu: bool,
}

impl StudioPayload {
    pub fn new(
        filename: String,
        title: &str,
        tid: u16,
        tag: &str,
        desc: &str,
        cover: String,
    ) -> Self {
        let clean_title = truncate_chars(title.trim(), 80);
        let safe_title = if clean_title.is_empty() {
            truncate_chars(&filename, 80)
        } else {
            clean_title
        };
        let normalized_tag = normalize_tags(tag);

        Self {
            copyright: 1,
            source: String::new(),
            tid,
            cover,
            title: safe_title.clone(),
            desc_format_id: 0,
            desc: desc.trim().to_string(),
            dynamic: String::new(),
            subtitle: StudioSubtitle::default(),
            tag: normalized_tag,
            videos: vec![StudioVideo {
                filename,
                title: safe_title,
                desc: String::new(),
            }],
            open_subtitle: false,
            interactive: 0,
            dolby: 0,
            lossless_music: 0,
            no_reprint: 0,
            charging_pay: 0,
            up_selection_reply: false,
            up_close_reply: false,
            up_close_danmu: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitResult {
    pub url: String,
    pub bvid: Option<String>,
    pub aid: Option<u64>,
}

/// Truncates a string to at most `max_chars` Unicode scalar values (Bilibili title limit = 80).
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    if max_chars <= 3 {
        return input.chars().take(max_chars).collect();
    }
    let prefix: String = input.chars().take(max_chars - 3).collect();
    format!("{prefix}...")
}

/// Normalizes comma/semicolon-separated Bilibili tags (max 10 unique tags).
pub fn normalize_tags(raw: &str) -> String {
    let mut seen = HashSet::new();
    let mut tags = Vec::new();
    for piece in raw.split([',', '，', ';', '；']) {
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            continue;
        }
        let clean = truncate_chars(trimmed, 20);
        if seen.insert(clean.to_lowercase()) {
            tags.push(clean);
            if tags.len() >= 10 {
                break;
            }
        }
    }
    if tags.is_empty() {
        "PUBG,绝地求生".to_string()
    } else {
        tags.join(",")
    }
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn run_ffmpeg_frame_extract(
    ffmpeg_bin: &Path,
    video_path: &Path,
    timestamp: &str,
    output_path: &Path,
    cancel: &CancellationToken,
) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err("cancelled".to_string());
    }

    let mut cmd = tokio::process::Command::new(ffmpeg_bin);
    cmd.arg("-y")
        .arg("-ss")
        .arg(timestamp)
        .arg("-i")
        .arg(video_path)
        .arg("-vframes")
        .arg("1")
        .arg("-q:v")
        .arg("4")
        .arg(output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 ffmpeg 失败 ({}): {e}", ffmpeg_bin.display()))?;

    let output = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelled".to_string()),
        res = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output()) => {
            match res {
                Ok(Ok(out)) => out,
                Ok(Err(e)) => return Err(format!("等待 ffmpeg 结束失败: {e}")),
                Err(_) => return Err("ffmpeg 截取封面超时".to_string()),
            }
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffmpeg 截取封面退出异常 ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let meta = std::fs::metadata(output_path)
        .map_err(|e| format!("ffmpeg 未生成封面文件: {e}"))?;
    if meta.len() == 0 {
        return Err("ffmpeg 生成的封面文件为空".to_string());
    }
    Ok(())
}

/// Extracts a JPEG cover frame at 00:00:02 (falling back to 00:00:00 for short clips) using `ffmpeg`.
pub async fn extract_cover_frame(
    ffmpeg_bin: &Path,
    video_path: &Path,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp_path = std::env::temp_dir().join(format!(
        "pubgautorec-bili-cover-{}-{}.jpg",
        std::process::id(),
        nanos
    ));
    let _guard = TempFileGuard(tmp_path.clone());

    if let Err(first_err) =
        run_ffmpeg_frame_extract(ffmpeg_bin, video_path, "00:00:02", &tmp_path, cancel).await
    {
        if cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        // Retry at t=0 for clips shorter than 2 seconds.
        run_ffmpeg_frame_extract(ffmpeg_bin, video_path, "00:00:00", &tmp_path, cancel)
            .await
            .map_err(|second_err| format!("{first_err}; retry 00:00:00 failed: {second_err}"))?;
    }

    std::fs::read(&tmp_path).map_err(|e| format!("读取截取的封面 JPEG 失败: {e}"))
}

/// Uploads JPEG bytes to `POST member.bilibili.com/x/vu/web/cover/up` and returns the cover URL.
pub async fn upload_cover(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
    jpeg_bytes: &[u8],
    cancel: &CancellationToken,
) -> Result<String, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }
    if jpeg_bytes.is_empty() {
        return Err(BiliError::invalid_input("封面数据为空"));
    }

    let encoded = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(jpeg_bytes)
    );

    let send_fut = client
        .post(endpoints.member_url("/x/vu/web/cover/up"))
        .header(USER_AGENT, WEB_USER_AGENT)
        .header(REFERER, "https://member.bilibili.com/")
        .header(COOKIE, cred.cookie_header())
        .form(&[("cover", encoded.as_str()), ("csrf", cred.bili_jct.as_str())])
        .timeout(Duration::from_secs(30))
        .send();

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
        res = send_fut => res.map_err(|e| BiliError::network(format!("上传封面请求失败: {e}")))?,
    };

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| BiliError::network(format!("读取封面上传响应失败: {e}")))?;

    if !status.is_success() {
        return Err(BiliError::network(format!(
            "封面上传失败 (HTTP {status}): {body_text}"
        )));
    }

    let json: Value = serde_json::from_str(&body_text)
        .map_err(|e| BiliError::network(format!("解析封面上传响应失败: {e}")))?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json.get("message").and_then(Value::as_str).unwrap_or("");
        return Err(map_bili_api_error(code, msg));
    }

    json.get("data")
        .and_then(|d| d.get("url"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| BiliError::unknown("封面上传响应缺少 data.url"))
}

/// Best-effort automatic cover extraction and upload.
///
/// Missing `ffmpeg_bin`, extraction failure, or cover upload failure logs to `stderr` and returns
/// `Ok(None)` so video submission proceeds cleanly without failing the upload.
/// Cancellation is still propagated immediately.
pub async fn try_extract_and_upload_cover(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
    ffmpeg_bin: Option<&Path>,
    video_path: &Path,
    cancel: &CancellationToken,
) -> Result<Option<String>, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }

    let Some(ffmpeg_path) = ffmpeg_bin else {
        eprintln!("[bilibili] PUBGAUTOREC_FFMPEG_BIN 未配置，已跳过自动封面截取");
        return Ok(None);
    };

    let jpeg_bytes = match extract_cover_frame(ffmpeg_path, video_path, cancel).await {
        Ok(bytes) => bytes,
        Err(_) if cancel.is_cancelled() => return Err(BiliError::cancelled("上传已取消")),
        Err(err) => {
            eprintln!("[bilibili] 自动截取视频封面失败，已跳过封面继续投稿: {err}");
            return Ok(None);
        }
    };

    match upload_cover(client, endpoints, cred, &jpeg_bytes, cancel).await {
        Ok(url) => Ok(Some(url)),
        Err(err) if err.code == "cancelled" => Err(err),
        Err(err) => {
            eprintln!(
                "[bilibili] 上传视频封面失败，已跳过封面继续投稿: {}",
                err.message
            );
            Ok(None)
        }
    }
}

/// Submits the uploaded video archive to Bilibili via `/x/vu/app/add` (default) or
/// `/x/vu/web/add/v3` (optional fallback).
pub async fn submit_video(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
    studio: &StudioPayload,
    mode: SubmitApi,
    cancel: &CancellationToken,
) -> Result<SubmitResult, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }

    let resp = match mode {
        SubmitApi::App => {
            let ts = now_unix_secs().to_string();
            let (signed_query, _sign) = sign_bilitv_query(
                &[
                    ("access_key", cred.access_token.as_str()),
                    ("appkey", BILITV_APPKEY),
                    ("build", "7800300"),
                    ("c_locale", "zh-Hans_CN"),
                    ("channel", "bili"),
                    ("disable_rcmd", "0"),
                    ("mobi_app", "android"),
                    ("platform", "android"),
                    ("s_locale", "zh-Hans_CN"),
                    (
                        "statistics",
                        "\"appId\":1,\"platform\":3,\"version\":\"7.80.0\",\"abtest\":\"\"",
                    ),
                    ("ts", ts.as_str()),
                ],
                BILITV_APPSEC,
            );
            let url = format!("{}?{signed_query}", endpoints.member_url("/x/vu/app/add"));
            let send_fut = client
                .post(url)
                .header(USER_AGENT, BILITV_APP_USER_AGENT)
                .json(studio)
                .timeout(Duration::from_secs(60))
                .send();
            tokio::select! {
                _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
                res = send_fut => res.map_err(|e| BiliError::network(format!("App 接口投稿请求失败: {e}")))?,
            }
        }
        SubmitApi::Web => {
            let ts_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .to_string();
            let url = format!(
                "{}?t={}&csrf={}",
                endpoints.member_url("/x/vu/web/add/v3"),
                ts_ms,
                urlencoding::encode(&cred.bili_jct)
            );
            let send_fut = client
                .post(url)
                .header(USER_AGENT, WEB_USER_AGENT)
                .header(COOKIE, cred.cookie_header())
                .header(
                    REFERER,
                    "https://member.bilibili.com/platform/upload/video/frame",
                )
                .header(ORIGIN, "https://member.bilibili.com")
                .json(studio)
                .timeout(Duration::from_secs(60))
                .send();
            tokio::select! {
                _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
                res = send_fut => res.map_err(|e| BiliError::network(format!("Web 接口投稿请求失败: {e}")))?,
            }
        }
    };

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| BiliError::network(format!("读取投稿响应失败 (HTTP {status}): {e}")))?;

    let json: Value = match serde_json::from_str(&body_text) {
        Ok(val) => val,
        Err(e) => {
            if let Some(rl) = map_http_rate_limit(status, "投稿接口", &body_text) {
                return Err(rl);
            }
            return Err(BiliError::network(format!(
                "解析投稿响应 JSON 失败 (HTTP {status}): {e}; body={body_text}"
            )));
        }
    };

    let Some(code) = json.get("code").and_then(Value::as_i64) else {
        if let Some(rl) = map_http_rate_limit(status, "投稿接口", &body_text) {
            return Err(rl);
        }
        return Err(BiliError::network(format!(
            "投稿响应缺少 code 字段 (HTTP {status}): {body_text}"
        )));
    };
    let message = json.get("message").and_then(Value::as_str).unwrap_or("");
    if code != 0 {
        return Err(map_bili_api_error(code, message));
    }

    let data = json.get("data").unwrap_or(&Value::Null);
    let bvid = data
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let aid = data.get("aid").and_then(Value::as_u64);

    let url = if let Some(ref bv) = bvid {
        format!("https://www.bilibili.com/video/{bv}")
    } else if let Some(av) = aid {
        format!("https://www.bilibili.com/video/av{av}")
    } else {
        "https://member.bilibili.com/platform/upload-manager/article".to_string()
    };

    Ok(SubmitResult { url, bvid, aid })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::md5_hex;
    use crate::auth::test_http::{spawn_mock_server, test_client, MockResponse};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn sample_credential() -> BiliCredential {
        BiliCredential {
            access_token: "app_access_key_123".to_string(),
            refresh_token: "ref_123".to_string(),
            mid: 10086,
            expires_in: 2592000,
            sessdata: "sess_abc".to_string(),
            bili_jct: "csrf_jct_789".to_string(),
            dede_user_id: "10086".to_string(),
            cookies: vec![],
            account_name: Some("吃鸡玩家".to_string()),
            platform: Some("BiliTV".to_string()),
        }
    }

    fn verify_bilitv_query_sig(raw_query: &str) -> bool {
        let Some((base, sig)) = raw_query.rsplit_once("&sign=") else {
            return false;
        };
        md5_hex(format!("{base}{BILITV_APPSEC}").as_bytes()) == sig
    }

    #[tokio::test]
    async fn submits_via_app_add_and_maps_rate_limit_and_risk_control_codes() {
        let next_app_code: Arc<Mutex<(i64, String)>> = Arc::new(Mutex::new((0, "0".to_string())));
        let next_app_code_srv = Arc::clone(&next_app_code);

        let (base_url, server) = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/x/vu/web/cover/up") => {
                let cookie = req.header("cookie").unwrap_or("");
                assert!(cookie.contains("SESSDATA=sess_abc"), "cookie={cookie}");
                let form = req.form_params();
                assert_eq!(form.get("csrf").map(String::as_str), Some("csrf_jct_789"));
                let cover = form.get("cover").map(String::as_str).unwrap_or("");
                assert!(
                    cover.starts_with("data:image/jpeg;base64,"),
                    "cover must be data URI: {cover}"
                );
                MockResponse::json(&json!({
                    "code": 0,
                    "message": "0",
                    "data": { "url": "https://archive.biliimg.com/bfs/archive/mock_cover.jpg" }
                }))
            }
            ("POST", "/x/vu/app/add") => {
                assert!(
                    verify_bilitv_query_sig(&req.raw_query),
                    "invalid BiliTV signature on /x/vu/app/add: {}",
                    req.raw_query
                );
                let query = req.query_params();
                assert_eq!(
                    query.get("access_key").map(String::as_str),
                    Some("app_access_key_123")
                );
                assert_eq!(query.get("appkey").map(String::as_str), Some(BILITV_APPKEY));

                let body: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(body["copyright"], 1);
                assert_eq!(body["tid"], 171);
                assert_eq!(body["videos"][0]["filename"], "pubg_key_9527");

                let (code, msg) = next_app_code_srv.lock().unwrap().clone();
                if code == 0 {
                    MockResponse::json(&json!({
                        "code": 0,
                        "message": "0",
                        "data": {
                            "aid": 170001,
                            "bvid": "BV1xx411c7mD"
                        }
                    }))
                } else {
                    MockResponse::json(&json!({
                        "code": code,
                        "message": msg,
                        "data": null
                    }))
                }
            }
            ("POST", "/x/vu/web/add/v3") => {
                let cookie = req.header("cookie").unwrap_or("");
                assert!(cookie.contains("SESSDATA=sess_abc"));
                let query = req.query_params();
                assert_eq!(query.get("csrf").map(String::as_str), Some("csrf_jct_789"));
                assert!(query.contains_key("t"));
                MockResponse::json(&json!({
                    "code": 0,
                    "message": "0",
                    "data": {
                        "aid": 223344,
                        "bvid": "BV1web9999999"
                    }
                }))
            }
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let client = test_client();
        let endpoints = BiliEndpoints::mock(base_url);
        let cred = sample_credential();
        let cancel = CancellationToken::new();

        // 1. Cover upload returns Bilibili image URL.
        let cover_url = upload_cover(&client, &endpoints, &cred, b"\xff\xd8\xffmock-jpeg", &cancel)
            .await
            .expect("cover upload should succeed");
        assert_eq!(
            cover_url,
            "https://archive.biliimg.com/bfs/archive/mock_cover.jpg"
        );

        // 2. Successful /x/vu/app/add submission returns video URL.
        let studio = StudioPayload::new(
            "pubg_key_9527".to_string(),
            "PUBG Erangel 4杀下饭/高光实录",
            171,
            "PUBG，绝地求生, 下饭操作, pubg",
            "PUBGAutoRec 本地录制导出",
            cover_url,
        );
        assert_eq!(studio.tag, "PUBG,绝地求生,下饭操作");

        let ok = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::App, &cancel)
            .await
            .expect("app/add code 0 should succeed");
        assert_eq!(ok.url, "https://www.bilibili.com/video/BV1xx411c7mD");
        assert_eq!(ok.bvid.as_deref(), Some("BV1xx411c7mD"));

        // 3. Rate-limit error code mapping: 406 and 601 -> "rate_limited".
        for (code, msg) in [(406, "投稿过于频繁"), (601, "操作太快")] {
            *next_app_code.lock().unwrap() = (code, msg.to_string());
            let err = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::App, &cancel)
                .await
                .expect_err("rate limit code must return error");
            assert_eq!(err.code, "rate_limited", "code {code} must map to rate_limited");
        }

        // 4. Risk-control error code mapping: 21540, 21015, 21545 -> "risk_control" with Chinese guidance.
        for (code, msg) in [
            (21540, "需要人机验证"),
            (21015, "投稿受限"),
            (21545, "触发安全风控"),
        ] {
            *next_app_code.lock().unwrap() = (code, msg.to_string());
            let err = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::App, &cancel)
                .await
                .expect_err("risk control code must return error");
            assert_eq!(err.code, "risk_control", "code {code} must map to risk_control");
            assert!(
                err.message.contains("App 接口"),
                "expected Chinese netcafe guidance in message: {}",
                err.message
            );
        }

        // 5. Auth error code mapping: -101 -> "auth_required".
        *next_app_code.lock().unwrap() = (-101, "账号未登录".to_string());
        let auth_err = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::App, &cancel)
            .await
            .expect_err("-101 must return auth_required");
        assert_eq!(auth_err.code, "auth_required");

        // 6. Optional Web API fallback (/x/vu/web/add/v3).
        let web_ok = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::Web, &cancel)
            .await
            .expect("web/add/v3 should succeed");
        assert_eq!(web_ok.url, "https://www.bilibili.com/video/BV1web9999999");

        // 7. Auto-cover degrades gracefully when ffmpeg is missing or invalid.
        let tmp = tempfile::tempdir().unwrap();
        let fake_video = tmp.path().join("dummy.mp4");
        std::fs::write(&fake_video, b"not-a-real-video").unwrap();

        let no_ffmpeg =
            try_extract_and_upload_cover(&client, &endpoints, &cred, None, &fake_video, &cancel)
                .await
                .expect("missing ffmpeg must not fail upload");
        assert_eq!(no_ffmpeg, None);

        let missing_bin = tmp.path().join("nonexistent-ffmpeg-binary");
        let bad_ffmpeg = try_extract_and_upload_cover(
            &client,
            &endpoints,
            &cred,
            Some(&missing_bin),
            &fake_video,
            &cancel,
        )
        .await
        .expect("broken ffmpeg must gracefully skip cover");
        assert_eq!(bad_ffmpeg, None);

        server.abort();
    }

    #[test]
    fn title_truncation_respects_unicode_char_boundary() {
        let long_cn = "绝".repeat(90);
        let truncated = truncate_chars(&long_cn, 80);
        assert_eq!(truncated.chars().count(), 80);
        assert!(truncated.ends_with("..."));
    }

    #[tokio::test]
    async fn submit_maps_non_json_http_406_and_429_to_rate_limited() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mode = Arc::new(AtomicUsize::new(0));
        let mode_srv = Arc::clone(&mode);

        let (base_url, server) = spawn_mock_server(move |req| match req.path.as_str() {
            "/x/vu/app/add" | "/x/vu/web/add/v3" => match mode_srv.load(Ordering::SeqCst) {
                0 => MockResponse::text(406, "<html>406 Not Acceptable</html>"),
                1 => MockResponse::text(429, ""),
                _ => MockResponse::status_json(429, &json!({ "message": "too many requests" })),
            },
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let client = test_client();
        let endpoints = BiliEndpoints::mock(base_url);
        let cred = sample_credential();
        let cancel = CancellationToken::new();
        let studio = StudioPayload::new(
            "video_key".to_string(),
            "PUBG 实录",
            171,
            "PUBG",
            "",
            String::new(),
        );

        for case in 0..3 {
            mode.store(case, Ordering::SeqCst);
            let app_err = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::App, &cancel)
                .await
                .expect_err("HTTP 406/429 must fail on app/add");
            assert_eq!(
                app_err.code, "rate_limited",
                "app case {case} must map to rate_limited, got {app_err:?}"
            );

            let web_err = submit_video(&client, &endpoints, &cred, &studio, SubmitApi::Web, &cancel)
                .await
                .expect_err("HTTP 406/429 must fail on web/add/v3");
            assert_eq!(
                web_err.code, "rate_limited",
                "web case {case} must map to rate_limited, got {web_err:?}"
            );
        }

        server.abort();
    }
}
