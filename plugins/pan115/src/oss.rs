//! Pure-Rust Aliyun OSS V1 HMAC-SHA1 request signing and sequential Multipart Uploader
//! tailored for 115 Netdisk's OSS STS + Callback completion pipeline.

use std::io::Cursor;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use bytes::Bytes;
use chrono::Utc;
use hmac::{Hmac, Mac};
use md5::{Digest as Md5Digest, Md5};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_LENGTH, CONTENT_TYPE, DATE, USER_AGENT};
use reqwest::Client;
use sha1::Sha1;
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf, SeekFrom};
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;

type HmacSha1 = Hmac<Sha1>;

pub const DEFAULT_OSS_ENDPOINT: &str = "cn-shenzhen.oss.aliyuncs.com";
pub const OSS_USER_AGENT: &str = "aliyun-sdk-android/2.9.1";
pub const DEFAULT_PART_SIZE: u64 = 10 * 1024 * 1024; // 10 MiB
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_MIN_BYTES: u64 = 256 * 1024;
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(200);
const MAX_OSS_PARTS: u64 = 10_000;
const PART_MAX_RETRIES: usize = 3;

#[derive(Debug, Clone)]
pub struct OssCredentials {
    pub access_key_id: String,
    pub access_key_secret: String,
    pub security_token: String,
}

#[derive(Debug, Clone)]
pub struct OssUploadParams {
    pub endpoint: String,
    pub bucket: String,
    pub object: String,
    pub callback: String,
    pub callback_var: String,
    pub part_size: u64,
}

impl OssUploadParams {
    pub fn new(
        endpoint: impl Into<String>,
        bucket: impl Into<String>,
        object: impl Into<String>,
        callback: impl Into<String>,
        callback_var: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            object: object.into(),
            callback: callback.into(),
            callback_var: callback_var.into(),
            part_size: DEFAULT_PART_SIZE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OssProgress {
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub stage: &'static str,
    pub message: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct OssUploadOutcome {
    pub pick_code: Option<String>,
    pub file_id: Option<String>,
    pub raw_body: String,
}

#[derive(Debug)]
pub enum OssError {
    Cancelled,
    Auth(String),
    Network(String),
    Protocol(String),
}

impl std::fmt::Display for OssError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OssError::Cancelled => write!(f, "上传已取消"),
            OssError::Auth(m) => write!(f, "OSS 鉴权失败：{m}"),
            OssError::Network(m) => write!(f, "OSS 网络错误：{m}"),
            OssError::Protocol(m) => write!(f, "OSS 协议错误：{m}"),
        }
    }
}

/// Computes the Aliyun OSS V1 `Authorization` header value:
/// `OSS <access_key_id>:<base64(HMAC-SHA1(access_key_secret, StringToSign))>`.
///
/// `oss_headers` entries are lowercased, trimmed, and lexicographically sorted by key.
#[allow(clippy::too_many_arguments)]
pub fn sign_v1_authorization(
    access_key_id: &str,
    access_key_secret: &str,
    method: &str,
    content_md5: &str,
    content_type: &str,
    date: &str,
    oss_headers: &[(&str, &str)],
    canonicalized_resource: &str,
) -> String {
    let mut normalized: Vec<(String, String)> = oss_headers
        .iter()
        .filter_map(|(k, v)| {
            let lower = k.trim().to_ascii_lowercase();
            if lower.starts_with("x-oss-") {
                Some((lower, v.trim().to_string()))
            } else {
                None
            }
        })
        .collect();
    normalized.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut canon_headers = String::new();
    for (k, v) in &normalized {
        canon_headers.push_str(k);
        canon_headers.push(':');
        canon_headers.push_str(v);
        canon_headers.push('\n');
    }

    let string_to_sign = format!(
        "{}\n{}\n{}\n{}\n{}{}",
        method.to_ascii_uppercase(),
        content_md5,
        content_type,
        date,
        canon_headers,
        canonicalized_resource
    );

    let mut mac =
        HmacSha1::new_from_slice(access_key_secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(string_to_sign.as_bytes());
    let sig = BASE64.encode(mac.finalize().into_bytes());
    format!("OSS {access_key_id}:{sig}")
}

/// Formats the current UTC time in RFC 1123 GMT format required by Aliyun OSS `Date` header.
pub fn format_http_date() -> String {
    Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Encodes each `/`-separated object key segment while preserving path separators.
pub fn encode_object_path(object: &str) -> String {
    let trimmed = object.trim_start_matches('/');
    trimmed
        .split('/')
        .map(|seg| urlencoding::encode(seg).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Builds an OSS request URL. Uses virtual-hosted style (`https://{bucket}.{endpoint}/{object}`)
/// for real Aliyun OSS endpoints and path-style (`http://127.0.0.1:port/{object}`) for local
/// mock HTTP servers so tests do not depend on wildcard DNS.
pub fn build_oss_url(endpoint: &str, bucket: &str, object: &str, query: &str) -> String {
    let ep = endpoint.trim().trim_end_matches('/');
    let encoded_obj = encode_object_path(object);

    let (scheme, host_port) = if let Some(rest) = ep.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = ep.strip_prefix("http://") {
        ("http", rest)
    } else {
        ("https", ep)
    };

    let host_only = host_port.split('/').next().unwrap_or(host_port);
    let is_local_mock = scheme == "http"
        || host_only.starts_with("127.0.0.1")
        || host_only.starts_with("localhost")
        || host_only.starts_with("[::1]");

    let base = if is_local_mock || host_only.starts_with(&format!("{bucket}.")) {
        format!("{scheme}://{host_port}/{encoded_obj}")
    } else {
        format!("{scheme}://{bucket}.{host_port}/{encoded_obj}")
    };

    if query.is_empty() {
        base
    } else {
        format!("{base}?{query}")
    }
}

/// Builds the V1 CanonicalizedResource string (`/{bucket}/{object}?{subresource}`).
pub fn canonicalized_resource(bucket: &str, object: &str, subresource: &str) -> String {
    let obj = object.trim_start_matches('/');
    if subresource.is_empty() {
        format!("/{bucket}/{obj}")
    } else {
        format!("/{bucket}/{obj}?{subresource}")
    }
}

/// Extracts `<UploadId>...</UploadId>` from an InitiateMultipartUpload XML response.
pub fn parse_upload_id_xml(xml: &str) -> Result<String, OssError> {
    let start_tag = "<UploadId>";
    let end_tag = "</UploadId>";
    let start = xml
        .find(start_tag)
        .ok_or_else(|| OssError::Protocol(format!("missing <UploadId> in OSS response: {xml}")))?
        + start_tag.len();
    let rest = &xml[start..];
    let end = rest
        .find(end_tag)
        .ok_or_else(|| OssError::Protocol(format!("missing </UploadId> in OSS response: {xml}")))?;
    let id = rest[..end].trim();
    if id.is_empty() {
        return Err(OssError::Protocol(
            "empty <UploadId> in OSS response".to_string(),
        ));
    }
    Ok(id.to_string())
}

/// Builds `<CompleteMultipartUpload><Part>...</Part></CompleteMultipartUpload>` XML body.
pub fn build_complete_multipart_xml(parts: &[(usize, String)]) -> String {
    let mut sorted = parts.to_vec();
    sorted.sort_by_key(|(num, _)| *num);

    let mut xml = String::from("<CompleteMultipartUpload>");
    for (part_num, etag) in sorted {
        let escaped_etag = etag
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        xml.push_str("<Part><PartNumber>");
        xml.push_str(&part_num.to_string());
        xml.push_str("</PartNumber><ETag>");
        xml.push_str(&escaped_etag);
        xml.push_str("</ETag></Part>");
    }
    xml.push_str("</CompleteMultipartUpload>");
    xml
}

fn content_md5_b64(data: &[u8]) -> String {
    let mut hasher = Md5::new();
    hasher.update(data);
    BASE64.encode(hasher.finalize())
}

fn build_signed_headers(
    creds: &OssCredentials,
    method: &str,
    content_md5: &str,
    content_type: &str,
    oss_headers: &[(&str, &str)],
    canon_resource: &str,
) -> Result<HeaderMap, OssError> {
    let date = format_http_date();
    let auth = sign_v1_authorization(
        &creds.access_key_id,
        &creds.access_key_secret,
        method,
        content_md5,
        content_type,
        &date,
        oss_headers,
        canon_resource,
    );

    let mut headers = HeaderMap::new();
    headers.insert(
        DATE,
        HeaderValue::from_str(&date).map_err(|e| OssError::Protocol(e.to_string()))?,
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(OSS_USER_AGENT));
    headers.insert(
        HeaderName::from_static("authorization"),
        HeaderValue::from_str(&auth).map_err(|e| OssError::Protocol(e.to_string()))?,
    );
    if !content_md5.is_empty() {
        headers.insert(
            HeaderName::from_static("content-md5"),
            HeaderValue::from_str(content_md5).map_err(|e| OssError::Protocol(e.to_string()))?,
        );
    }
    if !content_type.is_empty() {
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_str(content_type).map_err(|e| OssError::Protocol(e.to_string()))?,
        );
    }
    for (k, v) in oss_headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| OssError::Protocol(format!("invalid header name {k}: {e}")))?;
        let val = HeaderValue::from_str(v)
            .map_err(|e| OssError::Protocol(format!("invalid header value for {k}: {e}")))?;
        headers.insert(name, val);
    }
    Ok(headers)
}

struct ProgressTracker<F> {
    started_at: Instant,
    last_emit_at: Instant,
    last_emit_bytes: u64,
    total_bytes: u64,
    on_progress: F,
}

impl<F> ProgressTracker<F>
where
    F: FnMut(OssProgress) + Send,
{
    fn new(total_bytes: u64, on_progress: F) -> Self {
        let now = Instant::now();
        Self {
            started_at: now,
            last_emit_at: now,
            last_emit_bytes: 0,
            total_bytes,
            on_progress,
        }
    }

    fn speed_bps(&self, uploaded: u64) -> u64 {
        let secs = self.started_at.elapsed().as_secs_f64();
        if secs <= 0.001 {
            0
        } else {
            (uploaded as f64 / secs) as u64
        }
    }

    fn maybe_emit(&mut self, uploaded: u64, part_num: usize, total_parts: usize, force: bool) {
        let effective = uploaded.max(self.last_emit_bytes).min(self.total_bytes);
        let now = Instant::now();
        let delta_bytes = effective.saturating_sub(self.last_emit_bytes);
        let delta_time = now.duration_since(self.last_emit_at);
        if force || delta_bytes >= PROGRESS_MIN_BYTES || delta_time >= PROGRESS_MIN_INTERVAL {
            self.last_emit_at = now;
            self.last_emit_bytes = effective;
            let speed_bps = self.speed_bps(effective);
            (self.on_progress)(OssProgress {
                uploaded_bytes: effective,
                total_bytes: self.total_bytes,
                speed_bps,
                stage: "uploading",
                message: format!("正在上传分片 {part_num}/{total_parts}"),
            });
        }
    }

    fn emit_finalizing(&mut self) {
        let speed_bps = self.speed_bps(self.total_bytes);
        (self.on_progress)(OssProgress {
            uploaded_bytes: self.total_bytes,
            total_bytes: self.total_bytes,
            speed_bps,
            stage: "finalizing",
            message: "正在合并分片并完成 115 回调入库...".to_string(),
        });
    }
}

struct PartStreamReader<F> {
    inner: Cursor<Bytes>,
    base_uploaded: u64,
    part_sent: Arc<AtomicU64>,
    part_num: usize,
    total_parts: usize,
    cancel: CancellationToken,
    tracker: Arc<Mutex<ProgressTracker<F>>>,
}

impl<F> Unpin for PartStreamReader<F> {}

impl<F> AsyncRead for PartStreamReader<F>
where
    F: FnMut(OssProgress) + Send + 'static,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.cancel.is_cancelled() {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "upload cancelled",
            )));
        }

        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll {
            let n = (buf.filled().len() - before) as u64;
            if n > 0 {
                let sent = self.part_sent.fetch_add(n, Ordering::Relaxed) + n;
                if let Ok(mut guard) = self.tracker.lock() {
                    guard.maybe_emit(
                        self.base_uploaded + sent,
                        self.part_num,
                        self.total_parts,
                        false,
                    );
                }
            }
        }
        poll
    }
}

/// Uploads `file_path` to Aliyun OSS using V1-signed sequential Multipart Upload and
/// completes the upload with 115's `x-oss-callback` and `x-oss-callback-var` headers.
pub async fn upload_multipart<F>(
    http: &Client,
    creds: &OssCredentials,
    params: &OssUploadParams,
    file_path: &Path,
    cancel: &CancellationToken,
    on_progress: F,
) -> Result<OssUploadOutcome, OssError>
where
    F: FnMut(OssProgress) + Send + 'static,
{
    if cancel.is_cancelled() {
        return Err(OssError::Cancelled);
    }

    let metadata = tokio::fs::metadata(file_path)
        .await
        .map_err(|e| OssError::Protocol(format!("无法读取待上传文件 {}: {e}", file_path.display())))?;
    let total_bytes = metadata.len();

    // Scale part size up if needed so we never exceed OSS's 10,000-part limit.
    let mut part_size = params.part_size.max(1);
    if total_bytes > 0 {
        let min_part_for_limit = total_bytes.div_ceil(MAX_OSS_PARTS);
        if part_size < min_part_for_limit {
            part_size = min_part_for_limit;
        }
    }
    let total_parts = if total_bytes == 0 {
        1usize
    } else {
        total_bytes.div_ceil(part_size) as usize
    };

    // Step 1: InitiateMultipartUpload
    // Matches SheltonZhu/115driver: sequential + uploads + x-oss-enable-sha1 so 115's
    // callback receives the full SHA1 computed by OSS across parts.
    let init_subresource = "sequential&uploads&x-oss-enable-sha1";
    let init_url = build_oss_url(&params.endpoint, &params.bucket, &params.object, init_subresource);
    let init_resource = canonicalized_resource(&params.bucket, &params.object, init_subresource);
    let init_oss_headers = vec![("x-oss-security-token", creds.security_token.as_str())];
    let init_headers = build_signed_headers(
        creds,
        "POST",
        "",
        "",
        &init_oss_headers,
        &init_resource,
    )?;

    let init_resp = tokio::select! {
        _ = cancel.cancelled() => return Err(OssError::Cancelled),
        res = http.post(&init_url).headers(init_headers).send() => {
            res.map_err(|e| OssError::Network(format!("InitiateMultipartUpload 请求失败: {e}")))?
        }
    };
    let init_status = init_resp.status();
    let init_body = init_resp
        .text()
        .await
        .map_err(|e| OssError::Network(format!("读取 InitiateMultipartUpload 响应失败: {e}")))?;
    if !init_status.is_success() {
        return Err(map_oss_http_error("InitiateMultipartUpload", init_status.as_u16(), &init_body));
    }
    let upload_id = parse_upload_id_xml(&init_body)?;

    // Step 2: UploadPart sequentially (parts 1..=total_parts)
    let tracker = Arc::new(Mutex::new(ProgressTracker::new(total_bytes, on_progress)));
    let mut file = File::open(file_path)
        .await
        .map_err(|e| OssError::Protocol(format!("打开本地文件失败: {e}")))?;
    let mut completed_parts: Vec<(usize, String)> = Vec::with_capacity(total_parts);
    let mut uploaded_so_far: u64 = 0;

    for part_idx in 0..total_parts {
        if cancel.is_cancelled() {
            return Err(OssError::Cancelled);
        }
        let part_num = part_idx + 1;
        let offset = (part_idx as u64) * part_size;
        let this_part_len = if total_bytes == 0 {
            0usize
        } else {
            (total_bytes - offset).min(part_size) as usize
        };

        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| OssError::Protocol(format!("定位文件分片失败: {e}")))?;
        let mut chunk = vec![0u8; this_part_len];
        if this_part_len > 0 {
            file.read_exact(&mut chunk)
                .await
                .map_err(|e| OssError::Protocol(format!("读取分片 {part_num} 失败: {e}")))?;
        }
        let chunk_bytes = Bytes::from(chunk);
        let md5_b64 = content_md5_b64(&chunk_bytes);

        let query = format!(
            "partNumber={part_num}&uploadId={}",
            urlencoding::encode(&upload_id)
        );
        let subresource = format!("partNumber={part_num}&uploadId={upload_id}");
        let part_url = build_oss_url(&params.endpoint, &params.bucket, &params.object, &query);
        let part_resource = canonicalized_resource(&params.bucket, &params.object, &subresource);
        let part_oss_headers = vec![("x-oss-security-token", creds.security_token.as_str())];

        let mut last_err: Option<OssError> = None;
        let mut part_etag: Option<String> = None;

        for attempt in 0..PART_MAX_RETRIES {
            if cancel.is_cancelled() {
                return Err(OssError::Cancelled);
            }
            if attempt > 0 {
                tokio::select! {
                    _ = cancel.cancelled() => return Err(OssError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_millis(500 * attempt as u64)) => {}
                }
            }

            let mut headers = build_signed_headers(
                creds,
                "PUT",
                &md5_b64,
                "",
                &part_oss_headers,
                &part_resource,
            )?;
            headers.insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&this_part_len.to_string())
                    .map_err(|e| OssError::Protocol(e.to_string()))?,
            );

            let stream_reader = PartStreamReader {
                inner: Cursor::new(chunk_bytes.clone()),
                base_uploaded: uploaded_so_far,
                part_sent: Arc::new(AtomicU64::new(0)),
                part_num,
                total_parts,
                cancel: cancel.clone(),
                tracker: Arc::clone(&tracker),
            };
            let body = reqwest::Body::wrap_stream(ReaderStream::with_capacity(
                stream_reader,
                STREAM_CHUNK_SIZE,
            ));

            let send_res = tokio::select! {
                _ = cancel.cancelled() => return Err(OssError::Cancelled),
                res = http.put(&part_url).headers(headers).body(body).send() => res,
            };

            match send_res {
                Ok(resp) => {
                    let status = resp.status();
                    let etag = resp
                        .headers()
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.to_string());
                    let resp_text = resp.text().await.unwrap_or_default();

                    if status.is_success() {
                        match etag {
                            Some(tag) if !tag.is_empty() => {
                                part_etag = Some(tag);
                                break;
                            }
                            _ => {
                                last_err = Some(OssError::Protocol(format!(
                                    "分片 {part_num} 上传响应缺少 ETag"
                                )));
                            }
                        }
                    } else {
                        let mapped = map_oss_http_error(
                            &format!("UploadPart #{part_num}"),
                            status.as_u16(),
                            &resp_text,
                        );
                        if matches!(mapped, OssError::Auth(_)) {
                            return Err(mapped);
                        }
                        last_err = Some(mapped);
                    }
                }
                Err(e) => {
                    if cancel.is_cancelled() {
                        return Err(OssError::Cancelled);
                    }
                    last_err = Some(OssError::Network(format!("分片 {part_num} 传输失败: {e}")));
                }
            }
        }

        let etag = match part_etag {
            Some(tag) => tag,
            None => {
                return Err(last_err.unwrap_or_else(|| {
                    OssError::Network(format!("分片 {part_num} 上传失败"))
                }));
            }
        };

        uploaded_so_far += this_part_len as u64;
        completed_parts.push((part_num, etag));
        if let Ok(mut guard) = tracker.lock() {
            guard.maybe_emit(uploaded_so_far, part_num, total_parts, true);
        }
    }

    if cancel.is_cancelled() {
        return Err(OssError::Cancelled);
    }

    // Step 3: CompleteMultipartUpload with x-oss-callback & x-oss-callback-var
    if let Ok(mut guard) = tracker.lock() {
        guard.emit_finalizing();
    }

    let complete_xml = build_complete_multipart_xml(&completed_parts);
    let complete_bytes = complete_xml.into_bytes();
    let complete_md5 = content_md5_b64(&complete_bytes);
    let complete_ct = "application/xml";

    let callback_b64 = if params.callback.is_empty() {
        None
    } else {
        Some(BASE64.encode(params.callback.as_bytes()))
    };
    let callback_var_b64 = if params.callback_var.is_empty() {
        None
    } else {
        Some(BASE64.encode(params.callback_var.as_bytes()))
    };

    let mut complete_oss_headers: Vec<(&str, &str)> = vec![(
        "x-oss-security-token",
        creds.security_token.as_str(),
    )];
    if let Some(ref cb) = callback_b64 {
        complete_oss_headers.push(("x-oss-callback", cb.as_str()));
    }
    if let Some(ref cbv) = callback_var_b64 {
        complete_oss_headers.push(("x-oss-callback-var", cbv.as_str()));
    }

    let complete_query = format!("uploadId={}", urlencoding::encode(&upload_id));
    let complete_subresource = format!("uploadId={upload_id}");
    let complete_url = build_oss_url(
        &params.endpoint,
        &params.bucket,
        &params.object,
        &complete_query,
    );
    let complete_resource =
        canonicalized_resource(&params.bucket, &params.object, &complete_subresource);
    let complete_headers = build_signed_headers(
        creds,
        "POST",
        &complete_md5,
        complete_ct,
        &complete_oss_headers,
        &complete_resource,
    )?;

    let complete_resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(OssError::Cancelled),
        res = http
            .post(&complete_url)
            .headers(complete_headers)
            .body(complete_bytes)
            .send() => {
            res.map_err(|e| OssError::Network(format!("CompleteMultipartUpload 请求失败: {e}")))?
        }
    };
    let complete_status = complete_resp.status();
    let complete_body = complete_resp
        .text()
        .await
        .map_err(|e| OssError::Network(format!("读取 CompleteMultipartUpload 响应失败: {e}")))?;

    if complete_status.as_u16() == 203 {
        return Err(OssError::Protocol(format!(
            "115 OSS 回调失败 (HTTP 203 CallbackFailed): {complete_body}"
        )));
    }
    if complete_status.as_u16() != 200 {
        return Err(map_oss_http_error(
            "CompleteMultipartUpload",
            complete_status.as_u16(),
            &complete_body,
        ));
    }

    parse_callback_outcome(&complete_body, callback_b64.is_some())
}

fn parse_callback_outcome(body: &str, expect_callback: bool) -> Result<OssUploadOutcome, OssError> {
    let trimmed = body.trim();
    if trimmed.contains("<Error>") || trimmed.contains("<Code>CallbackFailed</Code>") {
        return Err(OssError::Protocol(format!(
            "115 OSS 回调返回错误 XML: {trimmed}"
        )));
    }
    if trimmed.starts_with('{') {
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| OssError::Protocol(format!("115 回调 JSON 解析失败: {e}: {trimmed}")))?;
        let state = val.get("state").and_then(|v| v.as_bool()).unwrap_or(true);
        if !state {
            let err_msg = val
                .get("error")
                .or_else(|| val.get("message"))
                .or_else(|| val.get("msg"))
                .and_then(|v| v.as_str())
                .unwrap_or(trimmed);
            return Err(OssError::Protocol(format!("115 OSS 回调返回失败: {err_msg}")));
        }
        let data = val.get("data");
        let pick_code = data
            .and_then(|d| d.get("pick_code").or_else(|| d.get("pickcode")))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let file_id = data
            .and_then(|d| d.get("file_id"))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            });
        return Ok(OssUploadOutcome {
            pick_code,
            file_id,
            raw_body: trimmed.to_string(),
        });
    }

    if expect_callback {
        return Err(OssError::Protocol(format!(
            "115 OSS 回调未返回有效 JSON 响应: {trimmed}"
        )));
    }

    Ok(OssUploadOutcome {
        pick_code: None,
        file_id: None,
        raw_body: trimmed.to_string(),
    })
}

fn map_oss_http_error(step: &str, status: u16, body: &str) -> OssError {
    if status == 401 || status == 403 {
        OssError::Auth(format!("{step} HTTP {status}: {body}"))
    } else if status >= 500 || status == 408 || status == 429 {
        OssError::Network(format!("{step} HTTP {status}: {body}"))
    } else {
        OssError::Protocol(format!("{step} HTTP {status}: {body}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_signature_sorts_oss_headers_and_matches_hmac_sha1() {
        // Deliberately pass x-oss-* headers out of alphabetical order with mixed case
        let auth = sign_v1_authorization(
            "STS.AK123",
            "SECRET456",
            "POST",
            "1B2M2Y8AsgTpgAmY7PhCfg==",
            "application/xml",
            "Mon, 28 Dec 2026 13:45:00 GMT",
            &[
                ("X-OSS-Security-Token", "tok_abc"),
                ("x-oss-callback-var", "dmFy"),
                ("x-oss-callback", "Y2I="),
                ("Content-Type", "ignored-non-oss"),
            ],
            "/fhnfile/dir/clip.mp4?uploadId=UP1",
        );

        let expected_sts = concat!(
            "POST\n",
            "1B2M2Y8AsgTpgAmY7PhCfg==\n",
            "application/xml\n",
            "Mon, 28 Dec 2026 13:45:00 GMT\n",
            "x-oss-callback:Y2I=\n",
            "x-oss-callback-var:dmFy\n",
            "x-oss-security-token:tok_abc\n",
            "/fhnfile/dir/clip.mp4?uploadId=UP1"
        );
        let mut mac = HmacSha1::new_from_slice(b"SECRET456").unwrap();
        mac.update(expected_sts.as_bytes());
        let expected_auth = format!("OSS STS.AK123:{}", BASE64.encode(mac.finalize().into_bytes()));
        assert_eq!(auth, expected_auth);
    }

    #[test]
    fn parse_upload_id_and_complete_xml_ordering() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<InitiateMultipartUploadResult>
  <Bucket>fhnfile</Bucket>
  <Key>obj</Key>
  <UploadId>UP_98765</UploadId>
</InitiateMultipartUploadResult>"#;
        assert_eq!(parse_upload_id_xml(xml).unwrap(), "UP_98765");

        let body = build_complete_multipart_xml(&[
            (2, "\"ETAG2\"".to_string()),
            (1, "\"ETAG1\"".to_string()),
        ]);
        assert_eq!(
            body,
            "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>\"ETAG1\"</ETag></Part><Part><PartNumber>2</PartNumber><ETag>\"ETAG2\"</ETag></Part></CompleteMultipartUpload>"
        );
    }

    #[test]
    fn build_oss_url_handles_virtual_hosted_and_local_mock() {
        assert_eq!(
            build_oss_url(
                "cn-shenzhen.oss.aliyuncs.com",
                "fhnfile",
                "a/b c.mp4",
                "uploads"
            ),
            "https://fhnfile.cn-shenzhen.oss.aliyuncs.com/a/b%20c.mp4?uploads"
        );
        assert_eq!(
            build_oss_url("http://127.0.0.1:18080", "fhnfile", "a/clip.mp4", "uploadId=1"),
            "http://127.0.0.1:18080/a/clip.mp4?uploadId=1"
        );
    }

    #[test]
    fn progress_tracker_clamps_monotonically_on_part_retry() {
        let mut emitted = Vec::new();
        let mut tracker = ProgressTracker::new(1_000_000, |p| emitted.push(p.uploaded_bytes));

        tracker.maybe_emit(500_000, 1, 2, true);
        // Simulate part retry starting over from byte 0 / 128 KiB
        tracker.maybe_emit(128_000, 1, 2, true);
        tracker.maybe_emit(499_999, 1, 2, true);
        tracker.maybe_emit(800_000, 2, 2, true);
        tracker.maybe_emit(1_200_000, 2, 2, true);

        assert_eq!(emitted, vec![500_000, 500_000, 500_000, 800_000, 1_000_000]);
    }

    #[test]
    fn parse_callback_outcome_rejects_error_xml_and_non_json_when_callback_expected() {
        let xml_err = "<Error><Code>CallbackFailed</Code><Message>bad callback</Message></Error>";
        assert!(parse_callback_outcome(xml_err, true).is_err());
        assert!(parse_callback_outcome(xml_err, false).is_err());
        assert!(parse_callback_outcome("<CompleteMultipartUploadResult/>", true).is_err());
        assert!(parse_callback_outcome("<CompleteMultipartUploadResult/>", false).is_ok());
        assert!(parse_callback_outcome(r#"{"state":false,"error":"denied"}"#, true).is_err());
        assert!(parse_callback_outcome(r#"{"state":true,"data":{"pick_code":"p1"}}"#, true).is_ok());
    }
}
