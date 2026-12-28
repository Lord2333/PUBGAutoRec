mod auth;
mod submit;
mod upos;

use std::path::Path;
use std::time::Duration;

use pubgautorec_plugin_sdk::{
    emit_event, load_plugin_env, read_initial_request_with_cancel, MatchMetaPayload, PluginEnv,
    PluginEvent, PluginRequest,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::auth::{
    delete_credential, fetch_nav_nickname, load_credential, load_settings, login_with_qr,
    save_credential, save_settings, BiliEndpoints, BiliSettings,
};
use crate::submit::{
    submit_video, try_extract_and_upload_cover, StudioPayload, SubmitApi,
};
use crate::upos::{upload_video, UposUploadRequest};

const QR_POLL_INTERVAL: Duration = Duration::from_secs(2);
const QR_MAX_WAIT: Duration = Duration::from_secs(180);

fn field_string(fields: &Value, key: &str) -> Option<String> {
    let val = fields.get(key)?;
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn field_tags(fields: &Value, key: &str) -> Option<String> {
    let val = fields.get(key)?;
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Array(items) => {
            let joined: Vec<String> = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            if joined.is_empty() {
                None
            } else {
                Some(joined.join(","))
            }
        }
        _ => None,
    }
}

fn field_bool(fields: &Value, key: &str) -> Option<bool> {
    let val = fields.get(key)?;
    match val {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        _ => None,
    }
}

fn fallback_title(file_path: &Path, match_meta: Option<&MatchMetaPayload>) -> String {
    if let Some(meta) = match_meta {
        let map = meta
            .map_name
            .as_deref()
            .or(meta.label.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (map, meta.kills) {
            (Some(m), Some(k)) => return format!("PUBG {m} {k}杀实战实录"),
            (Some(m), None) => return format!("PUBG {m} 实战实录"),
            (None, Some(k)) => return format!("PUBG {k}杀实战实录"),
            (None, None) => {}
        }
    }
    file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("PUBGAutoRec 实录")
        .to_string()
}

async fn handle_auth_status(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    env: &PluginEnv,
) -> PluginEvent {
    let cred = match load_credential(env) {
        Ok(Some(c)) => c,
        Ok(None) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("尚未绑定 B 站账号".to_string()),
            };
        }
        Err(err) => {
            return PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some(format!("读取 B 站登录凭证失败: {}", err.message)),
            };
        }
    };

    match fetch_nav_nickname(client, endpoints, &cred).await {
        Ok(nav) if nav.logged_in => {
            let mut updated = cred;
            if nav.uname.is_some() && updated.account_name != nav.uname {
                updated.account_name = nav.uname.clone();
                let _ = save_credential(env, &updated);
            }
            PluginEvent::AuthResult {
                logged_in: true,
                account_name: updated.account_name,
                message: Some("登录有效".to_string()),
            }
        }
        Ok(nav) => PluginEvent::AuthResult {
            logged_in: false,
            account_name: None,
            message: Some(format!(
                "B 站登录状态已失效 (code {}: {})，请重新扫码绑定",
                nav.code, nav.message
            )),
        },
        Err(err) => PluginEvent::AuthResult {
            logged_in: false,
            account_name: None,
            message: Some(format!("校验 B 站登录状态失败: {}", err.message)),
        },
    }
}

struct UploadArgs {
    file_path: String,
    file_size: u64,
    match_meta: Option<MatchMetaPayload>,
    fields: Value,
}

async fn handle_upload<F>(
    client: &reqwest::Client,
    endpoints: &BiliEndpoints,
    env: &PluginEnv,
    args: UploadArgs,
    cancel: CancellationToken,
    on_event: F,
) where
    F: Fn(PluginEvent) + Send + Sync + Clone + 'static,
{
    let UploadArgs {
        file_path,
        file_size: _declared_file_size,
        match_meta,
        fields,
    } = args;

    let cred = match load_credential(env) {
        Ok(Some(c)) => c,
        Ok(None) => {
            on_event(PluginEvent::Error {
                code: "auth_required".to_string(),
                message: "尚未登录 B 站，请先扫码绑定账号".to_string(),
            });
            return;
        }
        Err(err) => {
            on_event(PluginEvent::Error {
                code: err.code,
                message: err.message,
            });
            return;
        }
    };

    let path = Path::new(&file_path);
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            on_event(PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("目标路径不是有效视频文件: {file_path}"),
            });
            return;
        }
        Err(err) => {
            on_event(PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: format!("找不到待上传视频文件 ({file_path}): {err}"),
            });
            return;
        }
    };

    let actual_size = meta.len();
    if actual_size == 0 {
        on_event(PluginEvent::Error {
            code: "invalid_input".to_string(),
            message: "待上传视频文件大小为 0，无法投稿".to_string(),
        });
        return;
    }

    let prev_settings = load_settings(env).unwrap_or_default();
    let title = field_string(&fields, "title")
        .unwrap_or_else(|| fallback_title(path, match_meta.as_ref()));
    let tid_str = field_string(&fields, "tid").unwrap_or_else(|| prev_settings.tid.clone());
    let tid: u16 = tid_str
        .parse()
        .ok()
        .filter(|&v| v > 0)
        .unwrap_or(171);
    let tag = field_tags(&fields, "tag").unwrap_or_else(|| prev_settings.tag.clone());
    let desc = fields
        .get("desc")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let upcdn = field_string(&fields, "upcdn").unwrap_or_else(|| prev_settings.upcdn.clone());
    let auto_cover = field_bool(&fields, "auto_cover").unwrap_or(prev_settings.auto_cover);
    let submit_api_str =
        field_string(&fields, "submit_api").unwrap_or_else(|| prev_settings.submit_api.clone());
    let submit_api = SubmitApi::from_str_lossy(&submit_api_str);

    // Persist non-secret preferences in data_dir/settings.json (never secrets!).
    let next_settings = BiliSettings {
        tid: tid.to_string(),
        tag: tag.clone(),
        upcdn: upcdn.clone(),
        submit_api: match submit_api {
            SubmitApi::App => "app".to_string(),
            SubmitApi::Web => "web".to_string(),
        },
        auto_cover,
    };
    if let Err(err) = save_settings(env, &next_settings) {
        eprintln!("[bilibili] 保存默认偏好设置失败（不影响上传）: {}", err.message);
    }

    on_event(PluginEvent::Progress {
        percent: 0.0,
        uploaded_bytes: 0,
        total_bytes: actual_size,
        speed_bps: 0,
        stage: "uploading".to_string(),
        message: Some("正在申请 B 站 upos 上传线路...".to_string()),
    });

    let progress_cb = on_event.clone();
    let upload_res = upload_video(
        client,
        endpoints,
        &cred,
        UposUploadRequest {
            file_path: path,
            file_size: actual_size,
            upcdn: Some(upcdn.as_str()),
        },
        cancel.clone(),
        move |evt| match evt {
            PluginEvent::Progress {
                percent,
                uploaded_bytes,
                total_bytes,
                speed_bps,
                stage,
                message,
            } => {
                // Scale raw transfer progress to 0..96% so cover & submit finalizing remain monotonic.
                progress_cb(PluginEvent::Progress {
                    percent: (percent * 0.96).clamp(0.0, 96.0),
                    uploaded_bytes,
                    total_bytes,
                    speed_bps,
                    stage,
                    message,
                });
            }
            other => progress_cb(other),
        },
    )
    .await;

    let uploaded = match upload_res {
        Ok(res) => res,
        Err(err) => {
            on_event(PluginEvent::Error {
                code: err.code,
                message: err.message,
            });
            return;
        }
    };

    let cover_url = if auto_cover {
        on_event(PluginEvent::Progress {
            percent: 97.5,
            uploaded_bytes: actual_size,
            total_bytes: actual_size,
            speed_bps: 0,
            stage: "finalizing".to_string(),
            message: Some("正在截取第 2 秒作为视频封面...".to_string()),
        });
        match try_extract_and_upload_cover(
            client,
            endpoints,
            &cred,
            env.ffmpeg_bin.as_deref(),
            path,
            &cancel,
        )
        .await
        {
            Ok(url) => url.unwrap_or_default(),
            Err(err) => {
                on_event(PluginEvent::Error {
                    code: err.code,
                    message: err.message,
                });
                return;
            }
        }
    } else {
        String::new()
    };

    on_event(PluginEvent::Progress {
        percent: 99.0,
        uploaded_bytes: actual_size,
        total_bytes: actual_size,
        speed_bps: 0,
        stage: "finalizing".to_string(),
        message: Some(match submit_api {
            SubmitApi::App => "正在通过 App 接口提交 B 站稿件...".to_string(),
            SubmitApi::Web => "正在通过 Web 接口提交 B 站稿件...".to_string(),
        }),
    });

    let studio = StudioPayload::new(
        uploaded.filename,
        &title,
        tid,
        &tag,
        &desc,
        cover_url,
    );

    match submit_video(client, endpoints, &cred, &studio, submit_api, &cancel).await {
        Ok(submitted) => {
            on_event(PluginEvent::Progress {
                percent: 100.0,
                uploaded_bytes: actual_size,
                total_bytes: actual_size,
                speed_bps: 0,
                stage: "finalizing".to_string(),
                message: Some("稿件提交完成".to_string()),
            });
            let id_label = submitted
                .bvid
                .clone()
                .or_else(|| submitted.aid.map(|a| format!("av{a}")))
                .unwrap_or_else(|| format!("biz:{}", uploaded.biz_id));
            on_event(PluginEvent::Done {
                url: Some(submitted.url),
                message: Some(format!("B 站投稿成功 ({id_label})，等待平台审核")),
            });
        }
        Err(err) => {
            on_event(PluginEvent::Error {
                code: err.code,
                message: err.message,
            });
        }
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
            std::process::exit(1);
        }
    };

    let (request, cancel) = match read_initial_request_with_cancel() {
        Ok(pair) => pair,
        Err(msg) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            });
            std::process::exit(1);
        }
    };

    let client = match reqwest::Client::builder().build() {
        Ok(c) => c,
        Err(err) => {
            emit_event(&PluginEvent::Error {
                code: "network".to_string(),
                message: format!("初始化 HTTP 客户端失败: {err}"),
            });
            std::process::exit(1);
        }
    };

    let endpoints = BiliEndpoints::default();

    match request {
        PluginRequest::AuthStatus => {
            let evt = handle_auth_status(&client, &endpoints, &env).await;
            emit_event(&evt);
        }
        PluginRequest::AuthLogin { .. } => {
            let evt = login_with_qr(
                &client,
                &endpoints,
                &env,
                cancel,
                QR_POLL_INTERVAL,
                QR_MAX_WAIT,
                |e| emit_event(&e),
            )
            .await;
            emit_event(&evt);
        }
        PluginRequest::AuthLogout => match delete_credential(&env) {
            Ok(()) => emit_event(&PluginEvent::AuthResult {
                logged_in: false,
                account_name: None,
                message: Some("已清除 B 站登录凭证".to_string()),
            }),
            Err(err) => emit_event(&PluginEvent::Error {
                code: err.code,
                message: err.message,
            }),
        },
        PluginRequest::Upload {
            file_path,
            file_size,
            match_meta,
            fields,
        } => {
            handle_upload(
                &client,
                &endpoints,
                &env,
                UploadArgs {
                    file_path,
                    file_size,
                    match_meta,
                    fields,
                },
                cancel,
                |e| emit_event(&e),
            )
            .await;
        }
        PluginRequest::Cancel => {
            emit_event(&PluginEvent::Error {
                code: "cancelled".to_string(),
                message: "任务已取消".to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_upload_field_variants_cleanly() {
        let fields = json!({
            "title": "  PUBG 高光  ",
            "tid": 65,
            "tag": ["PUBG", "绝地求生", "下饭"],
            "auto_cover": "false"
        });
        assert_eq!(field_string(&fields, "title").as_deref(), Some("PUBG 高光"));
        assert_eq!(field_string(&fields, "tid").as_deref(), Some("65"));
        assert_eq!(
            field_tags(&fields, "tag").as_deref(),
            Some("PUBG,绝地求生,下饭")
        );
        assert_eq!(field_bool(&fields, "auto_cover"), Some(false));
    }

    #[tokio::test]
    async fn handle_upload_rejects_zero_byte_file_even_when_json_file_size_nonzero() {
        use crate::auth::{save_credential, test_http::test_client, BiliCredential};
        use std::sync::{Arc, Mutex};

        let data_tmp = tempfile::tempdir().unwrap();
        let secret_tmp = tempfile::tempdir().unwrap();
        let env = PluginEnv {
            data_dir: data_tmp.path().to_path_buf(),
            secret_dir: secret_tmp.path().to_path_buf(),
            ffmpeg_bin: None,
        };
        save_credential(
            &env,
            &BiliCredential {
                access_token: "tok".to_string(),
                refresh_token: "ref".to_string(),
                mid: 1,
                expires_in: 3600,
                sessdata: "sess".to_string(),
                bili_jct: "jct".to_string(),
                dede_user_id: "1".to_string(),
                cookies: vec![],
                account_name: Some("Tester".to_string()),
                platform: Some("BiliTV".to_string()),
            },
        )
        .unwrap();

        let empty_video = data_tmp.path().join("empty.mp4");
        std::fs::write(&empty_video, b"").unwrap();

        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        handle_upload(
            &test_client(),
            &BiliEndpoints::mock("http://127.0.0.1:1"),
            &env,
            UploadArgs {
                file_path: empty_video.to_string_lossy().into_owned(),
                file_size: 4096, // Caller passed non-zero size for a 0-byte file on disk
                match_meta: None,
                fields: json!({}),
            },
            CancellationToken::new(),
            move |evt| events_cb.lock().unwrap().push(evt),
        )
        .await;

        let emitted = events.lock().unwrap().clone();
        assert_eq!(emitted.len(), 1);
        assert!(
            matches!(&emitted[0], PluginEvent::Error { code, .. } if code == "invalid_input"),
            "expected invalid_input for 0-byte file, got {emitted:?}"
        );
    }
}
