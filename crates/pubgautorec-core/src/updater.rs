use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use semver::Version;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub use reqwest;

use crate::config::{MirrorPreset, UpdateSource, UpdaterConfig};
use crate::{AppError, APP_SEMVER};

pub const GITHUB_REPO_SLUG: &str = "Lord2333/PUBGAutoRec";
pub const LATEST_MANIFEST_URL: &str =
    "https://github.com/Lord2333/PUBGAutoRec/releases/download/latest-manifest/latest.json";
pub const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Lord2333/PUBGAutoRec/releases?per_page=5";
pub const CLEANUP_OLD_FLAG: &str = "--cleanup-old";

/// Builds a shared `reqwest::Client` configured with a connect timeout and app `User-Agent`
/// for [`check_for_updates`] and [`download_and_verify_update`].
pub fn build_http_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .connect_timeout(UPDATE_CHECK_TIMEOUT)
        .user_agent(format!("PUBGAutoRec/{APP_SEMVER}"))
        .build()
        .map_err(|e| AppError::Other(format!("初始化更新 HTTP 客户端失败: {e}")))
}

const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/Lord2333/PUBGAutoRec/releases";
const GITHUB_HTTPS_PREFIX: &str = "https://github.com/";
const GH_PROXY_PREFIX: &str = "https://gh-proxy.com/";
const GH_FAST_PREFIX: &str = "https://ghfast.top/";
const LATEST_MANIFEST_TAG: &str = "latest-manifest";
const UPDATES_DIR_NAME: &str = "updates";
const APPLY_UPDATE_SCRIPT_NAME: &str = "apply_update.cmd";
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
const MAX_SANITIZED_TAG_LEN: usize = 64;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseChannelEntry {
    pub tag: String,
    pub version: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub published_at: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub notes: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub release_url: String,
    pub exe: ReleaseAssetInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestManifest {
    pub schema_version: u32,
    #[serde(default)]
    pub latest: Option<ReleaseChannelEntry>,
    #[serde(default)]
    pub stable: Option<ReleaseChannelEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub has_update: bool,
    pub can_auto_apply: bool,
    pub latest_tag: Option<String>,
    pub latest_version: Option<String>,
    pub prerelease: bool,
    pub published_at: Option<String>,
    pub notes: String,
    pub release_url: String,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
    pub source_used: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f32,
    pub stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateApplyPlan {
    pub staged_exe_path: PathBuf,
    pub script_path: PathBuf,
    pub target_version: String,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseAssetDto {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubReleaseAssetDto>,
}

/// Rewrites a GitHub download URL according to the configured update source and mirror preset.
pub fn rewrite_github_url_for_mirror(
    raw_url: &str,
    cfg: &UpdaterConfig,
) -> Result<String, AppError> {
    if raw_url.trim().is_empty() {
        return Err(AppError::InvalidInput("更新 URL 不能为空".to_string()));
    }

    match cfg.source {
        UpdateSource::Github => Ok(raw_url.to_string()),
        UpdateSource::Mirror => {
            let prefix = match cfg.mirror_preset {
                MirrorPreset::GhProxy => GH_PROXY_PREFIX.to_string(),
                MirrorPreset::GhFast => GH_FAST_PREFIX.to_string(),
                MirrorPreset::Custom => normalize_custom_mirror_prefix(&cfg.custom_mirror_url)?,
            };
            Ok(format!("{prefix}{raw_url}"))
        }
    }
}

fn normalize_custom_mirror_prefix(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "自定义加速镜像地址不能为空".to_string(),
        ));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(AppError::InvalidInput(
            "自定义加速镜像地址不能包含空白字符".to_string(),
        ));
    }
    let rest = trimmed.strip_prefix("https://").ok_or_else(|| {
        AppError::InvalidInput("自定义加速镜像地址必须以 https:// 开头".to_string())
    })?;
    let host_and_path = rest.trim_end_matches('/');
    if host_and_path.is_empty() || host_and_path.starts_with('/') {
        return Err(AppError::InvalidInput(
            "自定义加速镜像地址缺少有效主机名".to_string(),
        ));
    }
    Ok(format!("https://{host_and_path}/"))
}

fn maybe_rewrite_github_url(raw_url: &str, cfg: &UpdaterConfig) -> Result<String, AppError> {
    if raw_url.starts_with(GITHUB_HTTPS_PREFIX) {
        rewrite_github_url_for_mirror(raw_url, cfg)
    } else {
        Ok(raw_url.to_string())
    }
}

/// Sanitizes a release version/tag into a safe filename token (`[A-Za-z0-9._-]`)
/// without traversal sequences or empty results.
pub fn sanitize_exe_version_tag(tag: &str) -> String {
    let mut filtered: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();

    while filtered.contains("..") {
        filtered = filtered.replace("..", ".");
    }

    let trimmed = filtered.trim_matches(['.', '_', '-']);
    let truncated = if trimmed.len() > MAX_SANITIZED_TAG_LEN {
        trimmed[..MAX_SANITIZED_TAG_LEN].trim_end_matches(['.', '_', '-'])
    } else {
        trimmed
    };

    if truncated.is_empty() {
        "latest".to_string()
    } else {
        truncated.to_string()
    }
}

/// Selects the appropriate release channel entry from `LatestManifest`.
///
/// If `current_semver` is a prerelease version (`!v.pre.is_empty()`) OR `include_prerelease`
/// is enabled, returns `manifest.latest`; otherwise returns `manifest.stable`.
pub fn select_release_channel<'a>(
    manifest: &'a LatestManifest,
    current_semver: &str,
    include_prerelease: bool,
) -> Option<&'a ReleaseChannelEntry> {
    let current_is_prerelease = parse_version_lenient(current_semver)
        .map(|v| !v.pre.is_empty())
        .unwrap_or(false);

    if current_is_prerelease || include_prerelease {
        manifest.latest.as_ref()
    } else {
        manifest.stable.as_ref()
    }
}

/// Parses a `SHA256SUMS.txt` body (`<64-hex>  <filename>` or `<64-hex> *<filename>`)
/// and returns the matching lowercase 64-character hex SHA-256 digest for `target_filename`.
pub fn parse_sha256sums_for_file(body: &str, target_filename: &str) -> Option<String> {
    let target = target_filename.trim();
    if target.is_empty() {
        return None;
    }

    let cleaned_body = body.strip_prefix('\u{feff}').unwrap_or(body);
    for raw_line in cleaned_body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let mut split = line.splitn(2, char::is_whitespace);
        let hash = split.next()?.trim();
        let rest = match split.next() {
            Some(r) => r.trim(),
            None => continue,
        };

        if !is_valid_sha256_hex(hash) || rest.is_empty() {
            continue;
        }

        let filename = rest
            .strip_prefix('*')
            .unwrap_or(rest)
            .trim()
            .trim_start_matches("./")
            .trim_start_matches(".\\");

        if filename == target || filename.eq_ignore_ascii_case(target) {
            return Some(hash.to_ascii_lowercase());
        }
    }

    None
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn format_sha256_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn parse_version_lenient(raw: &str) -> Option<Version> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let stripped = trimmed.trim_start_matches(['v', 'V']);
    if let Ok(ver) = Version::parse(stripped) {
        return Some(ver);
    }

    // Support short two-component release tags such as "1.0" or "v0.4".
    let numeric_parts: Vec<&str> = stripped.split('.').collect();
    if numeric_parts.len() == 2
        && numeric_parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        if let Ok(ver) = Version::parse(&format!("{}.{}.0", numeric_parts[0], numeric_parts[1])) {
            return Some(ver);
        }
    }

    // Support PUBGAutoRec tag conventions such as "alpha0.3" -> "0.3.0-alpha.3",
    // "alpha0.4" -> "0.4.0-alpha.4", "beta0.5" -> "0.5.0-beta.5", "rc1.0" -> "1.0.0-rc.1.0".
    let lower = stripped.to_ascii_lowercase();
    for prefix in ["alpha", "beta", "rc"] {
        if let Some(after_prefix) = lower.strip_prefix(prefix) {
            let num_part = after_prefix.trim_start_matches(['-', '.', '_']);
            let parts: Vec<&str> = num_part.split('.').collect();
            if !(2..=3).contains(&parts.len()) {
                continue;
            }
            if !parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            {
                continue;
            }
            let major: u64 = parts[0].parse().ok()?;
            let minor: u64 = parts[1].parse().ok()?;
            let patch: u64 = if parts.len() == 3 {
                parts[2].parse().ok()?
            } else {
                0
            };
            let candidate = if major == 0 && patch == 0 {
                format!("{major}.{minor}.{patch}-{prefix}.{minor}")
            } else if patch > 0 {
                format!("{major}.{minor}.{patch}-{prefix}.{minor}.{patch}")
            } else {
                format!("{major}.{minor}.{patch}-{prefix}.{major}.{minor}")
            };
            if let Ok(ver) = Version::parse(&candidate) {
                return Some(ver);
            }
        }
    }

    None
}

fn manifest_source_label(cfg: &UpdaterConfig) -> String {
    match cfg.source {
        UpdateSource::Github => "manifest:github".to_string(),
        UpdateSource::Mirror => match cfg.mirror_preset {
            MirrorPreset::GhProxy => "manifest:gh_proxy".to_string(),
            MirrorPreset::GhFast => "manifest:ghfast".to_string(),
            MirrorPreset::Custom => "manifest:custom".to_string(),
        },
    }
}

fn is_standalone_exe_asset(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("pubgautorec-")
        && lower.ends_with("-win-x64.exe")
        && lower.len() > "pubgautorec-".len() + "-win-x64.exe".len()
}

fn build_user_agent(current_semver: &str) -> String {
    let trimmed = current_semver.trim();
    let ver = if trimmed.is_empty() {
        APP_SEMVER
    } else {
        trimmed
    };
    format!("PUBGAutoRec/{ver}")
}

/// Checks for available updates via `latest.json` (mirror-aware), falling back directly
/// to the GitHub Releases API (`?per_page=5`) + `SHA256SUMS.txt` if `latest.json` fails.
pub async fn check_for_updates(
    client: &reqwest::Client,
    cfg: &UpdaterConfig,
    current_semver: &str,
    manifest_base_url: Option<&str>,
    api_base_url: Option<&str>,
) -> Result<UpdateCheckResult, AppError> {
    let current_ver = parse_version_lenient(current_semver)
        .ok_or_else(|| AppError::InvalidInput(format!("当前版本号格式无效: {current_semver}")))?;
    let user_agent = build_user_agent(current_semver);

    let raw_manifest_url = manifest_base_url.unwrap_or(LATEST_MANIFEST_URL);
    let manifest_url = maybe_rewrite_github_url(raw_manifest_url, cfg)?;

    match fetch_and_evaluate_manifest(
        client,
        &manifest_url,
        &user_agent,
        cfg,
        current_semver,
        &current_ver,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(manifest_err) => {
            let api_url = api_base_url.unwrap_or(GITHUB_RELEASES_API_URL);
            fetch_and_evaluate_github_api(
                client,
                api_url,
                &user_agent,
                cfg,
                current_semver,
                &current_ver,
            )
            .await
            .map_err(|api_err| {
                AppError::Other(format!(
                    "检查更新失败（清单源失败: {manifest_err}; GitHub API 回退失败: {api_err}）"
                ))
            })
        }
    }
}

async fn fetch_and_evaluate_manifest(
    client: &reqwest::Client,
    manifest_url: &str,
    user_agent: &str,
    cfg: &UpdaterConfig,
    current_semver: &str,
    current_ver: &Version,
) -> Result<UpdateCheckResult, AppError> {
    let resp = client
        .get(manifest_url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .timeout(UPDATE_CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|e| AppError::Other(format!("请求更新清单失败: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Other(format!(
            "更新清单返回 HTTP {}",
            resp.status()
        )));
    }

    let body = resp
        .bytes()
        .await
        .map_err(|e| AppError::Other(format!("读取更新清单响应失败: {e}")))?;
    let manifest: LatestManifest = serde_json::from_slice(&body)
        .map_err(|e| AppError::Parse(format!("解析更新清单 JSON 失败: {e}")))?;

    if manifest.schema_version == 0 {
        return Err(AppError::Parse("更新清单 schema_version 无效".to_string()));
    }

    let source_used = manifest_source_label(cfg);
    let Some(entry) = select_release_channel(&manifest, current_semver, cfg.include_prerelease)
    else {
        return Ok(UpdateCheckResult {
            current_version: current_semver.to_string(),
            has_update: false,
            can_auto_apply: false,
            latest_tag: None,
            latest_version: None,
            prerelease: false,
            published_at: None,
            notes: String::new(),
            release_url: GITHUB_RELEASES_PAGE_URL.to_string(),
            download_url: None,
            sha256: None,
            size_bytes: None,
            source_used,
        });
    };

    let remote_ver = parse_version_lenient(&entry.version)
        .or_else(|| parse_version_lenient(&entry.tag))
        .ok_or_else(|| {
            AppError::Parse(format!(
                "无法解析远端版本号: version='{}', tag='{}'",
                entry.version, entry.tag
            ))
        })?;

    let has_update = remote_ver > *current_ver;
    let exe_url = entry.exe.url.trim();
    let exe_sha = entry.exe.sha256.trim().to_ascii_lowercase();
    let valid_sha = is_valid_sha256_hex(&exe_sha);
    let can_auto_apply = has_update && !exe_url.is_empty() && valid_sha;

    let latest_version_str = if Version::parse(entry.version.trim()).is_ok() {
        entry.version.trim().to_string()
    } else {
        remote_ver.to_string()
    };

    let published_at = if entry.published_at.trim().is_empty() {
        None
    } else {
        Some(entry.published_at.trim().to_string())
    };
    let release_url = if entry.release_url.trim().is_empty() {
        GITHUB_RELEASES_PAGE_URL.to_string()
    } else {
        entry.release_url.trim().to_string()
    };

    Ok(UpdateCheckResult {
        current_version: current_semver.to_string(),
        has_update,
        can_auto_apply,
        latest_tag: Some(entry.tag.clone()),
        latest_version: Some(latest_version_str),
        prerelease: entry.prerelease,
        published_at,
        notes: entry.notes.clone(),
        release_url,
        download_url: (!exe_url.is_empty()).then(|| exe_url.to_string()),
        sha256: valid_sha.then_some(exe_sha),
        size_bytes: (entry.exe.size_bytes > 0).then_some(entry.exe.size_bytes),
        source_used,
    })
}

async fn fetch_and_evaluate_github_api(
    client: &reqwest::Client,
    api_url: &str,
    user_agent: &str,
    cfg: &UpdaterConfig,
    current_semver: &str,
    current_ver: &Version,
) -> Result<UpdateCheckResult, AppError> {
    let resp = client
        .get(api_url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(UPDATE_CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|e| AppError::Other(format!("请求 GitHub Releases API 失败: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Other(format!(
            "GitHub Releases API 返回 HTTP {}",
            resp.status()
        )));
    }

    let body = resp
        .bytes()
        .await
        .map_err(|e| AppError::Other(format!("读取 GitHub Releases API 响应失败: {e}")))?;
    let releases: Vec<GithubReleaseDto> = serde_json::from_slice(&body)
        .map_err(|e| AppError::Parse(format!("解析 GitHub Releases JSON 失败: {e}")))?;

    let allow_prerelease = cfg.include_prerelease || !current_ver.pre.is_empty();
    let mut selected: Option<(&GithubReleaseDto, Version)> = None;

    for release in &releases {
        if release.draft {
            continue;
        }
        if release
            .tag_name
            .trim()
            .eq_ignore_ascii_case(LATEST_MANIFEST_TAG)
        {
            continue;
        }
        if release.prerelease && !allow_prerelease {
            continue;
        }
        if let Some(ver) = parse_version_lenient(&release.tag_name) {
            selected = Some((release, ver));
            break;
        }
    }

    let Some((release, remote_ver)) = selected else {
        return Ok(UpdateCheckResult {
            current_version: current_semver.to_string(),
            has_update: false,
            can_auto_apply: false,
            latest_tag: None,
            latest_version: None,
            prerelease: false,
            published_at: None,
            notes: String::new(),
            release_url: GITHUB_RELEASES_PAGE_URL.to_string(),
            download_url: None,
            sha256: None,
            size_bytes: None,
            source_used: "github_api".to_string(),
        });
    };

    let has_update = remote_ver > *current_ver;
    let exe_asset = release
        .assets
        .iter()
        .find(|a| is_standalone_exe_asset(&a.name));
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.trim().eq_ignore_ascii_case("SHA256SUMS.txt"));

    let mut sha256: Option<String> = None;
    if let (Some(exe), Some(sums)) = (exe_asset, sums_asset) {
        if let Some(sums_body) = fetch_text_with_optional_mirror_fallback(
            client,
            &sums.browser_download_url,
            user_agent,
            cfg,
        )
        .await
        {
            sha256 = parse_sha256sums_for_file(&sums_body, &exe.name);
        }
    }

    let download_url = exe_asset
        .map(|a| a.browser_download_url.trim().to_string())
        .filter(|u| !u.is_empty());
    let size_bytes = exe_asset.and_then(|a| (a.size > 0).then_some(a.size));
    let can_auto_apply = has_update && download_url.is_some() && sha256.is_some();

    let release_url = if release.html_url.trim().is_empty() {
        format!(
            "https://github.com/{GITHUB_REPO_SLUG}/releases/tag/{}",
            release.tag_name.trim()
        )
    } else {
        release.html_url.trim().to_string()
    };

    Ok(UpdateCheckResult {
        current_version: current_semver.to_string(),
        has_update,
        can_auto_apply,
        latest_tag: Some(release.tag_name.clone()),
        latest_version: Some(remote_ver.to_string()),
        prerelease: release.prerelease,
        published_at: release
            .published_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        notes: release.body.clone().unwrap_or_default(),
        release_url,
        download_url,
        sha256,
        size_bytes,
        source_used: "github_api".to_string(),
    })
}

async fn fetch_text_with_optional_mirror_fallback(
    client: &reqwest::Client,
    raw_url: &str,
    user_agent: &str,
    cfg: &UpdaterConfig,
) -> Option<String> {
    if let Some(body) = fetch_text_once(client, raw_url, user_agent).await {
        return Some(body);
    }
    if cfg.source == UpdateSource::Mirror && raw_url.starts_with(GITHUB_HTTPS_PREFIX) {
        if let Ok(rewritten) = rewrite_github_url_for_mirror(raw_url, cfg) {
            return fetch_text_once(client, &rewritten, user_agent).await;
        }
    }
    None
}

async fn fetch_text_once(client: &reqwest::Client, url: &str, user_agent: &str) -> Option<String> {
    let resp = client
        .get(url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .timeout(UPDATE_CHECK_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.text().await.ok()
}

/// Streams the standalone `.exe` update into `<app_root>/updates/PUBGAutoRec_<tag>.exe.part`,
/// verifies its exact SHA-256 digest, and atomically moves it to `<app_root>/PUBGAutoRec_<tag>.exe`.
///
/// On SHA-256 mismatch, cancellation, or any network/I/O error, the `.part` file is immediately deleted.
pub async fn download_and_verify_update<F>(
    client: &reqwest::Client,
    app_root: &Path,
    update: &UpdateCheckResult,
    cfg: &UpdaterConfig,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<PathBuf, AppError>
where
    F: Fn(UpdateProgress) + Send + Sync,
{
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    if !update.can_auto_apply {
        return Err(AppError::InvalidInput(
            "该更新不支持一键自动应用（缺少校验和或独立主程序），请前往 Release 页面手动下载"
                .to_string(),
        ));
    }

    let raw_url = update
        .download_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::InvalidInput("更新结果缺少下载地址".to_string()))?;

    let expected_sha = update
        .sha256
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| is_valid_sha256_hex(s))
        .ok_or_else(|| {
            AppError::InvalidInput(
                "更新结果缺少有效的 64 位 SHA-256 校验和，拒绝下载执行".to_string(),
            )
        })?;

    let final_url = maybe_rewrite_github_url(raw_url, cfg)?;

    let raw_tag = update
        .latest_tag
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            update
                .latest_version
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("latest");
    let sanitized_tag = sanitize_exe_version_tag(raw_tag);

    let updates_dir = app_root.join(UPDATES_DIR_NAME);
    tokio::fs::create_dir_all(&updates_dir).await?;

    let part_path = updates_dir.join(format!("PUBGAutoRec_{sanitized_tag}.exe.part"));
    let final_path = app_root.join(format!("PUBGAutoRec_{sanitized_tag}.exe"));

    // Remove any stale partial file from an earlier interrupted run.
    let _ = tokio::fs::remove_file(&part_path).await;

    let download_result: Result<PathBuf, AppError> = async {
        let user_agent = build_user_agent(&update.current_version);
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            res = client
                .get(&final_url)
                .header(reqwest::header::USER_AGENT, user_agent)
                .send() => {
                res.map_err(|e| AppError::Other(format!("下载更新包失败: {e}")))?
            }
        };

        if !response.status().is_success() {
            return Err(AppError::Other(format!(
                "下载更新包失败: HTTP {}",
                response.status()
            )));
        }

        let total_bytes = response.content_length().or(update.size_bytes).unwrap_or(0);
        on_progress(UpdateProgress {
            downloaded_bytes: 0,
            total_bytes,
            percent: 0.0,
            stage: "downloading".to_string(),
        });

        let mut file = tokio::fs::File::create(&part_path).await?;
        let mut stream = response.bytes_stream();
        let mut hasher = Sha256::new();
        let mut downloaded_bytes: u64 = 0;
        let mut last_emit = Instant::now();

        loop {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }

            let next_item = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
                chunk = tokio::time::timeout(DOWNLOAD_CHUNK_IDLE_TIMEOUT, stream.next()) => {
                    match chunk {
                        Ok(item) => item,
                        Err(_) => return Err(AppError::Other("下载更新包超时，请重试或切换镜像源".to_string())),
                    }
                }
            };

            let Some(chunk_res) = next_item else {
                break;
            };

            let bytes =
                chunk_res.map_err(|e| AppError::Other(format!("读取更新数据流失败: {e}")))?;

            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }

            file.write_all(&bytes).await?;
            hasher.update(&bytes);
            downloaded_bytes = downloaded_bytes.saturating_add(bytes.len() as u64);

            let should_emit = last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                || (total_bytes > 0 && downloaded_bytes >= total_bytes);
            if should_emit {
                let percent = compute_percent(downloaded_bytes, total_bytes);
                on_progress(UpdateProgress {
                    downloaded_bytes,
                    total_bytes,
                    percent,
                    stage: "downloading".to_string(),
                });
                last_emit = Instant::now();
            }
        }

        file.flush().await?;
        drop(file);

        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }

        let effective_total = if total_bytes > 0 {
            total_bytes
        } else {
            downloaded_bytes
        };
        on_progress(UpdateProgress {
            downloaded_bytes,
            total_bytes: effective_total,
            percent: 100.0,
            stage: "verifying".to_string(),
        });

        let actual_sha = format_sha256_hex(&hasher.finalize());
        if actual_sha != expected_sha {
            return Err(AppError::Other(format!(
                "更新包 SHA-256 校验失败（期望 {expected_sha}，实际 {actual_sha}），已立即删除损坏文件"
            )));
        }

        if downloaded_bytes == 0 {
            return Err(AppError::Other("下载的更新包为空，已中止安装".to_string()));
        }

        // Atomically move verified `.part` to `<app_root>/PUBGAutoRec_<tag>.exe`.
        // On Windows, `rename` fails if the destination file already exists (e.g., from a
        // previously staged but unlaunched download), so remove and retry once in that case.
        if let Err(first_err) = tokio::fs::rename(&part_path, &final_path).await {
            if final_path.exists() {
                tokio::fs::remove_file(&final_path).await?;
                tokio::fs::rename(&part_path, &final_path).await?;
            } else {
                return Err(AppError::Io(first_err));
            }
        }

        on_progress(UpdateProgress {
            downloaded_bytes,
            total_bytes: effective_total,
            percent: 100.0,
            stage: "ready".to_string(),
        });

        Ok(final_path)
    }
    .await;

    if download_result.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
    }

    download_result
}

fn compute_percent(downloaded_bytes: u64, total_bytes: u64) -> f32 {
    if total_bytes == 0 {
        return 0.0;
    }
    ((downloaded_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn validate_batch_path_arg(path: &Path, label: &str) -> Result<String, AppError> {
    let raw = path.to_string_lossy().to_string();
    if raw.trim().is_empty() {
        return Err(AppError::InvalidInput(format!("{label} 路径不能为空")));
    }
    if raw.chars().any(|c| matches!(c, '\r' | '\n' | '"' | '\0')) {
        return Err(AppError::InvalidInput(format!(
            "{label} 路径包含非法控制字符或引号: {raw}"
        )));
    }
    // Windows cmd.exe still expands `%VAR%` / `%1` inside double-quoted batch arguments
    // unless literal `%` is doubled as `%%`.
    Ok(raw.replace('%', "%%"))
}

/// Writes `<app_root>/updates/apply_update.cmd` (UTF-8 without BOM, CRLF) that waits for
/// `old_pid` to exit (up to ~15s) and launches `new_exe_path` with `--cleanup-old <old_exe_path>`.
pub fn write_apply_update_script(
    app_root: &Path,
    old_pid: u32,
    new_exe_path: &Path,
    old_exe_path: &Path,
) -> Result<PathBuf, AppError> {
    if old_pid == 0 {
        return Err(AppError::InvalidInput("旧进程 PID 不能为 0".to_string()));
    }
    let new_exe = validate_batch_path_arg(new_exe_path, "新版主程序")?;
    let old_exe = validate_batch_path_arg(old_exe_path, "旧版主程序")?;

    let updates_dir = app_root.join(UPDATES_DIR_NAME);
    fs::create_dir_all(&updates_dir)?;
    let script_path = updates_dir.join(APPLY_UPDATE_SCRIPT_NAME);
    let tmp_path = updates_dir.join(format!("{APPLY_UPDATE_SCRIPT_NAME}.tmp"));

    let lines = [
        "@echo off".to_string(),
        "chcp 65001 >nul".to_string(),
        "setlocal".to_string(),
        "set /a TRIES=0".to_string(),
        ":wait_loop".to_string(),
        format!("tasklist /FI \"PID eq {old_pid}\" /NH 2>nul | find \" {old_pid} \" >nul"),
        "if errorlevel 1 goto launch_new".to_string(),
        "set /a TRIES+=1".to_string(),
        "if %TRIES% GEQ 15 goto launch_new".to_string(),
        "ping -n 2 127.0.0.1 >nul".to_string(),
        "goto wait_loop".to_string(),
        ":launch_new".to_string(),
        format!("start \"\" \"{new_exe}\" {CLEANUP_OLD_FLAG} \"{old_exe}\""),
        "endlocal".to_string(),
        "exit /b 0".to_string(),
    ];
    let body = format!("{}\r\n", lines.join("\r\n"));

    fs::write(&tmp_path, body.as_bytes())?;
    if let Err(first_err) = fs::rename(&tmp_path, &script_path) {
        if script_path.exists() {
            fs::remove_file(&script_path)?;
            fs::rename(&tmp_path, &script_path)?;
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::Io(first_err));
        }
    }

    Ok(script_path)
}

/// Safely removes the previous executable passed via `--cleanup-old` on startup after the new
/// executable has initialized, plus best-effort cleanup of `<app_root>/updates/`.
///
/// Strictly refuses to delete any path outside `app_root`, any non-`.exe` file, `current_exe`,
/// symlinks, or directories. Returns `Ok(true)` if the old `.exe` was removed, or `Ok(false)`
/// if a validated in-root `.exe` target was already absent.
pub fn cleanup_old_executable_on_startup(
    app_root: &Path,
    current_exe: &Path,
    old_exe_arg: &Path,
) -> Result<bool, AppError> {
    if old_exe_arg.as_os_str().is_empty() {
        return Err(AppError::InvalidInput(
            "待清理的旧主程序路径不能为空".to_string(),
        ));
    }

    let canon_root = fs::canonicalize(app_root).map_err(|e| {
        AppError::InvalidInput(format!("无法解析程序根目录 {}: {e}", app_root.display()))
    })?;
    let canon_cur = fs::canonicalize(current_exe).map_err(|e| {
        AppError::InvalidInput(format!(
            "无法解析当前主程序路径 {}: {e}",
            current_exe.display()
        ))
    })?;

    let sym_meta = match fs::symlink_metadata(old_exe_arg) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Only treat NotFound as an idempotent no-op if the parent directory resolves
            // inside `app_root` and the requested filename has a `.exe` extension.
            let has_exe_ext = old_exe_arg
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            let parent_inside_root = old_exe_arg
                .parent()
                .and_then(|p| fs::canonicalize(p).ok())
                .is_some_and(|cp| cp.starts_with(&canon_root));

            if has_exe_ext && parent_inside_root {
                let updates_dir = canon_root.join(UPDATES_DIR_NAME);
                if updates_dir.is_dir() {
                    let _ = fs::remove_dir_all(&updates_dir);
                }
                return Ok(false);
            }
            return Err(AppError::InvalidInput(format!(
                "拒绝清理不存在或越界的路径: {}",
                old_exe_arg.display()
            )));
        }
        Err(e) => return Err(AppError::Io(e)),
    };

    if !sym_meta.file_type().is_file() {
        return Err(AppError::InvalidInput(format!(
            "拒绝清理非普通文件（目录或符号链接）: {}",
            old_exe_arg.display()
        )));
    }

    let canon_old = fs::canonicalize(old_exe_arg)?;
    if !canon_old.starts_with(&canon_root) {
        return Err(AppError::InvalidInput(format!(
            "拒绝清理程序目录之外的文件: {}",
            canon_old.display()
        )));
    }

    let has_exe_ext = canon_old
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !has_exe_ext {
        return Err(AppError::InvalidInput(format!(
            "拒绝清理非 .exe 文件: {}",
            canon_old.display()
        )));
    }

    if canon_old == canon_cur {
        return Err(AppError::InvalidInput(
            "拒绝清理当前正在运行的主程序自身".to_string(),
        ));
    }

    if !fs::metadata(&canon_old)?.is_file() {
        return Err(AppError::InvalidInput(format!(
            "目标路径不是普通文件: {}",
            canon_old.display()
        )));
    }

    fs::remove_file(&canon_old)?;

    let updates_dir = canon_root.join(UPDATES_DIR_NAME);
    if updates_dir.is_dir() {
        let _ = fs::remove_dir_all(&updates_dir);
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sha256_of(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format_sha256_hex(&hasher.finalize())
    }

    fn test_http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build test reqwest client")
    }

    struct MockRouteResponse {
        status: u16,
        content_type: &'static str,
        body: Vec<u8>,
        stall_after_first_chunk: bool,
    }

    async fn spawn_mock_http_server<F>(
        handler: F,
    ) -> (
        String,
        Arc<Mutex<Vec<(String, Option<String>)>>>,
        tokio::task::JoinHandle<()>,
    )
    where
        F: Fn(&str) -> MockRouteResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        let handler = Arc::new(handler);

        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let reqs = Arc::clone(&reqs_clone);
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 1024];
                    loop {
                        match stream.read(&mut tmp).await {
                            Ok(0) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 16384 {
                                    break;
                                }
                            }
                            Err(_) => return,
                        }
                    }

                    let req_text = String::from_utf8_lossy(&buf);
                    let path = req_text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let user_agent = req_text.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("user-agent") {
                            Some(v.trim().to_string())
                        } else {
                            None
                        }
                    });
                    reqs.lock().unwrap().push((path.clone(), user_agent));

                    let resp = handler(&path);
                    let reason = match resp.status {
                        200 => "OK",
                        404 => "Not Found",
                        _ => "Error",
                    };

                    if resp.stall_after_first_chunk {
                        let declared_len = resp.body.len() + 1_048_576;
                        let header = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            resp.status, reason, resp.content_type, declared_len
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&resp.body).await;
                        let _ = stream.flush().await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        return;
                    }

                    let header = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp.status,
                        reason,
                        resp.content_type,
                        resp.body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(&resp.body).await;
                    let _ = stream.flush().await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        (format!("http://{addr}"), requests, handle)
    }

    #[test]
    fn mirror_rewriting_channel_selection_and_safe_cleanup_guards() {
        // 1. Mirror URL rewriting
        let mut cfg = UpdaterConfig::default();
        assert_eq!(
            rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).unwrap(),
            LATEST_MANIFEST_URL
        );

        cfg.source = UpdateSource::Mirror;
        cfg.mirror_preset = MirrorPreset::GhProxy;
        assert_eq!(
            rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).unwrap(),
            format!("https://gh-proxy.com/{LATEST_MANIFEST_URL}")
        );

        cfg.mirror_preset = MirrorPreset::GhFast;
        assert_eq!(
            rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).unwrap(),
            format!("https://ghfast.top/{LATEST_MANIFEST_URL}")
        );

        cfg.mirror_preset = MirrorPreset::Custom;
        cfg.custom_mirror_url = "  https://mirror.example.com///  ".into();
        assert_eq!(
            rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).unwrap(),
            format!("https://mirror.example.com/{LATEST_MANIFEST_URL}")
        );

        for invalid in [
            "http://insecure.example/",
            "",
            "   ",
            "https://",
            "https://mirror.example.com/has space/",
        ] {
            cfg.custom_mirror_url = invalid.into();
            assert!(
                rewrite_github_url_for_mirror(LATEST_MANIFEST_URL, &cfg).is_err(),
                "expected custom mirror '{invalid}' to be rejected"
            );
        }

        // 2. Sanitization & SHA256SUMS parsing
        assert_eq!(sanitize_exe_version_tag("alpha0.4"), "alpha0.4");
        assert_eq!(sanitize_exe_version_tag("v0.4.0-alpha.4"), "v0.4.0-alpha.4");
        assert_eq!(sanitize_exe_version_tag("../../evil"), "evil");
        assert_eq!(sanitize_exe_version_tag("..."), "latest");
        assert_eq!(sanitize_exe_version_tag(""), "latest");

        let sample_sha = "A".repeat(64);
        let sums = format!(
            "\u{feff}{}  PUBGAutoRec-alpha0.4-win-x64.exe\r\n{} *other.zip\r\nshort  bad.exe\r\n",
            sample_sha,
            "b".repeat(64)
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "PUBGAutoRec-alpha0.4-win-x64.exe").as_deref(),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "other.zip").as_deref(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(parse_sha256sums_for_file(&sums, "bad.exe"), None);
        assert_eq!(parse_sha256sums_for_file(&sums, "missing.exe"), None);

        // 3. Release channel selection
        let latest_entry = ReleaseChannelEntry {
            tag: "alpha0.4".into(),
            version: "0.4.0-alpha.4".into(),
            prerelease: true,
            published_at: "2026-12-29T00:00:00Z".into(),
            notes: "beta notes".into(),
            release_url: "https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.4".into(),
            exe: ReleaseAssetInfo {
                name: "PUBGAutoRec-alpha0.4-win-x64.exe".into(),
                url: "https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.4/PUBGAutoRec-alpha0.4-win-x64.exe".into(),
                sha256: "a".repeat(64),
                size_bytes: 1024,
            },
        };
        let stable_entry = ReleaseChannelEntry {
            tag: "v1.0.0".into(),
            version: "1.0.0".into(),
            prerelease: false,
            published_at: "2027-01-01T00:00:00Z".into(),
            notes: "stable".into(),
            release_url: "https://github.com/Lord2333/PUBGAutoRec/releases/tag/v1.0.0".into(),
            exe: ReleaseAssetInfo {
                name: "PUBGAutoRec-v1.0.0-win-x64.exe".into(),
                url: "https://github.com/Lord2333/PUBGAutoRec/releases/download/v1.0.0/PUBGAutoRec-v1.0.0-win-x64.exe".into(),
                sha256: "b".repeat(64),
                size_bytes: 2048,
            },
        };
        let manifest_with_stable = LatestManifest {
            schema_version: 1,
            latest: Some(latest_entry.clone()),
            stable: Some(stable_entry.clone()),
        };
        // Prerelease current version always tracks latest even if include_prerelease=false
        assert_eq!(
            select_release_channel(&manifest_with_stable, "0.3.0-alpha.3", false)
                .map(|e| e.tag.as_str()),
            Some("alpha0.4")
        );
        assert_eq!(
            select_release_channel(&manifest_with_stable, "alpha0.3", false)
                .map(|e| e.tag.as_str()),
            Some("alpha0.4")
        );
        // Stable current version with include_prerelease=false picks stable
        assert_eq!(
            select_release_channel(&manifest_with_stable, "0.9.0", false).map(|e| e.tag.as_str()),
            Some("v1.0.0")
        );
        // Stable current version with include_prerelease=true picks latest
        assert_eq!(
            select_release_channel(&manifest_with_stable, "0.9.0", true).map(|e| e.tag.as_str()),
            Some("alpha0.4")
        );
        let manifest_no_stable = LatestManifest {
            schema_version: 1,
            latest: Some(latest_entry),
            stable: None,
        };
        assert!(select_release_channel(&manifest_no_stable, "1.0.0", false).is_none());

        assert!(build_http_client().is_ok());

        // 4. Review Focus #4: cleanup_old_executable_on_startup rejects traversal, non-.exe,
        // current_exe, directories, and symlinks; removes valid old .exe + updates/ dir.
        let parent = tempfile::tempdir().unwrap();
        let root_dir = parent.path().join("app");
        std::fs::create_dir_all(&root_dir).unwrap();
        let cur = root_dir.join("PUBGAutoRec_alpha0.4.exe");
        let old = root_dir.join("PUBGAutoRec_alpha0.3.exe");
        let cfg_file = root_dir.join("config.json");
        let evil = parent.path().join("evil.exe");
        let traversal = root_dir.join("..").join("evil.exe");
        let fake_exe_dir = root_dir.join("dir.exe");
        let updates_dir = root_dir.join("updates");
        for f in [&cur, &old, &cfg_file, &evil] {
            std::fs::write(f, b"x").unwrap();
        }
        std::fs::create_dir_all(&fake_exe_dir).unwrap();
        std::fs::create_dir_all(&updates_dir).unwrap();
        std::fs::write(updates_dir.join("apply_update.cmd"), b"@echo off").unwrap();

        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &evil).is_err());
        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &traversal).is_err());
        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &cfg_file).is_err());
        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &cur).is_err());
        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &fake_exe_dir).is_err());

        #[cfg(unix)]
        {
            let symlink_in_root = root_dir.join("escape_link.exe");
            std::os::unix::fs::symlink(&evil, &symlink_in_root).unwrap();
            assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &symlink_in_root).is_err());
            assert!(evil.is_file());
        }

        assert!(evil.is_file() && cfg_file.is_file() && cur.is_file() && fake_exe_dir.is_dir());

        assert!(cleanup_old_executable_on_startup(&root_dir, &cur, &old).unwrap());
        assert!(!old.exists());
        assert!(!updates_dir.exists());
        // Second call when valid in-root old exe is already gone returns Ok(false)
        assert!(!cleanup_old_executable_on_startup(&root_dir, &cur, &old).unwrap());
    }

    #[tokio::test]
    async fn mock_http_update_download_verifies_sha256_and_deletes_part_on_mismatch() {
        let exe_payload = b"MZ-PUBGAutoRec-alpha0.4-binary-payload-verified".to_vec();
        let exe_sha = sha256_of(&exe_payload);
        let tampered_payload = b"MZ-TAMPERED-CORRUPT-BYTES".to_vec();

        let base_url_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let base_url_reader = Arc::clone(&base_url_slot);
        let exe_payload_srv = exe_payload.clone();
        let exe_sha_srv = exe_sha.clone();
        let tampered_srv = tampered_payload.clone();

        let (base_url, requests, server_handle) = spawn_mock_http_server(move |path| {
            let base = base_url_reader.lock().unwrap().clone();
            match path {
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "latest": {
                            "tag": "alpha0.4",
                            "version": "0.4.0-alpha.4",
                            "prerelease": true,
                            "published_at": "2026-12-29T08:00:00Z",
                            "notes": "Fix OBS & add self-updater",
                            "release_url": "https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.4",
                            "exe": {
                                "name": "PUBGAutoRec-alpha0.4-win-x64.exe",
                                "url": format!("{base}/PUBGAutoRec-alpha0.4-win-x64.exe"),
                                "sha256": exe_sha_srv,
                                "size_bytes": exe_payload_srv.len() as u64
                            }
                        },
                        "stable": null
                    });
                    MockRouteResponse {
                        status: 200,
                        content_type: "application/json",
                        body: serde_json::to_vec(&manifest).unwrap(),
                        stall_after_first_chunk: false,
                    }
                }
                "/PUBGAutoRec-alpha0.4-win-x64.exe" => MockRouteResponse {
                    status: 200,
                    content_type: "application/octet-stream",
                    body: exe_payload_srv.clone(),
                    stall_after_first_chunk: false,
                },
                "/tampered.exe" => MockRouteResponse {
                    status: 200,
                    content_type: "application/octet-stream",
                    body: tampered_srv.clone(),
                    stall_after_first_chunk: false,
                },
                "/missing-latest.json" => MockRouteResponse {
                    status: 404,
                    content_type: "text/plain",
                    body: b"Not Found".to_vec(),
                    stall_after_first_chunk: false,
                },
                "/releases?per_page=5" => {
                    let releases = serde_json::json!([
                        {
                            "tag_name": "alpha0.9",
                            "draft": true,
                            "prerelease": true,
                            "published_at": "2026-12-30T00:00:00Z",
                            "body": "Draft release must be skipped",
                            "html_url": "https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.9",
                            "assets": []
                        },
                        {
                            "tag_name": "latest-manifest",
                            "draft": false,
                            "prerelease": false,
                            "published_at": "2026-12-29T08:01:00Z",
                            "body": "Floating manifest tag must be skipped",
                            "html_url": "https://github.com/Lord2333/PUBGAutoRec/releases/tag/latest-manifest",
                            "assets": []
                        },
                        {
                            "tag_name": "alpha0.4",
                            "draft": false,
                            "prerelease": true,
                            "published_at": "2026-12-29T08:00:00Z",
                            "body": "Fallback release notes",
                            "html_url": "https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.4",
                            "assets": [
                                {
                                    "name": "PUBGAutoRec-alpha0.4-win-x64.exe",
                                    "browser_download_url": format!("{base}/PUBGAutoRec-alpha0.4-win-x64.exe"),
                                    "size": exe_payload_srv.len() as u64
                                },
                                {
                                    "name": "SHA256SUMS.txt",
                                    "browser_download_url": format!("{base}/SHA256SUMS.txt"),
                                    "size": 128
                                }
                            ]
                        }
                    ]);
                    MockRouteResponse {
                        status: 200,
                        content_type: "application/json",
                        body: serde_json::to_vec(&releases).unwrap(),
                        stall_after_first_chunk: false,
                    }
                }
                "/SHA256SUMS.txt" => {
                    let body = format!(
                        "{}  PUBGAutoRec-alpha0.4-win-x64.exe\r\n",
                        exe_sha_srv.to_ascii_uppercase()
                    );
                    MockRouteResponse {
                        status: 200,
                        content_type: "text/plain",
                        body: body.into_bytes(),
                        stall_after_first_chunk: false,
                    }
                }
                _ => MockRouteResponse {
                    status: 404,
                    content_type: "text/plain",
                    body: b"Not Found".to_vec(),
                    stall_after_first_chunk: false,
                },
            }
        })
        .await;
        *base_url_slot.lock().unwrap() = base_url.clone();

        let client = test_http_client();
        let cfg = UpdaterConfig::default();

        // Case A: valid latest.json + matching SHA-256 -> moves to <app_root>/PUBGAutoRec_alpha0.4.exe
        let manifest_url = format!("{base_url}/latest.json");
        let api_url = format!("{base_url}/releases?per_page=5");
        let check = check_for_updates(
            &client,
            &cfg,
            "0.3.0-alpha.3",
            Some(&manifest_url),
            Some(&api_url),
        )
        .await
        .unwrap();
        assert!(check.has_update);
        assert!(check.can_auto_apply);
        assert_eq!(check.latest_tag.as_deref(), Some("alpha0.4"));
        assert_eq!(check.latest_version.as_deref(), Some("0.4.0-alpha.4"));
        assert_eq!(check.sha256.as_deref(), Some(exe_sha.as_str()));
        assert_eq!(check.source_used, "manifest:github");

        let app_root_a = tempfile::tempdir().unwrap();
        let stages = Arc::new(Mutex::new(Vec::<String>::new()));
        let stages_cb = Arc::clone(&stages);
        let staged = download_and_verify_update(
            &client,
            app_root_a.path(),
            &check,
            &cfg,
            CancellationToken::new(),
            move |p| {
                stages_cb.lock().unwrap().push(p.stage);
            },
        )
        .await
        .unwrap();
        assert_eq!(staged, app_root_a.path().join("PUBGAutoRec_alpha0.4.exe"));
        assert_eq!(std::fs::read(&staged).unwrap(), exe_payload);
        assert!(!app_root_a
            .path()
            .join("updates")
            .join("PUBGAutoRec_alpha0.4.exe.part")
            .exists());
        let recorded_stages = stages.lock().unwrap().clone();
        assert!(recorded_stages.contains(&"downloading".to_string()));
        assert!(recorded_stages.contains(&"verifying".to_string()));
        assert_eq!(recorded_stages.last().map(String::as_str), Some("ready"));

        // Case B (Review Focus #4): tampered payload fails SHA-256 and deletes .part without touching existing exe
        let app_root_b = tempfile::tempdir().unwrap();
        let existing_exe = app_root_b.path().join("PUBGAutoRec_alpha0.3.exe");
        std::fs::write(&existing_exe, b"original-working-exe").unwrap();
        let mut tampered_check = check.clone();
        tampered_check.download_url = Some(format!("{base_url}/tampered.exe"));
        let err = download_and_verify_update(
            &client,
            app_root_b.path(),
            &tampered_check,
            &cfg,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("SHA-256"));
        assert!(!app_root_b
            .path()
            .join("updates")
            .join("PUBGAutoRec_alpha0.4.exe.part")
            .exists());
        assert!(!app_root_b.path().join("PUBGAutoRec_alpha0.4.exe").exists());
        assert_eq!(
            std::fs::read(&existing_exe).unwrap(),
            b"original-working-exe"
        );

        // Case C: /latest.json returns 404 -> direct fallback to /releases?per_page=5 + SHA256SUMS.txt
        let missing_manifest_url = format!("{base_url}/missing-latest.json");
        let fallback_check = check_for_updates(
            &client,
            &cfg,
            "0.3.0-alpha.3",
            Some(&missing_manifest_url),
            Some(&api_url),
        )
        .await
        .unwrap();
        assert!(fallback_check.has_update);
        assert!(fallback_check.can_auto_apply);
        assert_eq!(fallback_check.source_used, "github_api");
        assert_eq!(fallback_check.latest_tag.as_deref(), Some("alpha0.4"));
        assert_eq!(
            fallback_check.latest_version.as_deref(),
            Some("0.4.0-alpha.4")
        );
        assert_eq!(fallback_check.sha256.as_deref(), Some(exe_sha.as_str()));

        // Verify User-Agent header was sent to the fallback API
        let api_req = requests
            .lock()
            .unwrap()
            .iter()
            .find(|(p, _)| p == "/releases?per_page=5")
            .cloned()
            .expect("API fallback request recorded");
        assert_eq!(api_req.1.as_deref(), Some("PUBGAutoRec/0.3.0-alpha.3"));

        // Verify up-to-date check returns has_update=false and can_auto_apply=false
        let uptodate = check_for_updates(
            &client,
            &cfg,
            "0.4.0-alpha.4",
            Some(&manifest_url),
            Some(&api_url),
        )
        .await
        .unwrap();
        assert!(!uptodate.has_update);
        assert!(!uptodate.can_auto_apply);

        server_handle.abort();
    }

    #[tokio::test]
    async fn api_fallback_without_sha256sums_disables_auto_apply_and_blocks_download() {
        let (base_url, _requests, server_handle) = spawn_mock_http_server(move |path| match path {
            "/releases?per_page=5" => {
                let releases = serde_json::json!([
                    {
                        "tag_name": "alpha0.4",
                        "draft": false,
                        "prerelease": true,
                        "published_at": "2026-12-29T08:00:00Z",
                        "body": "No checksum asset",
                        "html_url": "https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.4",
                        "assets": [
                            {
                                "name": "PUBGAutoRec-alpha0.4-win-x64.exe",
                                "browser_download_url": "http://127.0.0.1:9/unverified.exe",
                                "size": 4096
                            }
                        ]
                    }
                ]);
                MockRouteResponse {
                    status: 200,
                    content_type: "application/json",
                    body: serde_json::to_vec(&releases).unwrap(),
                    stall_after_first_chunk: false,
                }
            }
            _ => MockRouteResponse {
                status: 404,
                content_type: "text/plain",
                body: b"Not Found".to_vec(),
                stall_after_first_chunk: false,
            },
        })
        .await;

        let client = test_http_client();
        let cfg = UpdaterConfig::default();
        let check = check_for_updates(
            &client,
            &cfg,
            "0.3.0-alpha.3",
            Some(&format!("{base_url}/404.json")),
            Some(&format!("{base_url}/releases?per_page=5")),
        )
        .await
        .unwrap();

        assert!(check.has_update);
        assert!(!check.can_auto_apply);
        assert!(check.sha256.is_none());

        let app_root = tempfile::tempdir().unwrap();
        let dl_err = download_and_verify_update(
            &client,
            app_root.path(),
            &check,
            &cfg,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(dl_err, AppError::InvalidInput(_)));

        server_handle.abort();
    }

    #[tokio::test]
    async fn download_cancellation_aborts_stream_and_removes_part_file() {
        let (base_url, _requests, server_handle) = spawn_mock_http_server(move |path| match path {
            "/slow.exe" => MockRouteResponse {
                status: 200,
                content_type: "application/octet-stream",
                body: vec![0x5Au8; 16 * 1024],
                stall_after_first_chunk: true,
            },
            _ => MockRouteResponse {
                status: 404,
                content_type: "text/plain",
                body: b"Not Found".to_vec(),
                stall_after_first_chunk: false,
            },
        })
        .await;

        let client = test_http_client();
        let cfg = UpdaterConfig::default();
        let app_root = tempfile::tempdir().unwrap();
        let update = UpdateCheckResult {
            current_version: "0.3.0-alpha.3".to_string(),
            has_update: true,
            can_auto_apply: true,
            latest_tag: Some("alpha0.4".to_string()),
            latest_version: Some("0.4.0-alpha.4".to_string()),
            prerelease: true,
            published_at: None,
            notes: String::new(),
            release_url: GITHUB_RELEASES_PAGE_URL.to_string(),
            download_url: Some(format!("{base_url}/slow.exe")),
            sha256: Some("a".repeat(64)),
            size_bytes: Some(1_064_960),
            source_used: "manifest:github".to_string(),
        };

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel_trigger.cancel();
        });

        let res =
            download_and_verify_update(&client, app_root.path(), &update, &cfg, cancel, |_| {})
                .await;

        assert!(matches!(res, Err(AppError::Cancelled)));
        assert!(!app_root
            .path()
            .join("updates")
            .join("PUBGAutoRec_alpha0.4.exe.part")
            .exists());
        assert!(!app_root.path().join("PUBGAutoRec_alpha0.4.exe").exists());

        server_handle.abort();
    }

    #[test]
    fn apply_update_script_uses_utf8_quotes_spaces_and_passes_cleanup_old() {
        let dir = tempfile::tempdir().unwrap();
        let app_root = dir.path().join("网吧 录屏");
        std::fs::create_dir_all(&app_root).unwrap();
        let new_exe = app_root.join("PUBGAutoRec_alpha0.4.exe");
        let old_exe = app_root.join("PUBGAutoRec.exe");

        let script = write_apply_update_script(&app_root, 4242, &new_exe, &old_exe).unwrap();
        assert_eq!(script, app_root.join("updates").join("apply_update.cmd"));

        let raw_bytes = std::fs::read(&script).unwrap();
        // UTF-8 without BOM
        assert!(!raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));

        let body = String::from_utf8(raw_bytes).unwrap();
        // Strictly CRLF line endings
        assert!(body.contains("\r\n"));
        assert!(!body.replace("\r\n", "").contains('\n'));
        assert!(body.starts_with("@echo off\r\nchcp 65001 >nul\r\n"));
        assert!(body.contains("tasklist /FI \"PID eq 4242\""));
        assert!(body.contains("ping -n 2 127.0.0.1 >nul"));
        assert!(body.contains("--cleanup-old"));
        assert!(body.contains(&format!(
            "start \"\" \"{}\" --cleanup-old \"{}\"",
            new_exe.to_string_lossy(),
            old_exe.to_string_lossy()
        )));

        // Escape `%` as `%%` so cmd.exe does not expand env vars or `%1` inside quoted paths
        let pct_root = dir.path().join("100%网吧 %PATH%");
        std::fs::create_dir_all(&pct_root).unwrap();
        let pct_new = pct_root.join("PUBGAutoRec_alpha0.4.exe");
        let pct_old = pct_root.join("PUBGAutoRec.exe");
        let pct_script = write_apply_update_script(&pct_root, 4242, &pct_new, &pct_old).unwrap();
        let pct_body = std::fs::read_to_string(&pct_script).unwrap();
        assert!(pct_body.contains(&format!(
            "start \"\" \"{}\" --cleanup-old \"{}\"",
            pct_new.to_string_lossy().replace('%', "%%"),
            pct_old.to_string_lossy().replace('%', "%%")
        )));
        assert!(!pct_body.contains("100%网吧"));
        assert!(pct_body.contains("100%%网吧 %%PATH%%"));

        // Reject embedded quote or newline injection
        let bad_path = app_root.join("evil\" & calc.exe");
        assert!(write_apply_update_script(&app_root, 4242, &bad_path, &old_exe).is_err());
        assert!(write_apply_update_script(&app_root, 0, &new_exe, &old_exe).is_err());
    }
}
