use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use pubgautorec_plugin_sdk::{
    emit_event, load_plugin_env, read_initial_request, MatchMetaPayload, PluginEvent, PluginRequest,
};
use serde::Deserialize;

pub const DOUYIN_UPLOAD_URL: &str = "https://creator.douyin.com/creator-micro/content/upload";

const NO_LOGIN_ACCOUNT_NAME: &str = "免登录本地助手";
const DEFAULT_DONE_MESSAGE: &str = "已复制标题话题并定位视频，拖入浏览器即可发布";

/// Platform integration boundary for clipboard, browser launch, and file reveal.
pub trait AssistPlatform {
    fn copy_clipboard(&self, text: &str) -> Result<(), String>;
    fn open_url(&self, url: &str) -> Result<(), String>;
    fn reveal_file(&self, path: &Path) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RealPlatform;

#[derive(Debug, Deserialize)]
struct UploadFormFields {
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    title: String,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    hashtags: String,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_flexible_bool"
    )]
    open_browser: bool,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_flexible_bool"
    )]
    reveal_file: bool,
}

impl Default for UploadFormFields {
    fn default() -> Self {
        Self {
            title: String::new(),
            hashtags: String::new(),
            open_browser: true,
            reveal_file: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn deserialize_opt_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    })
}

fn deserialize_flexible_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::Bool(b)) => b,
        Some(serde_json::Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "false" | "0" | "no" | "off" => false,
            "true" | "1" | "yes" | "on" => true,
            _ => true,
        },
        Some(serde_json::Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(true),
        _ => true,
    })
}

/// Builds a clean Douyin caption by trimming the title, normalizing hashtags to `#tag`,
/// deduplicating hashtags while preserving first-seen order, and joining with spaces.
pub fn build_caption(title: &str, hashtags: &str) -> String {
    let clean_title = title.trim();
    let mut tags = Vec::new();
    let mut seen = HashSet::new();

    for raw in hashtags.split(|c: char| c.is_whitespace() || c == ',' || c == '，') {
        let body = raw.trim().trim_start_matches('#');
        if body.is_empty() {
            continue;
        }
        let normalized = format!("#{body}");
        let dedup_key = normalized.to_lowercase();
        if seen.insert(dedup_key) {
            tags.push(normalized);
        }
    }

    match (clean_title.is_empty(), tags.is_empty()) {
        (true, true) => String::new(),
        (false, true) => clean_title.to_string(),
        (true, false) => tags.join(" "),
        (false, false) => format!("{clean_title} {}", tags.join(" ")),
    }
}

/// Validates that a URL is an `https://` URL free of whitespace, control chars, or shell metachars.
pub fn validate_https_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed != url {
        return Err("URL 包含首尾空白字符".to_string());
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err("仅允许打开 https:// 安全链接".to_string());
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err("URL 缺少有效主机名".to_string());
    }
    if trimmed.chars().any(|c| {
        c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                '"' | '\'' | '&' | '|' | '<' | '>' | '^' | ';' | '`' | '$' | '%' | '!'
            )
    }) {
        return Err("URL 包含不安全字符".to_string());
    }
    Ok(())
}

/// Strips Windows extended-length verbatim prefixes (`\\?\` / `\\?\UNC\`) and normalizes slashes.
pub fn normalize_windows_path_str(raw: &str) -> String {
    let stripped = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    };
    stripped.replace('/', "\\")
}

/// Formats the exact raw argument passed to `explorer.exe` (`/select,"<path>"`).
pub fn format_windows_explorer_select_arg(path_str: &str) -> Result<String, String> {
    let normalized = normalize_windows_path_str(path_str.trim());
    if normalized.is_empty() {
        return Err("文件路径为空".to_string());
    }
    if normalized
        .chars()
        .any(|c| matches!(c, '"' | '\0' | '\r' | '\n'))
    {
        return Err("文件路径包含非法控制或引号字符".to_string());
    }
    Ok(format!("/select,\"{normalized}\""))
}

fn wait_briefly_for_handoff(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(windows)]
mod platform_impl {
    use super::*;
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn copy_clipboard_powershell(text: &str) -> Result<(), String> {
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 PowerShell 失败: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("写入 PowerShell 剪贴板管道失败: {e}"))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 PowerShell 失败: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "PowerShell Set-Clipboard 失败（{}）: {}",
                output.status,
                stderr.trim()
            ))
        }
    }

    fn copy_clipboard_clip(text: &str) -> Result<(), String> {
        let mut child = Command::new("clip.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 clip.exe 失败: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("写入 clip.exe 管道失败: {e}"))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("等待 clip.exe 失败: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "clip.exe 失败（{}）: {}",
                output.status,
                stderr.trim()
            ))
        }
    }

    impl AssistPlatform for RealPlatform {
        fn copy_clipboard(&self, text: &str) -> Result<(), String> {
            copy_clipboard_powershell(text).or_else(|ps_err| {
                copy_clipboard_clip(text)
                    .map_err(|clip_err| format!("{ps_err}；clip.exe 降级也失败: {clip_err}"))
            })
        }

        fn open_url(&self, url: &str) -> Result<(), String> {
            validate_https_url(url)?;

            if let Ok(mut child) = Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", url])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let status = wait_briefly_for_handoff(&mut child, Duration::from_millis(1500));
                if status.is_none_or(|s| s.success()) {
                    return Ok(());
                }
            }

            let mut fallback = Command::new("cmd.exe")
                .args(["/C", "start", "", url])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("打开默认浏览器失败: {e}"))?;

            if let Some(status) =
                wait_briefly_for_handoff(&mut fallback, Duration::from_millis(1500))
                    .filter(|s| !s.success())
            {
                return Err(format!("cmd start 打开链接失败（{status}）"));
            }
            Ok(())
        }

        fn reveal_file(&self, path: &Path) -> Result<(), String> {
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let select_arg = format_windows_explorer_select_arg(&resolved.to_string_lossy())?;

            let mut child = Command::new("explorer.exe")
                .raw_arg(&select_arg)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("启动资源管理器失败: {e}"))?;

            // Wait briefly so explorer.exe finishes delegating to the desktop shell before exit;
            // explorer.exe commonly returns exit code 1 even on success.
            let _ = wait_briefly_for_handoff(&mut child, Duration::from_millis(1500));
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod platform_impl {
    use super::*;

    fn try_pipe_clipboard(program: &str, args: &[&str], text: &str) -> Result<(), String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("{program} stdin: {e}"))?;
        }

        if let Some(status) = wait_briefly_for_handoff(&mut child, Duration::from_millis(1500)) {
            if status.success() {
                Ok(())
            } else {
                Err(format!("{program} exited with {status}"))
            }
        } else {
            Ok(())
        }
    }

    fn try_launch_command(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;

        if let Some(status) = wait_briefly_for_handoff(&mut child, Duration::from_millis(1000)) {
            if status.success() {
                Ok(())
            } else {
                Err(format!("{program} exited with {status}"))
            }
        } else {
            Ok(())
        }
    }

    impl AssistPlatform for RealPlatform {
        fn copy_clipboard(&self, text: &str) -> Result<(), String> {
            let candidates: &[(&str, &[&str])] = &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
                ("pbcopy", &[]),
            ];

            let mut errors = Vec::new();
            for (program, args) in candidates {
                match try_pipe_clipboard(program, args, text) {
                    Ok(()) => return Ok(()),
                    Err(err) => errors.push(err),
                }
            }
            Err(format!("未能写入系统剪贴板（{}）", errors.join("; ")))
        }

        fn open_url(&self, url: &str) -> Result<(), String> {
            validate_https_url(url)?;

            #[cfg(target_os = "macos")]
            let candidates = ["open", "xdg-open"];
            #[cfg(not(target_os = "macos"))]
            let candidates = ["xdg-open", "open"];

            let arg = std::ffi::OsStr::new(url);
            let mut errors = Vec::new();
            for program in candidates {
                match try_launch_command(program, &[arg]) {
                    Ok(()) => return Ok(()),
                    Err(err) => errors.push(err),
                }
            }
            Err(format!("未能打开浏览器（{}）", errors.join("; ")))
        }

        fn reveal_file(&self, path: &Path) -> Result<(), String> {
            #[cfg(target_os = "macos")]
            {
                let flag = std::ffi::OsStr::new("-R");
                try_launch_command("open", &[flag, path.as_os_str()])
                    .map_err(|e| format!("未能定位文件（{e}）"))
            }

            #[cfg(not(target_os = "macos"))]
            {
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let mut errors = Vec::new();
                for program in ["xdg-open", "open"] {
                    match try_launch_command(program, &[dir.as_os_str()]) {
                        Ok(()) => return Ok(()),
                        Err(err) => errors.push(err),
                    }
                }
                Err(format!("未能打开文件所在目录（{}）", errors.join("; ")))
            }
        }
    }
}

fn parse_upload_fields(fields: &serde_json::Value) -> UploadFormFields {
    if fields.is_object() {
        serde_json::from_value(fields.clone()).unwrap_or_default()
    } else {
        UploadFormFields::default()
    }
}

fn fallback_caption(path: &Path, match_meta: Option<&MatchMetaPayload>) -> String {
    if let Some(meta) = match_meta {
        if let Some(label) = meta.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return label.to_string();
        }
        let map = meta.map_name.as_deref().map(str::trim).unwrap_or("");
        match (map.is_empty(), meta.kills) {
            (false, Some(kills)) => return format!("{map} {kills}杀实战/下饭时刻"),
            (false, None) => return format!("{map} 实战/下饭时刻"),
            (true, Some(kills)) => return format!("{kills}杀实战/下饭时刻"),
            (true, None) => {}
        }
    }

    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "PUBG实战/下饭时刻".to_string())
}

pub fn handle_upload<P: AssistPlatform>(
    file_path: &str,
    match_meta: Option<&MatchMetaPayload>,
    fields: &serde_json::Value,
    platform: &P,
) -> PluginEvent {
    if file_path.trim().is_empty() {
        return PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: "视频文件路径不能为空".to_string(),
        };
    }

    let path = Path::new(file_path);
    if !path.exists() {
        return PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: format!("未找到待发布视频文件：{}", path.display()),
        };
    }
    if !path.is_file() {
        return PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: format!("指定路径不是有效视频文件：{}", path.display()),
        };
    }

    let form = parse_upload_fields(fields);
    let mut caption = build_caption(&form.title, &form.hashtags);
    if caption.is_empty() {
        caption = fallback_caption(path, match_meta);
    }

    let mut warnings = Vec::new();
    if let Err(err) = platform.copy_clipboard(&caption) {
        eprintln!("[douyin-assist] copy_clipboard warning: {err}");
        warnings.push(format!("剪贴板复制失败（{err}）"));
    }

    if form.open_browser {
        if let Err(err) = platform.open_url(DOUYIN_UPLOAD_URL) {
            eprintln!("[douyin-assist] open_url warning: {err}");
            warnings.push(format!("自动打开浏览器失败（{err}）"));
        }
    }

    if form.reveal_file {
        if let Err(err) = platform.reveal_file(path) {
            eprintln!("[douyin-assist] reveal_file warning: {err}");
            warnings.push(format!("定位视频文件失败（{err}）"));
        }
    }

    let message = if !warnings.is_empty() {
        format!(
            "已完成可用助手操作（注意：{}）；你仍可直接点击下方链接打开抖音创作者上传页",
            warnings.join("；")
        )
    } else {
        match (form.open_browser, form.reveal_file) {
            (true, true) => DEFAULT_DONE_MESSAGE.to_string(),
            (false, true) => "已复制标题话题并定位视频，可手动打开抖音创作者上传页发布".to_string(),
            (true, false) => "已复制标题话题并打开抖音创作者上传页，请拖入成片发布".to_string(),
            (false, false) => "已复制标题话题到剪贴板，请前往抖音创作者上传页发布".to_string(),
        }
    };

    PluginEvent::Done {
        url: Some(DOUYIN_UPLOAD_URL.to_string()),
        message: Some(message),
    }
}

pub fn handle_request<P: AssistPlatform>(request: PluginRequest, platform: &P) -> PluginEvent {
    match request {
        PluginRequest::AuthStatus => PluginEvent::AuthResult {
            logged_in: true,
            account_name: Some(NO_LOGIN_ACCOUNT_NAME.to_string()),
            message: Some("抖音发布助手无需登录，直接使用本地剪贴板与浏览器完成发布".to_string()),
        },
        PluginRequest::AuthLogin { .. } => PluginEvent::AuthResult {
            logged_in: true,
            account_name: Some(NO_LOGIN_ACCOUNT_NAME.to_string()),
            message: Some("抖音发布助手无需绑定账号，已就绪".to_string()),
        },
        PluginRequest::AuthLogout => PluginEvent::AuthResult {
            logged_in: true,
            account_name: Some(NO_LOGIN_ACCOUNT_NAME.to_string()),
            message: Some("抖音发布助手不保存任何登录凭证".to_string()),
        },
        PluginRequest::Upload {
            file_path,
            file_size: _,
            match_meta,
            fields,
        } => handle_upload(&file_path, match_meta.as_ref(), &fields, platform),
        PluginRequest::Cancel => PluginEvent::Error {
            code: "cancelled".to_string(),
            message: "已取消操作".to_string(),
        },
    }
}

fn main() {
    if let Err(err) = load_plugin_env() {
        // douyin-assist does not persist files or credentials, so allow manual CLI runs with a diagnostic note.
        eprintln!("[douyin-assist] notice: {err}");
    }

    let request = match read_initial_request() {
        Ok(req) => req,
        Err(err) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("读取插件请求失败：{err}"),
            });
            std::process::exit(1);
        }
    };

    let event = handle_request(request, &RealPlatform);
    emit_event(&event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::path::PathBuf;

    #[derive(Default)]
    struct MockPlatform {
        copied: RefCell<Vec<String>>,
        opened_urls: RefCell<Vec<String>>,
        revealed_paths: RefCell<Vec<PathBuf>>,
        fail_clipboard: Option<String>,
        fail_open_url: Option<String>,
        fail_reveal: Option<String>,
    }

    impl AssistPlatform for MockPlatform {
        fn copy_clipboard(&self, text: &str) -> Result<(), String> {
            if let Some(err) = &self.fail_clipboard {
                return Err(err.clone());
            }
            self.copied.borrow_mut().push(text.to_string());
            Ok(())
        }

        fn open_url(&self, url: &str) -> Result<(), String> {
            validate_https_url(url)?;
            if let Some(err) = &self.fail_open_url {
                return Err(err.clone());
            }
            self.opened_urls.borrow_mut().push(url.to_string());
            Ok(())
        }

        fn reveal_file(&self, path: &Path) -> Result<(), String> {
            if let Some(err) = &self.fail_reveal {
                return Err(err.clone());
            }
            self.revealed_paths.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
    }

    #[test]
    fn build_caption_normalizes_splits_and_deduplicates_preserving_order() {
        assert_eq!(
            build_caption("Erangel 4杀", "#PUBG 吃鸡"),
            "Erangel 4杀 #PUBG #吃鸡"
        );
        assert_eq!(
            build_caption(
                "  Erangel 4杀实战/下饭时刻  ",
                " #PUBG, 绝地求生，#pubg , ##吃鸡  # 吃鸡\t#下饭操作 "
            ),
            "Erangel 4杀实战/下饭时刻 #PUBG #绝地求生 #吃鸡 #下饭操作"
        );
        assert_eq!(build_caption("   ", "PUBG，吃鸡"), "#PUBG #吃鸡");
        assert_eq!(build_caption("吃鸡时刻", " , ， # "), "吃鸡时刻");
        assert_eq!(build_caption("  ", "   "), "");
    }

    #[test]
    fn validate_https_url_accepts_douyin_and_rejects_unsafe_urls() {
        assert!(validate_https_url(DOUYIN_UPLOAD_URL).is_ok());
        assert!(validate_https_url("http://creator.douyin.com/upload").is_err());
        assert!(validate_https_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(validate_https_url("javascript:alert(1)").is_err());
        assert!(validate_https_url("https://").is_err());
        assert!(validate_https_url("https://creator.douyin.com/a&calc.exe").is_err());
        assert!(validate_https_url("https://creator.douyin.com/%COMSPEC%").is_err());
        assert!(validate_https_url(" https://creator.douyin.com/upload").is_err());
        assert!(validate_https_url("https://creator.douyin.com/upload\n").is_err());
    }

    #[test]
    fn windows_explorer_select_arg_strips_verbatim_prefix_and_quotes_path() {
        assert_eq!(
            format_windows_explorer_select_arg(r"\\?\D:\PUBGAutoRec\exports\clip 1.mp4").unwrap(),
            r#"/select,"D:\PUBGAutoRec\exports\clip 1.mp4""#
        );
        assert_eq!(
            format_windows_explorer_select_arg(r"\\?\UNC\nas\share\PUBG 4杀.mp4").unwrap(),
            r#"/select,"\\nas\share\PUBG 4杀.mp4""#
        );
        assert_eq!(
            format_windows_explorer_select_arg("D:/PUBGAutoRec/exports/clip.mp4").unwrap(),
            r#"/select,"D:\PUBGAutoRec\exports\clip.mp4""#
        );
        assert!(format_windows_explorer_select_arg(r#"D:\bad"quote.mp4"#).is_err());
        assert!(format_windows_explorer_select_arg("   ").is_err());
    }

    #[test]
    fn handle_upload_runs_all_three_actions_and_emits_done() {
        let dir = tempfile::tempdir().unwrap();
        let video_path = dir.path().join("PUBGAutoRec_2026-12-28_Erangel.mp4");
        std::fs::write(&video_path, b"fake mp4 bytes").unwrap();

        let platform = MockPlatform::default();
        let req = PluginRequest::Upload {
            file_path: video_path.to_string_lossy().into_owned(),
            file_size: 14,
            match_meta: Some(MatchMetaPayload {
                map_name: Some("Erangel".to_string()),
                kills: Some(4),
                rank: Some(1),
                label: Some("Erangel".to_string()),
            }),
            fields: json!({
                "title": "Erangel 4杀实战/下饭时刻",
                "hashtags": "#PUBG 绝地求生，吃鸡 #pubg",
                "open_browser": true,
                "reveal_file": true
            }),
        };

        let evt = handle_request(req, &platform);
        assert_eq!(
            evt,
            PluginEvent::Done {
                url: Some(DOUYIN_UPLOAD_URL.to_string()),
                message: Some(DEFAULT_DONE_MESSAGE.to_string()),
            }
        );
        assert_eq!(
            *platform.copied.borrow(),
            vec!["Erangel 4杀实战/下饭时刻 #PUBG #绝地求生 #吃鸡"]
        );
        assert_eq!(*platform.opened_urls.borrow(), vec![DOUYIN_UPLOAD_URL]);
        assert_eq!(*platform.revealed_paths.borrow(), vec![video_path]);
    }

    #[test]
    fn handle_upload_respects_open_browser_and_reveal_file_toggles() {
        let dir = tempfile::tempdir().unwrap();
        let video_path = dir.path().join("clip.mp4");
        std::fs::write(&video_path, b"mp4").unwrap();
        let path_str = video_path.to_string_lossy().into_owned();

        // Omitted toggles default to true.
        let p_default = MockPlatform::default();
        let evt = handle_upload(
            &path_str,
            None,
            &json!({ "title": "默认开关", "hashtags": "#PUBG" }),
            &p_default,
        );
        assert!(matches!(evt, PluginEvent::Done { .. }));
        assert_eq!(p_default.copied.borrow().len(), 1);
        assert_eq!(p_default.opened_urls.borrow().len(), 1);
        assert_eq!(p_default.revealed_paths.borrow().len(), 1);

        // open_browser: false, reveal_file: true
        let p_no_browser = MockPlatform::default();
        let evt = handle_upload(
            &path_str,
            None,
            &json!({
                "title": "仅定位文件",
                "hashtags": "#PUBG",
                "open_browser": false,
                "reveal_file": true
            }),
            &p_no_browser,
        );
        assert!(matches!(evt, PluginEvent::Done { url: Some(ref u), .. } if u == DOUYIN_UPLOAD_URL));
        assert_eq!(*p_no_browser.copied.borrow(), vec!["仅定位文件 #PUBG"]);
        assert!(p_no_browser.opened_urls.borrow().is_empty());
        assert_eq!(*p_no_browser.revealed_paths.borrow(), vec![video_path.clone()]);

        // open_browser: true, reveal_file: false
        let p_no_reveal = MockPlatform::default();
        let evt = handle_upload(
            &path_str,
            None,
            &json!({
                "title": "仅开浏览器",
                "hashtags": "吃鸡",
                "open_browser": true,
                "reveal_file": false
            }),
            &p_no_reveal,
        );
        assert!(matches!(evt, PluginEvent::Done { url: Some(ref u), .. } if u == DOUYIN_UPLOAD_URL));
        assert_eq!(*p_no_reveal.copied.borrow(), vec!["仅开浏览器 #吃鸡"]);
        assert_eq!(*p_no_reveal.opened_urls.borrow(), vec![DOUYIN_UPLOAD_URL]);
        assert!(p_no_reveal.revealed_paths.borrow().is_empty());

        // Both disabled (including string bool values)
        let p_copy_only = MockPlatform::default();
        let evt = handle_upload(
            &path_str,
            None,
            &json!({
                "title": "只复制文案",
                "hashtags": "",
                "open_browser": "false",
                "reveal_file": false
            }),
            &p_copy_only,
        );
        assert!(matches!(evt, PluginEvent::Done { url: Some(ref u), .. } if u == DOUYIN_UPLOAD_URL));
        assert_eq!(*p_copy_only.copied.borrow(), vec!["只复制文案"]);
        assert!(p_copy_only.opened_urls.borrow().is_empty());
        assert!(p_copy_only.revealed_paths.borrow().is_empty());
    }

    #[test]
    fn handle_upload_returns_error_for_missing_empty_or_directory_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("does_not_exist.mp4");
        let platform = MockPlatform::default();

        let evt_missing = handle_upload(
            &missing_path.to_string_lossy(),
            None,
            &json!({ "title": "test" }),
            &platform,
        );
        assert!(
            matches!(evt_missing, PluginEvent::Error { ref code, .. } if code == "invalid_input")
        );

        let evt_dir = handle_upload(
            &dir.path().to_string_lossy(),
            None,
            &json!({ "title": "test" }),
            &platform,
        );
        assert!(matches!(evt_dir, PluginEvent::Error { ref code, .. } if code == "invalid_input"));

        let evt_empty = handle_upload("   ", None, &json!({ "title": "test" }), &platform);
        assert!(
            matches!(evt_empty, PluginEvent::Error { ref code, .. } if code == "invalid_input")
        );

        assert!(platform.copied.borrow().is_empty());
        assert!(platform.opened_urls.borrow().is_empty());
        assert!(platform.revealed_paths.borrow().is_empty());
    }

    #[test]
    fn handle_upload_degrades_gracefully_with_warnings_on_headless_platform() {
        let dir = tempfile::tempdir().unwrap();
        let video_path = dir.path().join("clip.mp4");
        std::fs::write(&video_path, b"mp4").unwrap();

        let platform = MockPlatform {
            fail_clipboard: Some("no display".to_string()),
            fail_reveal: Some("xdg-open missing".to_string()),
            ..MockPlatform::default()
        };

        let evt = handle_upload(
            &video_path.to_string_lossy(),
            None,
            &json!({ "title": "无头测试", "hashtags": "#PUBG" }),
            &platform,
        );

        match evt {
            PluginEvent::Done { url, message } => {
                assert_eq!(url.as_deref(), Some(DOUYIN_UPLOAD_URL));
                let msg = message.unwrap_or_default();
                assert!(msg.contains("剪贴板复制失败"));
                assert!(msg.contains("定位视频文件失败"));
            }
            other => panic!("expected Done with warnings, got {other:?}"),
        }
        assert_eq!(*platform.opened_urls.borrow(), vec![DOUYIN_UPLOAD_URL]);

        let platform_all_fail = MockPlatform {
            fail_clipboard: Some("no display".to_string()),
            fail_open_url: Some("no browser".to_string()),
            fail_reveal: Some("xdg-open missing".to_string()),
            ..MockPlatform::default()
        };
        let evt_all = handle_upload(
            &video_path.to_string_lossy(),
            None,
            &json!({ "title": "全失败测试", "hashtags": "#PUBG" }),
            &platform_all_fail,
        );
        match evt_all {
            PluginEvent::Done { url, message } => {
                assert_eq!(url.as_deref(), Some(DOUYIN_UPLOAD_URL));
                let msg = message.unwrap_or_default();
                assert!(msg.contains("剪贴板复制失败"));
                assert!(msg.contains("自动打开浏览器失败"));
                assert!(msg.contains("定位视频文件失败"));
            }
            other => panic!("expected Done with all warnings, got {other:?}"),
        }
    }

    #[test]
    fn handle_upload_falls_back_when_title_and_hashtags_are_empty() {
        let dir = tempfile::tempdir().unwrap();
        let video_path = dir.path().join("Erangel_Highlight.mp4");
        std::fs::write(&video_path, b"mp4").unwrap();
        let path_str = video_path.to_string_lossy().into_owned();

        let p_meta = MockPlatform::default();
        let meta = MatchMetaPayload {
            map_name: Some("Miramar".to_string()),
            kills: Some(7),
            rank: Some(2),
            label: None,
        };
        let _ = handle_upload(&path_str, Some(&meta), &json!({}), &p_meta);
        assert_eq!(*p_meta.copied.borrow(), vec!["Miramar 7杀实战/下饭时刻"]);

        let p_stem = MockPlatform::default();
        let _ = handle_upload(&path_str, None, &json!({}), &p_stem);
        assert_eq!(*p_stem.copied.borrow(), vec!["Erangel_Highlight"]);
    }

    #[test]
    fn auth_requests_report_no_login_required_and_cancel_returns_cancelled() {
        let platform = MockPlatform::default();

        for req in [
            PluginRequest::AuthStatus,
            PluginRequest::AuthLogin {
                auth_fields: json!({}),
            },
            PluginRequest::AuthLogout,
        ] {
            let evt = handle_request(req, &platform);
            match evt {
                PluginEvent::AuthResult {
                    logged_in,
                    account_name,
                    message,
                } => {
                    assert!(logged_in);
                    assert_eq!(account_name.as_deref(), Some(NO_LOGIN_ACCOUNT_NAME));
                    assert!(message.is_some());
                }
                other => panic!("expected AuthResult, got {other:?}"),
            }
        }

        let cancel_evt = handle_request(PluginRequest::Cancel, &platform);
        assert!(matches!(
            cancel_evt,
            PluginEvent::Error { ref code, .. } if code == "cancelled"
        ));
    }

    #[test]
    fn plugin_json_is_valid_and_matches_protocol_v1_schema() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../plugin.json")).expect("valid plugin.json");

        assert_eq!(manifest["api_version"], 1);
        assert_eq!(manifest["id"], "douyin-assist");
        assert_eq!(manifest["name"], "抖音发布助手");
        assert_eq!(manifest["version"], "0.3.0");
        assert_eq!(manifest["category"], "assistant");
        assert_eq!(manifest["runtime"], "native");
        assert_eq!(manifest["entry"]["windows"], "douyin-assist.exe");
        assert_eq!(manifest["entry"]["unix"], "douyin-assist");
        assert_eq!(manifest["auth"]["mode"], "none");
        assert_eq!(manifest["capabilities"]["supports_progress"], false);
        assert_eq!(manifest["capabilities"]["supports_cancel"], false);

        let fields = manifest["upload_fields"].as_array().expect("upload_fields array");
        let keys: Vec<&str> = fields
            .iter()
            .filter_map(|f| f.get("key").and_then(|k| k.as_str()))
            .collect();
        assert_eq!(keys, vec!["title", "hashtags", "open_browser", "reveal_file"]);
    }
}
