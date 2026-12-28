use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::{self, StreamExt};
use pubgautorec_plugin_sdk::PluginEvent;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, COOKIE, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use crate::auth::{
    map_bili_api_error, map_http_rate_limit, BiliCredential, BiliEndpoints, BiliError,
    WEB_USER_AGENT,
};

const UPOS_CONCURRENCY: usize = 2;
const UPOS_PROFILE: &str = "ugcupos/bup";
const CHUNK_MAX_ATTEMPTS: usize = 3;
const STREAM_SLICE_BYTES: usize = 64 * 1024;
const PROGRESS_THROTTLE_BYTES: u64 = 256 * 1024;
const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Deserialize)]
pub struct PreuploadBucket {
    #[serde(rename = "OK", default)]
    pub ok: i64,
    #[serde(default)]
    pub code: Option<i64>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub biz_id: u64,
    #[serde(default)]
    pub chunk_size: usize,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub upos_uri: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UposUploadResult {
    pub filename: String,
    pub biz_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct UposPart {
    part_number: usize,
    e_tag: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChunkQuery<'a> {
    part_number: usize,
    upload_id: &'a str,
    chunk: usize,
    chunks: usize,
    size: usize,
    start: u64,
    end: u64,
    total: u64,
}

/// Builds the full UPOS upload URL, accepting `//host`, `https://host`, or mock `http://127.0.0.1:port`.
pub fn build_upos_url(endpoint: &str, upos_uri: &str) -> Result<String, BiliError> {
    let ep = endpoint.trim().trim_end_matches('/');
    if ep.is_empty() {
        return Err(BiliError::network("preupload 响应缺少 endpoint"));
    }
    let base = if ep.starts_with("http://") || ep.starts_with("https://") {
        ep.to_string()
    } else if ep.starts_with("//") {
        format!("https:{ep}")
    } else {
        format!("https://{ep}")
    };

    let object_path = upos_uri
        .trim()
        .strip_prefix("upos://")
        .unwrap_or_else(|| upos_uri.trim())
        .trim_start_matches('/');
    if object_path.is_empty() {
        return Err(BiliError::network("preupload 响应缺少 upos_uri"));
    }

    Ok(format!("{base}/{object_path}"))
}

/// Extracts the Bilibili video object key (`filename` without extension) from `upos://bucket/key.mp4`.
pub fn extract_upos_filename(upos_uri: &str) -> Result<String, BiliError> {
    Path::new(upos_uri)
        .file_stem()
        .and_then(OsStr::to_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| BiliError::network(format!("无法从 upos_uri 提取视频文件名: {upos_uri}")))
}

/// Requests UPOS preupload allocation from `GET member.bilibili.com/preupload`.
pub async fn preupload(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
    file_name: &str,
    file_size: u64,
    upcdn: Option<&str>,
    cancel: &CancellationToken,
) -> Result<PreuploadBucket, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }

    let size_str = file_size.to_string();
    let mut query: Vec<(&str, &str)> = vec![
        ("name", file_name),
        ("size", size_str.as_str()),
        ("r", "upos"),
        ("profile", UPOS_PROFILE),
        ("os", "upos"),
        ("ssl", "0"),
        ("version", "2.14.0"),
        ("build", "2140000"),
    ];
    if let Some(cdn) = upcdn.map(str::trim).filter(|c| !c.is_empty() && *c != "auto") {
        query.push(("upcdn", cdn));
        query.push(("zone", "cs"));
        query.push(("probe_version", "20221109"));
    }

    let send_fut = client
        .get(endpoints.member_url("/preupload"))
        .header(USER_AGENT, WEB_USER_AGENT)
        .header(REFERER, "https://member.bilibili.com/")
        .header(COOKIE, cred.cookie_header())
        .query(&query)
        .timeout(Duration::from_secs(30))
        .send();

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
        res = send_fut => res.map_err(|e| BiliError::network(format!("请求 preupload 失败: {e}")))?,
    };

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| BiliError::network(format!("读取 preupload 响应失败: {e}")))?;

    if let Ok(raw_json) = serde_json::from_str::<Value>(&body_text) {
        if let Some(code) = raw_json.get("code").and_then(Value::as_i64) {
            if code != 0 {
                let msg = raw_json
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                return Err(map_bili_api_error(code, msg));
            }
        }
    }

    if !status.is_success() {
        if let Some(rl) = map_http_rate_limit(status, "preupload ", &body_text) {
            return Err(rl);
        }
        return Err(BiliError::network(format!(
            "preupload 返回异常状态 HTTP {status}: {body_text}"
        )));
    }

    let bucket: PreuploadBucket = serde_json::from_str(&body_text)
        .map_err(|e| BiliError::network(format!("解析 preupload 响应失败: {e}")))?;

    if let Some(code) = bucket.code {
        if code != 0 {
            return Err(map_bili_api_error(
                code,
                bucket.message.as_deref().unwrap_or(""),
            ));
        }
    }

    if bucket.ok != 1 {
        return Err(BiliError::network(format!(
            "preupload 返回非成功状态 (OK={}): {body_text}",
            bucket.ok
        )));
    }
    if bucket.chunk_size == 0 {
        return Err(BiliError::network("preupload 返回无效 chunk_size=0"));
    }
    if bucket.auth.is_empty() || bucket.endpoint.is_empty() || bucket.upos_uri.is_empty() {
        return Err(BiliError::network("preupload 响应缺少必要字段 (auth/endpoint/upos_uri)"));
    }

    Ok(bucket)
}

async fn init_upload_session(
    client: &reqwest::Client,
    upos_url: &str,
    auth: &str,
    cancel: &CancellationToken,
) -> Result<String, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }

    let send_fut = client
        .post(format!("{upos_url}?uploads&output=json"))
        .header("X-Upos-Auth", auth)
        .timeout(Duration::from_secs(60))
        .send();

    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
        res = send_fut => res.map_err(|e| BiliError::network(format!("初始化 upos 分片会话失败: {e}")))?,
    };

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|e| BiliError::network(format!("解析 upos uploads 响应失败 (HTTP {status}): {e}")))?;

    if !status.is_success() {
        return Err(BiliError::network(format!(
            "upos uploads 返回 HTTP {status}: {json}"
        )));
    }

    json.get("upload_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| BiliError::network(format!("upos uploads 响应缺少 upload_id: {json}")))
}

async fn read_file_chunk(path: &Path, start: u64, size: usize) -> Result<Bytes, BiliError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| BiliError::invalid_input(format!("打开本地视频文件失败: {e}")))?;
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(|e| BiliError::unknown(format!("定位视频分片偏移失败: {e}")))?;
    let mut buf = vec![0u8; size];
    file.read_exact(&mut buf)
        .await
        .map_err(|e| BiliError::unknown(format!("读取视频分片数据失败: {e}")))?;
    Ok(Bytes::from(buf))
}

fn chunk_timeout(chunk_size: usize) -> Duration {
    const BASE_SECS: u64 = 240;
    const BASE_CHUNK: u64 = 10 * 1024 * 1024;
    let secs = (chunk_size as u64)
        .saturating_mul(BASE_SECS)
        .div_ceil(BASE_CHUNK);
    Duration::from_secs(secs.max(BASE_SECS))
}

async fn merge_upload_parts(
    client: &reqwest::Client,
    upos_url: &str,
    bucket: &PreuploadBucket,
    upload_id: &str,
    file_name: &str,
    parts: &[UposPart],
    cancel: &CancellationToken,
) -> Result<UposUploadResult, BiliError> {
    if cancel.is_cancelled() {
        return Err(BiliError::cancelled("上传已取消"));
    }

    let mut sorted = parts.to_vec();
    sorted.sort_by_key(|p| p.part_number);
    for (idx, part) in sorted.iter().enumerate() {
        if part.part_number != idx + 1 {
            return Err(BiliError::unknown(format!(
                "分片序号不连续: 期望 {}, 实际 {}",
                idx + 1,
                part.part_number
            )));
        }
    }

    let biz_id_str = bucket.biz_id.to_string();
    let merge_query = [
        ("name", file_name),
        ("uploadId", upload_id),
        ("biz_id", biz_id_str.as_str()),
        ("output", "json"),
        ("profile", UPOS_PROFILE),
    ];

    let mut last_err = None;
    for attempt in 0..CHUNK_MAX_ATTEMPTS {
        if cancel.is_cancelled() {
            return Err(BiliError::cancelled("上传已取消"));
        }
        let send_fut = client
            .post(upos_url)
            .header("X-Upos-Auth", &bucket.auth)
            .query(&merge_query)
            .json(&json!({ "parts": sorted }))
            .timeout(Duration::from_secs(60))
            .send();

        let resp_res = tokio::select! {
            _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
            res = send_fut => res,
        };

        match resp_res {
            Ok(resp) => {
                let status = resp.status();
                let body_val = resp.json::<Value>().await;
                match body_val {
                    Ok(val) if status.is_success() && val.get("OK").and_then(Value::as_i64) == Some(1) => {
                        let filename = extract_upos_filename(&bucket.upos_uri)?;
                        return Ok(UposUploadResult {
                            filename,
                            biz_id: bucket.biz_id,
                        });
                    }
                    Ok(val) => {
                        last_err = Some(BiliError::network(format!(
                            "upos 合并分片失败 (HTTP {status}): {val}"
                        )));
                    }
                    Err(e) => {
                        last_err = Some(BiliError::network(format!(
                            "解析 upos 合并分片响应失败 (HTTP {status}): {e}"
                        )));
                    }
                }
            }
            Err(e) => {
                last_err = Some(BiliError::network(format!("upos 合并分片请求失败: {e}")));
            }
        }

        if attempt + 1 < CHUNK_MAX_ATTEMPTS {
            let backoff = Duration::from_millis(500 * (attempt as u64 + 1));
            tokio::select! {
                _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
                _ = tokio::time::sleep(backoff) => {}
            }
        }
    }

    Err(last_err.unwrap_or_else(|| BiliError::network("upos 合并分片失败")))
}

struct ProgressThrottle {
    last_emitted_bytes: u64,
    last_emitted_at: Instant,
    started_at: Instant,
}

struct ChunkProgressTracker {
    chunk_bytes: Vec<AtomicU64>,
    completed_chunks: AtomicUsize,
    total_chunks: usize,
    total_bytes: u64,
    throttle: Mutex<ProgressThrottle>,
    on_progress: Arc<dyn Fn(PluginEvent) + Send + Sync>,
}

impl ChunkProgressTracker {
    fn new<F>(total_chunks: usize, total_bytes: u64, on_progress: F) -> Self
    where
        F: Fn(PluginEvent) + Send + Sync + 'static,
    {
        let now = Instant::now();
        Self {
            chunk_bytes: (0..total_chunks).map(|_| AtomicU64::new(0)).collect(),
            completed_chunks: AtomicUsize::new(0),
            total_chunks,
            total_bytes,
            throttle: Mutex::new(ProgressThrottle {
                last_emitted_bytes: 0,
                last_emitted_at: now,
                started_at: now,
            }),
            on_progress: Arc::new(on_progress),
        }
    }

    fn reset_chunk(&self, idx: usize) {
        self.chunk_bytes[idx].store(0, Ordering::SeqCst);
    }

    fn sum_bytes(&self) -> u64 {
        self.chunk_bytes
            .iter()
            .map(|a| a.load(Ordering::Relaxed))
            .sum::<u64>()
    }

    fn record_in_flight(&self, idx: usize, sent_in_chunk: u64, part_number: usize) {
        self.chunk_bytes[idx].store(sent_in_chunk, Ordering::SeqCst);

        // Cap pre-ack in-flight progress at total_bytes - 1 so 100% is emitted only after
        // the server confirms every chunk PUT with HTTP 2xx.
        let in_flight_cap = if self.total_bytes > 1 {
            self.total_bytes - 1
        } else {
            self.total_bytes
        };
        let raw_total = self.sum_bytes().min(in_flight_cap);

        let Ok(mut guard) = self.throttle.lock() else {
            return;
        };
        let monotonic = raw_total.max(guard.last_emitted_bytes).min(self.total_bytes);
        let now = Instant::now();
        let delta = monotonic.saturating_sub(guard.last_emitted_bytes);
        let elapsed_since_emit = now.duration_since(guard.last_emitted_at);

        let should_emit = delta >= PROGRESS_THROTTLE_BYTES
            || (elapsed_since_emit >= PROGRESS_THROTTLE_INTERVAL && delta > 0)
            || elapsed_since_emit >= Duration::from_secs(10);

        if should_emit {
            guard.last_emitted_bytes = monotonic;
            guard.last_emitted_at = now;
            let elapsed_secs = now
                .duration_since(guard.started_at)
                .as_secs_f64()
                .max(0.001);
            let speed_bps = (monotonic as f64 / elapsed_secs) as u64;
            let percent = ((monotonic as f64 / self.total_bytes as f64) * 100.0).clamp(0.0, 100.0)
                as f32;

            (self.on_progress)(PluginEvent::Progress {
                percent,
                uploaded_bytes: monotonic,
                total_bytes: self.total_bytes,
                speed_bps,
                stage: "uploading".to_string(),
                message: Some(format!("正在上传分片 {part_number}/{}", self.total_chunks)),
            });
        }
    }

    fn record_chunk_confirmed(&self, idx: usize, chunk_len: u64) {
        self.chunk_bytes[idx].store(chunk_len, Ordering::SeqCst);
        let done_count = self.completed_chunks.fetch_add(1, Ordering::SeqCst) + 1;

        let Ok(mut guard) = self.throttle.lock() else {
            return;
        };
        let effective = if done_count >= self.total_chunks {
            self.total_bytes
        } else {
            self.sum_bytes().min(self.total_bytes)
        };
        let monotonic = effective.max(guard.last_emitted_bytes).min(self.total_bytes);
        let now = Instant::now();
        let delta = monotonic.saturating_sub(guard.last_emitted_bytes);
        let interval_elapsed = now.duration_since(guard.last_emitted_at) >= PROGRESS_THROTTLE_INTERVAL;

        if self.total_chunks <= 32
            || done_count >= self.total_chunks
            || delta >= PROGRESS_THROTTLE_BYTES
            || interval_elapsed
        {
            guard.last_emitted_bytes = monotonic;
            guard.last_emitted_at = now;
            let elapsed_secs = now
                .duration_since(guard.started_at)
                .as_secs_f64()
                .max(0.001);
            let speed_bps = (monotonic as f64 / elapsed_secs) as u64;
            let percent = ((monotonic as f64 / self.total_bytes as f64) * 100.0).clamp(0.0, 100.0)
                as f32;

            (self.on_progress)(PluginEvent::Progress {
                percent,
                uploaded_bytes: monotonic,
                total_bytes: self.total_bytes,
                speed_bps,
                stage: "uploading".to_string(),
                message: Some(format!("正在上传分片 {done_count}/{}", self.total_chunks)),
            });
        }
    }
}

fn build_chunk_body(
    data: Bytes,
    chunk_idx: usize,
    part_number: usize,
    cancel: CancellationToken,
    tracker: Arc<ChunkProgressTracker>,
) -> reqwest::Body {
    let slice_stream = stream::unfold(
        (data, 0usize, cancel, tracker),
        move |(bytes, offset, cancel, tracker)| async move {
            if offset >= bytes.len() {
                return None;
            }
            if cancel.is_cancelled() {
                return Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "upload cancelled",
                    )),
                    (bytes, offset, cancel, tracker),
                ));
            }
            let next_offset = (offset + STREAM_SLICE_BYTES).min(bytes.len());
            let slice = bytes.slice(offset..next_offset);
            tracker.record_in_flight(chunk_idx, next_offset as u64, part_number);
            Some((Ok(slice), (bytes, next_offset, cancel, tracker)))
        },
    );
    reqwest::Body::wrap_stream(slice_stream)
}

pub struct UposUploadRequest<'a> {
    pub file_path: &'a Path,
    pub file_size: u64,
    pub upcdn: Option<&'a str>,
}

/// Uploads a local video file to Bilibili UPOS via `preupload` -> `?uploads` -> 2-concurrent `PUT`
/// chunks -> `POST` merge, streaming each chunk in 64 KiB slices with explicit `Content-Length`
/// and emitting monotonic throttled `PluginEvent::Progress` updates.
pub async fn upload_video<F>(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    cred: &BiliCredential,
    req: UposUploadRequest<'_>,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<UposUploadResult, BiliError>
where
    F: Fn(PluginEvent) + Send + Sync + 'static,
{
    let file_path = req.file_path;
    let file_size = req.file_size;
    let upcdn = req.upcdn;

    if file_size == 0 {
        return Err(BiliError::invalid_input("视频文件为空，无法上传"));
    }
    let file_name = file_path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("video.mp4")
        .to_string();

    let bucket = preupload(client, endpoints, cred, &file_name, file_size, upcdn, &cancel).await?;
    let upos_url = build_upos_url(&bucket.endpoint, &bucket.upos_uri)?;
    let upload_id = init_upload_session(client, &upos_url, &bucket.auth, &cancel).await?;

    let chunk_size = bucket.chunk_size;
    let total_chunks = file_size.div_ceil(chunk_size as u64) as usize;

    let mut chunk_specs = Vec::with_capacity(total_chunks);
    for idx in 0..total_chunks {
        let start = (idx as u64) * (chunk_size as u64);
        let end = ((idx as u64 + 1) * (chunk_size as u64)).min(file_size);
        let size = (end - start) as usize;
        chunk_specs.push((idx, start, end, size));
    }

    let tracker = Arc::new(ChunkProgressTracker::new(total_chunks, file_size, on_progress));

    let file_path_owned = file_path.to_path_buf();
    let upos_url_arc = Arc::new(upos_url.clone());
    let auth_arc = Arc::new(bucket.auth.clone());
    let upload_id_arc = Arc::new(upload_id.clone());

    let stream_cancel = cancel.clone();
    let mut chunk_stream = stream::iter(chunk_specs)
        .map(move |(idx, start, end, size)| {
            let client = client.clone();
            let file_path = file_path_owned.clone();
            let upos_url = Arc::clone(&upos_url_arc);
            let auth = Arc::clone(&auth_arc);
            let upload_id = Arc::clone(&upload_id_arc);
            let cancel = stream_cancel.clone();
            let tracker = Arc::clone(&tracker);

            async move {
                if cancel.is_cancelled() {
                    return Err(BiliError::cancelled("上传已取消"));
                }

                let data = read_file_chunk(&file_path, start, size).await?;
                let part_number = idx + 1;
                let query = ChunkQuery {
                    part_number,
                    upload_id: upload_id.as_str(),
                    chunk: idx,
                    chunks: total_chunks,
                    size,
                    start,
                    end,
                    total: file_size,
                };
                let timeout = chunk_timeout(size.max(chunk_size));

                let mut last_err = None;
                let mut succeeded = false;
                for attempt in 0..CHUNK_MAX_ATTEMPTS {
                    if cancel.is_cancelled() {
                        return Err(BiliError::cancelled("上传已取消"));
                    }

                    tracker.reset_chunk(idx);
                    let body = build_chunk_body(
                        data.clone(),
                        idx,
                        part_number,
                        cancel.clone(),
                        Arc::clone(&tracker),
                    );

                    let send_fut = client
                        .put(upos_url.as_str())
                        .header("X-Upos-Auth", auth.as_str())
                        .header(CONTENT_LENGTH, size)
                        .header(CONTENT_TYPE, "application/octet-stream")
                        .query(&query)
                        .timeout(timeout)
                        .body(body)
                        .send();

                    let resp_res = tokio::select! {
                        _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
                        res = send_fut => res,
                    };

                    if cancel.is_cancelled() {
                        return Err(BiliError::cancelled("上传已取消"));
                    }

                    match resp_res {
                        Ok(resp) if resp.status().is_success() => {
                            succeeded = true;
                            break;
                        }
                        Ok(resp) => {
                            let status = resp.status();
                            let body_text = resp.text().await.unwrap_or_default();
                            last_err = Some(BiliError::network(format!(
                                "上传分片 {part_number}/{total_chunks} 失败 (HTTP {status}): {body_text}"
                            )));
                        }
                        Err(e) => {
                            last_err = Some(BiliError::network(format!(
                                "上传分片 {part_number}/{total_chunks} 网络错误: {e}"
                            )));
                        }
                    }

                    if attempt + 1 < CHUNK_MAX_ATTEMPTS {
                        let backoff = Duration::from_millis(400 * (attempt as u64 + 1));
                        tokio::select! {
                            _ = cancel.cancelled() => return Err(BiliError::cancelled("上传已取消")),
                            _ = tokio::time::sleep(backoff) => {}
                        }
                    }
                }

                if !succeeded {
                    return Err(last_err.unwrap_or_else(|| {
                        BiliError::network(format!("上传分片 {part_number}/{total_chunks} 失败"))
                    }));
                }

                tracker.record_chunk_confirmed(idx, size as u64);

                Ok(UposPart {
                    part_number,
                    e_tag: "etag".to_string(),
                })
            }
        })
        .buffer_unordered(UPOS_CONCURRENCY);

    let mut parts = Vec::with_capacity(total_chunks);
    while let Some(part_res) = chunk_stream.next().await {
        parts.push(part_res?);
    }

    merge_upload_parts(
        client,
        &upos_url,
        &bucket,
        &upload_id,
        &file_name,
        &parts,
        &cancel,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::test_http::{spawn_mock_server, test_client, MockResponse};
    use std::collections::BTreeMap;

    fn sample_credential() -> BiliCredential {
        BiliCredential {
            access_token: "tok_test".to_string(),
            refresh_token: "ref_test".to_string(),
            mid: 42,
            expires_in: 3600,
            sessdata: "sess_test".to_string(),
            bili_jct: "csrf_test".to_string(),
            dede_user_id: "42".to_string(),
            cookies: vec![],
            account_name: Some("Tester".to_string()),
            platform: Some("BiliTV".to_string()),
        }
    }

    #[test]
    fn build_upos_url_handles_schemeless_https_and_mock_http() {
        assert_eq!(
            build_upos_url(
                "//upos-sz-upcdnbda2.bilivideo.com",
                "upos://ugcfx2lf/n261228abc.mp4"
            )
            .unwrap(),
            "https://upos-sz-upcdnbda2.bilivideo.com/ugcfx2lf/n261228abc.mp4"
        );
        assert_eq!(
            build_upos_url("http://127.0.0.1:18080", "upos://bucket/video.mp4").unwrap(),
            "http://127.0.0.1:18080/bucket/video.mp4"
        );
        assert_eq!(
            build_upos_url("https://upos.example.com/", "upos://b/clip.mp4").unwrap(),
            "https://upos.example.com/b/clip.mp4"
        );
        assert_eq!(
            extract_upos_filename("upos://ugcfx2lf/n261228abc.mp4").unwrap(),
            "n261228abc"
        );
    }

    #[tokio::test]
    async fn multi_chunk_upload_reports_progress_and_completes() {
        // Prepare deterministic 25,000-byte payload split across 3 chunks (10k + 10k + 5k).
        let payload: Vec<u8> = (0..25_000usize).map(|i| (i % 251) as u8).collect();
        let tmp = tempfile::tempdir().unwrap();
        let video_path = tmp.path().join("pubg_erangel_4kills.mp4");
        std::fs::write(&video_path, &payload).unwrap();

        let received_chunks: Arc<Mutex<BTreeMap<usize, Vec<u8>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let received_chunks_srv = Arc::clone(&received_chunks);
        let merge_body: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let merge_body_srv = Arc::clone(&merge_body);
        let preupload_seen: Arc<Mutex<Option<std::collections::HashMap<String, String>>>> =
            Arc::new(Mutex::new(None));
        let preupload_seen_srv = Arc::clone(&preupload_seen);

        // We need the mock server's own base URL inside preupload response -> use a shared OnceLock/Mutex.
        let server_base_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let server_base_srv = Arc::clone(&server_base_slot);

        let (base_url, server) = spawn_mock_server(move |req| {
            let query = req.query_params();
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/preupload") => {
                    let cookie = req.header("cookie").unwrap_or("");
                    assert!(cookie.contains("SESSDATA=sess_test"), "cookie={cookie}");
                    *preupload_seen_srv.lock().unwrap() = Some(query);
                    let ep = server_base_srv.lock().unwrap().clone();
                    MockResponse::json(&json!({
                        "OK": 1,
                        "auth": "upos_auth_secret_token",
                        "biz_id": 778899,
                        "chunk_size": 10000,
                        "endpoint": ep,
                        "upos_uri": "upos://ugcfx/pubg_key_9527.mp4"
                    }))
                }
                ("POST", "/ugcfx/pubg_key_9527.mp4") if req.raw_query.contains("uploads") => {
                    assert_eq!(
                        req.header("x-upos-auth"),
                        Some("upos_auth_secret_token")
                    );
                    MockResponse::json(&json!({
                        "OK": 1,
                        "bucket": "ugcfx",
                        "key": "/pubg_key_9527.mp4",
                        "upload_id": "upos_upload_id_001"
                    }))
                }
                ("PUT", "/ugcfx/pubg_key_9527.mp4") => {
                    assert_eq!(
                        req.header("x-upos-auth"),
                        Some("upos_auth_secret_token")
                    );
                    assert_eq!(
                        query.get("uploadId").map(String::as_str),
                        Some("upos_upload_id_001")
                    );
                    assert_eq!(query.get("chunks").map(String::as_str), Some("3"));
                    assert_eq!(query.get("total").map(String::as_str), Some("25000"));
                    let part_number: usize = query["partNumber"].parse().unwrap();
                    let chunk_idx: usize = query["chunk"].parse().unwrap();
                    let size: usize = query["size"].parse().unwrap();
                    let start: usize = query["start"].parse().unwrap();
                    let end: usize = query["end"].parse().unwrap();
                    assert_eq!(part_number, chunk_idx + 1);
                    assert_eq!(end - start, size);
                    assert_eq!(req.body.len(), size);

                    received_chunks_srv
                        .lock()
                        .unwrap()
                        .insert(part_number, req.body);
                    MockResponse::text(200, "MULTIPART_PUT_SUCCESS")
                }
                ("POST", "/ugcfx/pubg_key_9527.mp4") => {
                    assert_eq!(
                        req.header("x-upos-auth"),
                        Some("upos_auth_secret_token")
                    );
                    assert_eq!(
                        query.get("uploadId").map(String::as_str),
                        Some("upos_upload_id_001")
                    );
                    assert_eq!(query.get("biz_id").map(String::as_str), Some("778899"));
                    assert_eq!(query.get("output").map(String::as_str), Some("json"));
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    *merge_body_srv.lock().unwrap() = Some(body);
                    MockResponse::json(&json!({ "OK": 1 }))
                }
                _ => MockResponse::text(404, "not found"),
            }
        })
        .await;

        *server_base_slot.lock().unwrap() = base_url.clone();

        let progress_events = Arc::new(Mutex::new(Vec::new()));
        let progress_cb = Arc::clone(&progress_events);

        let result = upload_video(
            &test_client(),
            &BiliEndpoints::mock(base_url),
            &sample_credential(),
            UposUploadRequest {
                file_path: &video_path,
                file_size: payload.len() as u64,
                upcdn: Some("bda2"),
            },
            CancellationToken::new(),
            move |evt| progress_cb.lock().unwrap().push(evt),
        )
        .await
        .expect("multi-chunk upos upload should succeed");

        assert_eq!(result.filename, "pubg_key_9527");
        assert_eq!(result.biz_id, 778899);

        // Verify preupload params.
        let pq = preupload_seen.lock().unwrap().clone().unwrap();
        assert_eq!(pq.get("name").map(String::as_str), Some("pubg_erangel_4kills.mp4"));
        assert_eq!(pq.get("size").map(String::as_str), Some("25000"));
        assert_eq!(pq.get("r").map(String::as_str), Some("upos"));
        assert_eq!(pq.get("os").map(String::as_str), Some("upos"));
        assert_eq!(pq.get("upcdn").map(String::as_str), Some("bda2"));

        // Verify all 3 chunks arrived and reassemble identically.
        let chunks_map = received_chunks.lock().unwrap();
        assert_eq!(chunks_map.len(), 3);
        let mut reassembled = Vec::with_capacity(payload.len());
        for part_num in 1..=3 {
            reassembled.extend_from_slice(&chunks_map[&part_num]);
        }
        assert_eq!(reassembled, payload);

        // Verify merge manifest parts are sorted 1..=3.
        let merge_json = merge_body.lock().unwrap().clone().unwrap();
        assert_eq!(
            merge_json["parts"],
            json!([
                { "partNumber": 1, "eTag": "etag" },
                { "partNumber": 2, "eTag": "etag" },
                { "partNumber": 3, "eTag": "etag" }
            ])
        );

        // Verify monotonic Progress events ending at 100%.
        let events = progress_events.lock().unwrap().clone();
        assert_eq!(events.len(), 3, "expected 3 progress events for 3 chunks");
        let mut prev_bytes = 0u64;
        let mut prev_pct = 0.0f32;
        for evt in &events {
            match evt {
                PluginEvent::Progress {
                    percent,
                    uploaded_bytes,
                    total_bytes,
                    stage,
                    ..
                } => {
                    assert_eq!(*total_bytes, 25_000);
                    assert_eq!(stage, "uploading");
                    assert!(*uploaded_bytes >= prev_bytes);
                    assert!(*percent >= prev_pct);
                    prev_bytes = *uploaded_bytes;
                    prev_pct = *percent;
                }
                other => panic!("unexpected non-progress event: {other:?}"),
            }
        }
        assert_eq!(prev_bytes, 25_000);
        assert!((prev_pct - 100.0).abs() < 0.01);

        server.abort();
    }

    #[tokio::test]
    async fn preupload_maps_http_406_code_601_to_rate_limited() {
        let (base_url, server) = spawn_mock_server(|req| match req.path.as_str() {
            "/preupload" => MockResponse::status_json(
                406,
                &json!({ "code": 601, "message": "上传过快，请稍候" }),
            ),
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let err = preupload(
            &test_client(),
            &BiliEndpoints::mock(base_url),
            &sample_credential(),
            "clip.mp4",
            1024,
            None,
            &CancellationToken::new(),
        )
        .await
        .expect_err("HTTP 406 + code 601 must fail as rate_limited");
        assert_eq!(err.code, "rate_limited");
        server.abort();
    }

    #[tokio::test]
    async fn upload_cancellation_stops_cleanly_without_touching_source_file() {
        let tmp = tempfile::tempdir().unwrap();
        let video_path = tmp.path().join("cancel_me.mp4");
        let content = vec![0xABu8; 4096];
        std::fs::write(&video_path, &content).unwrap();

        let cancel = CancellationToken::new();
        cancel.cancel();

        let err = upload_video(
            &test_client(),
            &BiliEndpoints::mock("http://127.0.0.1:1"),
            &sample_credential(),
            UposUploadRequest {
                file_path: &video_path,
                file_size: content.len() as u64,
                upcdn: None,
            },
            cancel,
            |_| {},
        )
        .await
        .expect_err("pre-cancelled token must abort upload");

        assert_eq!(err.code, "cancelled");
        assert_eq!(std::fs::read(&video_path).unwrap(), content);
    }

    #[tokio::test]
    async fn single_large_chunk_streams_in_flight_progress_and_stays_monotonic_on_retry() {
        // 640 KiB payload uploaded as a single chunk (chunk_size = 10 MiB):
        // must stream multiple in-flight progress updates >= 256 KiB before chunk completion,
        // send explicit Content-Length (not chunked), and never move backwards on retry.
        let payload: Vec<u8> = (0..(640 * 1024usize)).map(|i| (i % 199) as u8).collect();
        let tmp = tempfile::tempdir().unwrap();
        let video_path = tmp.path().join("single_chunk_stream.mp4");
        std::fs::write(&video_path, &payload).unwrap();

        let put_attempts = Arc::new(AtomicUsize::new(0));
        let put_attempts_srv = Arc::clone(&put_attempts);
        let received_body: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let received_body_srv = Arc::clone(&received_body);
        let server_base_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let server_base_srv = Arc::clone(&server_base_slot);

        let (base_url, server) = spawn_mock_server(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/preupload") => {
                let ep = server_base_srv.lock().unwrap().clone();
                MockResponse::json(&json!({
                    "OK": 1,
                    "auth": "stream_auth",
                    "biz_id": 555666,
                    "chunk_size": 10 * 1024 * 1024,
                    "endpoint": ep,
                    "upos_uri": "upos://ugcfx/stream_video_key.mp4"
                }))
            }
            ("POST", "/ugcfx/stream_video_key.mp4") if req.raw_query.contains("uploads") => {
                MockResponse::json(&json!({ "OK": 1, "upload_id": "stream_uid_1" }))
            }
            ("PUT", "/ugcfx/stream_video_key.mp4") => {
                assert_eq!(
                    req.header("content-length"),
                    Some("655360"),
                    "streaming PUT must send explicit Content-Length"
                );
                assert!(
                    req.header("transfer-encoding").is_none(),
                    "streaming PUT must not switch to chunked transfer encoding"
                );
                assert_eq!(req.body.len(), 655_360);
                let attempt = put_attempts_srv.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt == 1 {
                    MockResponse::text(500, "simulated transient error")
                } else {
                    *received_body_srv.lock().unwrap() = req.body;
                    MockResponse::text(200, "OK")
                }
            }
            ("POST", "/ugcfx/stream_video_key.mp4") => MockResponse::json(&json!({ "OK": 1 })),
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        *server_base_slot.lock().unwrap() = base_url.clone();

        let progress_events = Arc::new(Mutex::new(Vec::new()));
        let progress_cb = Arc::clone(&progress_events);

        let res = upload_video(
            &test_client(),
            &BiliEndpoints::mock(base_url),
            &sample_credential(),
            UposUploadRequest {
                file_path: &video_path,
                file_size: payload.len() as u64,
                upcdn: None,
            },
            CancellationToken::new(),
            move |evt| progress_cb.lock().unwrap().push(evt),
        )
        .await
        .expect("retried streaming single-chunk upload should succeed");

        assert_eq!(res.filename, "stream_video_key");
        assert_eq!(put_attempts.load(Ordering::SeqCst), 2);
        assert_eq!(*received_body.lock().unwrap(), payload);

        let events = progress_events.lock().unwrap().clone();
        assert!(
            events.len() >= 3,
            "expected >= 3 streaming+confirmed progress events for 640 KiB single chunk, got {}",
            events.len()
        );

        let mut prev_bytes = 0u64;
        let mut prev_pct = 0.0f32;
        for evt in &events {
            if let PluginEvent::Progress {
                percent,
                uploaded_bytes,
                total_bytes,
                ..
            } = evt
            {
                assert_eq!(*total_bytes, 655_360);
                assert!(
                    *uploaded_bytes >= prev_bytes,
                    "progress rolled backwards on retry: {uploaded_bytes} < {prev_bytes}"
                );
                assert!(
                    *percent >= prev_pct,
                    "percent rolled backwards on retry: {percent} < {prev_pct}"
                );
                prev_bytes = *uploaded_bytes;
                prev_pct = *percent;
            }
        }
        assert_eq!(prev_bytes, 655_360);
        assert!((prev_pct - 100.0).abs() < 0.01);

        server.abort();
    }

    #[tokio::test]
    async fn preupload_maps_non_json_http_406_and_429_to_rate_limited() {
        let mode = Arc::new(AtomicUsize::new(0));
        let mode_srv = Arc::clone(&mode);

        let (base_url, server) = spawn_mock_server(move |req| match req.path.as_str() {
            "/preupload" => match mode_srv.load(Ordering::SeqCst) {
                0 => MockResponse::text(406, "<html>Not Acceptable</html>"),
                1 => MockResponse::text(429, ""),
                _ => MockResponse::status_json(406, &json!({ "message": "too fast, no code" })),
            },
            _ => MockResponse::text(404, "not found"),
        })
        .await;

        let client = test_client();
        let endpoints = BiliEndpoints::mock(base_url);
        let cred = sample_credential();
        let cancel = CancellationToken::new();

        for case in 0..3 {
            mode.store(case, Ordering::SeqCst);
            let err = preupload(&client, &endpoints, &cred, "clip.mp4", 1024, None, &cancel)
                .await
                .expect_err("HTTP 406/429 without JSON code must fail");
            assert_eq!(
                err.code, "rate_limited",
                "case {case} must map to rate_limited, got {err:?}"
            );
        }

        server.abort();
    }
}
