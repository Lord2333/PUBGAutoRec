use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use crate::config::{ExportAudioMode, WatermarkConfig, WatermarkMode, WatermarkPosition};
use crate::AppError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Probed media duration and audio stream count parsed from FFmpeg stderr.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaInfo {
    pub duration_sec: f64,
    pub audio_stream_count: u8,
}

/// One trimmed clip segment in a final export / montage pipeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSegment {
    pub clip_path: PathBuf,
    pub trim_start_sec: f64,
    pub trim_end_sec: f64,
    pub has_audio: bool,
    pub audio_stream_count: u8,
}

/// Planned FFmpeg export CLI arguments together with any non-fatal track fallback warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportCommandPlan {
    pub args: Vec<String>,
    pub fallback_warnings: Vec<String>,
}

/// Return canonical audio track labels corresponding to the probed OBS multi-track stream count.
pub fn audio_track_labels_for_count(count: u8) -> Vec<String> {
    match count {
        0 => Vec::new(),
        1 => vec!["full_mix".to_string()],
        2 => vec!["full_mix".to_string(), "desktop_only".to_string()],
        3 => vec![
            "full_mix".to_string(),
            "desktop_only".to_string(),
            "mic_only".to_string(),
        ],
        _ => vec![
            "full_mix".to_string(),
            "desktop_only".to_string(),
            "mic_only".to_string(),
            "game_only".to_string(),
        ],
    }
}

/// Supported H.264 video encoders for final export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoEncoder {
    H264Nvenc,
    Libx264,
}

/// Real-time export progress parsed from FFmpeg `-progress pipe:1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportProgress {
    pub percent: f32,
    pub out_time_sec: f64,
    pub total_sec: f64,
}

fn apply_no_window_std(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn apply_no_window_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn temp_mp4_path(output: &Path) -> PathBuf {
    let mut os = output.as_os_str().to_os_string();
    os.push(".tmp.mp4");
    PathBuf::from(os)
}

/// Resolve portable bundled FFmpeg binary under `<app_root>/bin/`, falling back to `"ffmpeg"` on PATH.
pub fn resolve_ffmpeg_binary(app_root: &Path) -> PathBuf {
    let win_bin = app_root.join("bin").join("ffmpeg.exe");
    if win_bin.is_file() {
        return win_bin;
    }
    let unix_bin = app_root.join("bin").join("ffmpeg");
    if unix_bin.is_file() {
        return unix_bin;
    }
    PathBuf::from("ffmpeg")
}

/// Build FFmpeg CLI arguments for fast lossless (`-c copy`) post-match rough cutting,
/// preserving the primary video stream and all recorded audio tracks.
pub fn build_rough_cut_args(
    input: &Path,
    start_sec: f64,
    end_sec: f64,
    output: &Path,
) -> Vec<String> {
    let start = if start_sec.is_finite() {
        start_sec.max(0.0)
    } else {
        0.0
    };
    let end = if end_sec.is_finite() {
        end_sec.max(start)
    } else {
        start
    };

    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-ss".to_string(),
        format!("{start:.3}"),
        "-to".to_string(),
        format!("{end:.3}"),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "0:a?".to_string(),
        "-c".to_string(),
        "copy".to_string(),
        "-avoid_negative_ts".to_string(),
        "make_zero".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Escape user text for FFmpeg `drawtext` filter arguments.
///
/// Order matters: `\` -> `\\` first, then `:` -> `\:`, `'` -> `\'`, `%` -> `%%`,
/// and line breaks (`\r\n`, `\r`, `\n`) normalized to a single space.
pub fn escape_drawtext_text(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .replace('\\', r"\\")
        .replace(':', r"\:")
        .replace('\'', r"\'")
        .replace('%', "%%")
}

/// Escape a filesystem path for FFmpeg filter parameters (e.g. `fontfile='C\:/Windows/Fonts/msyh.ttc'`).
pub fn escape_filter_path(path: &str) -> String {
    path.replace('\\', "/")
        .replace(':', r"\:")
        .replace('\'', r"\'")
}

/// Adapt an already-escaped string (`\'`) for safe embedding inside single-quoted
/// FFmpeg filter values (`text='...'`, `fontfile='...'`).
///
/// FFmpeg parses `-filter_complex` in two passes (`avfilter_graph_parse` then
/// `av_opt_set_from_string`): closing `'`, emitting `\\\'` (which Pass 1 turns into
/// `\'` for Pass 2), and reopening `'` ensures both odd apostrophes (`Player's`) and
/// apostrophes in `fontfile` paths (`O'Brien/font.ttf`) parse verbatim.
fn embed_in_single_quotes(escaped: &str) -> String {
    escaped.replace(r"\'", r"'\\\''")
}

fn normalize_drawtext_color(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return format!("#{hex}");
        }
        if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let mut expanded = String::with_capacity(7);
            expanded.push('#');
            for ch in hex.chars() {
                expanded.push(ch);
                expanded.push(ch);
            }
            return expanded;
        }
    } else if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return format!("0x{hex}");
        }
    } else if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        return trimmed.to_string();
    }
    "#FFFFFF".to_string()
}

fn validate_segments(segments: &[ExportSegment]) -> Result<f64, AppError> {
    if segments.is_empty() {
        return Err(AppError::InvalidInput(
            "export segments cannot be empty".to_string(),
        ));
    }

    let mut total_sec = 0.0;
    for (idx, seg) in segments.iter().enumerate() {
        if !seg.trim_start_sec.is_finite() || !seg.trim_end_sec.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "segment {idx} has non-finite trim timestamps"
            )));
        }
        if seg.trim_start_sec < 0.0 {
            return Err(AppError::InvalidInput(format!(
                "segment {idx} has negative trim_start_sec: {}",
                seg.trim_start_sec
            )));
        }
        if seg.trim_end_sec <= seg.trim_start_sec {
            return Err(AppError::InvalidInput(format!(
                "segment {idx} has invalid trim range: {}..{}",
                seg.trim_start_sec, seg.trim_end_sec
            )));
        }
        total_sec += seg.trim_end_sec - seg.trim_start_sec;
    }

    Ok(total_sec)
}

/// Build FFmpeg CLI arguments for precise frame-trimmed concatenation, multi-track audio
/// selection/exclusion (with graceful legacy single-track fallback), optional audio-less
/// silence synthesis (`anullsrc`), custom text/image watermark burn-in, and H.264/AAC encoding.
#[allow(clippy::too_many_arguments)]
pub fn build_export_args(
    segments: &[ExportSegment],
    watermark: &WatermarkConfig,
    resolved_font: Option<&Path>,
    resolved_watermark_image: Option<&Path>,
    encoder: VideoEncoder,
    audio_mode: ExportAudioMode,
    output: &Path,
) -> Result<ExportCommandPlan, AppError> {
    validate_segments(segments)?;

    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];

    for seg in segments {
        args.push("-i".to_string());
        args.push(seg.clip_path.to_string_lossy().into_owned());
    }

    let use_image_watermark = watermark.enabled
        && watermark.mode == WatermarkMode::Image
        && resolved_watermark_image.is_some();
    if watermark.enabled
        && watermark.mode == WatermarkMode::Image
        && resolved_watermark_image.is_none()
    {
        tracing::warn!(
            "image watermark enabled without resolved image path; exporting without watermark"
        );
    }

    let wm_input_idx = segments.len();
    if let (true, Some(img_path)) = (use_image_watermark, resolved_watermark_image) {
        args.push("-i".to_string());
        args.push(img_path.to_string_lossy().into_owned());
    }

    let mut filter_parts: Vec<String> = Vec::with_capacity(segments.len() * 2 + 4);
    let mut concat_inputs = String::new();
    let mut fallback_warnings: Vec<String> = Vec::new();
    let is_muted = audio_mode == ExportAudioMode::Mute;
    let target_audio_idx: Option<u8> = match audio_mode {
        ExportAudioMode::All => Some(0),
        ExportAudioMode::ExcludeMic => Some(1),
        ExportAudioMode::GameOnly => Some(3),
        ExportAudioMode::Mute => None,
    };

    for (i, seg) in segments.iter().enumerate() {
        let s = seg.trim_start_sec;
        let e = seg.trim_end_sec;
        let dur = e - s;

        filter_parts.push(format!(
            "[{i}:v]trim=start={s:.3}:end={e:.3},setpts=PTS-STARTPTS[v{i}]"
        ));

        if let Some(target_idx) = target_audio_idx {
            let effective_audio_streams = if seg.audio_stream_count > 0 {
                seg.audio_stream_count
            } else if seg.has_audio {
                1
            } else {
                0
            };

            if effective_audio_streams == 0 {
                filter_parts.push(format!(
                    "anullsrc=channel_layout=stereo:sample_rate=48000,atrim=duration={dur:.3},asetpts=PTS-STARTPTS[a{i}]"
                ));
            } else if target_idx < effective_audio_streams {
                filter_parts.push(format!(
                    "[{i}:a:{target_idx}]atrim=start={s:.3}:end={e:.3},asetpts=PTS-STARTPTS[a{i}]"
                ));
            } else {
                filter_parts.push(format!(
                    "[{i}:a:0]atrim=start={s:.3}:end={e:.3},asetpts=PTS-STARTPTS[a{i}]"
                ));
                let warning = match audio_mode {
                    ExportAudioMode::ExcludeMic => {
                        "部分旧版或单音轨素材缺少独立电脑音轨（Track 2），“剔除麦克风”模式已自动回退为全混音（Track 1）导出".to_string()
                    }
                    ExportAudioMode::GameOnly => {
                        "部分素材未录制纯游戏进程音轨（Track 4），“纯游戏原声”模式已自动回退为全混音（Track 1）导出".to_string()
                    }
                    ExportAudioMode::All | ExportAudioMode::Mute => unreachable!(),
                };
                if !fallback_warnings.contains(&warning) {
                    fallback_warnings.push(warning);
                }
            }

            concat_inputs.push_str(&format!("[v{i}][a{i}]"));
        } else {
            concat_inputs.push_str(&format!("[v{i}]"));
        }
    }

    let k = segments.len();
    if is_muted {
        filter_parts.push(format!("{concat_inputs}concat=n={k}:v=1:a=0[vcat]"));
    } else {
        filter_parts.push(format!("{concat_inputs}concat=n={k}:v=1:a=1[vcat][acat]"));
    }

    let opacity = if watermark.opacity.is_finite() {
        watermark.opacity.clamp(0.0, 1.0)
    } else {
        0.75
    };
    let mx = watermark.margin_x;
    let my = watermark.margin_y;

    let final_video_label = if watermark.enabled
        && watermark.mode == WatermarkMode::Text
        && !watermark.text.is_empty()
    {
        let escaped_text = embed_in_single_quotes(&escape_drawtext_text(&watermark.text));
        let font_size = watermark.font_size.max(8);
        let color = normalize_drawtext_color(&watermark.color);
        let (x, y) = match watermark.position {
            WatermarkPosition::TopLeft => (format!("{mx}"), format!("{my}")),
            WatermarkPosition::TopRight => (format!("w-tw-{mx}"), format!("{my}")),
            WatermarkPosition::BottomLeft => (format!("{mx}"), format!("h-th-{my}")),
            WatermarkPosition::BottomRight => (format!("w-tw-{mx}"), format!("h-th-{my}")),
        };

        let font_opt = match resolved_font {
            Some(font_path) => {
                let escaped_font =
                    embed_in_single_quotes(&escape_filter_path(&font_path.to_string_lossy()));
                format!("fontfile='{escaped_font}':")
            }
            None => String::new(),
        };

        filter_parts.push(format!(
            "[vcat]drawtext={font_opt}text='{escaped_text}':fontsize={font_size}:fontcolor={color}@{opacity:.2}:x={x}:y={y}:shadowcolor=black@0.6:shadowx=2:shadowy=2[vout]"
        ));
        "[vout]"
    } else if use_image_watermark {
        let ratio = (watermark.scale_percent.clamp(1, 100) as f64) / 100.0;
        let (x, y) = match watermark.position {
            WatermarkPosition::TopLeft => (format!("{mx}"), format!("{my}")),
            WatermarkPosition::TopRight => (format!("W-w-{mx}"), format!("{my}")),
            WatermarkPosition::BottomLeft => (format!("{mx}"), format!("H-h-{my}")),
            WatermarkPosition::BottomRight => (format!("W-w-{mx}"), format!("H-h-{my}")),
        };

        filter_parts.push(format!(
            "[{wm_input_idx}:v]format=rgba,colorchannelmixer=aa={opacity:.2}[wm_a]"
        ));
        filter_parts.push(format!(
            "[wm_a][vcat]scale2ref=w=iw*{ratio:.4}:h=ow/mdar[wm_s][vbase]"
        ));
        filter_parts.push(format!("[vbase][wm_s]overlay={x}:{y}[vout]"));
        "[vout]"
    } else {
        "[vcat]"
    };

    let filter_complex = filter_parts.join(";");
    args.push("-filter_complex".to_string());
    args.push(filter_complex);
    args.push("-map".to_string());
    args.push(final_video_label.to_string());
    if !is_muted {
        args.push("-map".to_string());
        args.push("[acat]".to_string());
    }
    args.push("-progress".to_string());
    args.push("pipe:1".to_string());
    args.push("-nostats".to_string());

    match encoder {
        VideoEncoder::H264Nvenc => {
            args.extend([
                "-c:v".to_string(),
                "h264_nvenc".to_string(),
                "-preset".to_string(),
                "p4".to_string(),
                "-cq".to_string(),
                "21".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
            ]);
        }
        VideoEncoder::Libx264 => {
            args.extend([
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "veryfast".to_string(),
                "-crf".to_string(),
                "21".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
            ]);
        }
    }

    if is_muted {
        args.push("-an".to_string());
    } else {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "192k".to_string(),
        ]);
    }

    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);

    Ok(ExportCommandPlan {
        args,
        fallback_warnings,
    })
}

/// Parse a single `-progress pipe:1` output line from FFmpeg into `ExportProgress`.
pub fn parse_progress_line(line: &str, total_sec: f64) -> Option<ExportProgress> {
    let trimmed = line.trim();
    let safe_total = if total_sec.is_finite() && total_sec > 0.0 {
        total_sec
    } else {
        0.0
    };

    if let Some(val) = trimmed.strip_prefix("out_time_us=") {
        let us = val.trim().parse::<i64>().ok()?;
        let out_time_sec = (us.max(0) as f64) / 1_000_000.0;
        let percent = if safe_total > 0.0 {
            ((out_time_sec / safe_total) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };
        return Some(ExportProgress {
            percent,
            out_time_sec,
            total_sec: safe_total,
        });
    }

    if trimmed == "progress=end" && safe_total > 0.0 {
        return Some(ExportProgress {
            percent: 100.0,
            out_time_sec: safe_total,
            total_sec: safe_total,
        });
    }

    None
}

/// Parse `ffmpeg -hide_banner -i <path>` stderr for duration and audio stream count without needing `ffprobe`.
pub fn parse_probe_stderr_info(stderr: &str) -> Result<MediaInfo, AppError> {
    let mut duration_sec: Option<f64> = None;
    let mut audio_stream_count: u8 = 0;

    for line in stderr.lines() {
        let trimmed = line.trim();

        if duration_sec.is_none() {
            if let Some(after) = trimmed.strip_prefix("Duration:") {
                let token = after
                    .trim_start()
                    .split([',', ' ', '\t'])
                    .next()
                    .unwrap_or("")
                    .trim();
                if token.eq_ignore_ascii_case("N/A") || token.is_empty() {
                    return Err(AppError::Parse(
                        "media duration reported as N/A by ffmpeg".to_string(),
                    ));
                }
                duration_sec = Some(parse_hms_duration(token)?);
            }
        }

        if (trimmed.starts_with("Stream #") && trimmed.contains("Audio:"))
            || trimmed.starts_with("Audio:")
        {
            audio_stream_count = audio_stream_count.saturating_add(1);
        }
    }

    let dur = duration_sec.ok_or_else(|| {
        AppError::Parse("failed to find Duration line in ffmpeg probe stderr".to_string())
    })?;
    Ok(MediaInfo {
        duration_sec: dur,
        audio_stream_count,
    })
}

/// Parse `ffmpeg -hide_banner -i <path>` stderr for `(duration_sec, has_audio)` without needing `ffprobe`.
pub fn parse_probe_stderr(stderr: &str) -> Result<(f64, bool), AppError> {
    let info = parse_probe_stderr_info(stderr)?;
    Ok((info.duration_sec, info.audio_stream_count > 0))
}

fn parse_hms_duration(token: &str) -> Result<f64, AppError> {
    let mut parts = token.split(':');
    let hours_str = parts
        .next()
        .ok_or_else(|| AppError::Parse(format!("invalid duration format: {token}")))?;
    let mins_str = parts
        .next()
        .ok_or_else(|| AppError::Parse(format!("invalid duration format: {token}")))?;
    let secs_str = parts
        .next()
        .ok_or_else(|| AppError::Parse(format!("invalid duration format: {token}")))?;
    if parts.next().is_some() {
        return Err(AppError::Parse(format!("invalid duration format: {token}")));
    }

    let hours: f64 = hours_str
        .parse()
        .map_err(|_| AppError::Parse(format!("invalid hours in duration: {token}")))?;
    let mins: f64 = mins_str
        .parse()
        .map_err(|_| AppError::Parse(format!("invalid minutes in duration: {token}")))?;
    let secs: f64 = secs_str
        .parse()
        .map_err(|_| AppError::Parse(format!("invalid seconds in duration: {token}")))?;

    let total = hours * 3600.0 + mins * 60.0 + secs;
    if !total.is_finite() || total < 0.0 {
        return Err(AppError::Parse(format!(
            "duration out of range: {token}"
        )));
    }
    Ok(total)
}

/// Probe media duration and audio stream count by running `ffmpeg -hide_banner -i <path>`.
pub fn probe_media_streams(ffmpeg_bin: &Path, media_path: &Path) -> Result<MediaInfo, AppError> {
    let mut cmd = std::process::Command::new(ffmpeg_bin);
    cmd.arg("-hide_banner")
        .arg("-i")
        .arg(media_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    apply_no_window_std(&mut cmd);

    let output = cmd.output().map_err(|e| {
        AppError::Ffmpeg(format!(
            "failed to spawn ffmpeg ({}) for probe: {e}",
            ffmpeg_bin.display()
        ))
    })?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_probe_stderr_info(&stderr).map_err(|e| {
        let snippet = stderr
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(4)
            .collect::<Vec<_>>()
            .join(" | ");
        AppError::Ffmpeg(format!(
            "failed to probe media {}: {e} ({snippet})",
            media_path.display()
        ))
    })
}

/// Probe media duration and whether an audio stream exists by running `ffmpeg -hide_banner -i <path>`.
pub fn probe_media_info(ffmpeg_bin: &Path, media_path: &Path) -> Result<(f64, bool), AppError> {
    let info = probe_media_streams(ffmpeg_bin, media_path)?;
    Ok((info.duration_sec, info.audio_stream_count > 0))
}

/// Probe whether `h264_nvenc` is actually usable on the current GPU/driver via a 1-frame null test,
/// falling back cleanly to `VideoEncoder::Libx264` when unavailable.
pub fn detect_best_export_encoder(ffmpeg_bin: &Path) -> VideoEncoder {
    let mut cmd = std::process::Command::new(ffmpeg_bin);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:d=0.1",
        "-frames:v",
        "1",
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        "h264_nvenc",
        "-f",
        "null",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    apply_no_window_std(&mut cmd);

    match cmd.status() {
        Ok(status) if status.success() => VideoEncoder::H264Nvenc,
        _ => VideoEncoder::Libx264,
    }
}

/// Detect an installed system CJK-capable font so Chinese text watermarks never render tofu boxes.
pub fn detect_default_cjk_font() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
        let fonts_dir = PathBuf::from(windir).join("Fonts");
        let candidates = [
            "msyh.ttc",
            "msyhbd.ttc",
            "simhei.ttf",
            "simsun.ttc",
            "msyh.ttf",
            "arial.ttf",
        ];
        for name in candidates {
            let p = fonts_dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    #[cfg(not(windows))]
    {
        let candidates = [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ];
        for path_str in candidates {
            let p = PathBuf::from(path_str);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
}

/// Execute a lossless (`-c copy`) rough-cut asynchronously, writing atomically via `<output>.tmp.mp4`.
pub async fn run_rough_cut(
    ffmpeg_bin: &Path,
    input: &Path,
    start_sec: f64,
    end_sec: f64,
    output: &Path,
) -> Result<(), AppError> {
    if !start_sec.is_finite() || !end_sec.is_finite() || start_sec < 0.0 || end_sec <= start_sec {
        return Err(AppError::InvalidInput(format!(
            "invalid rough-cut range: {start_sec}..{end_sec}"
        )));
    }

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    let tmp_output = temp_mp4_path(output);
    let _ = tokio::fs::remove_file(&tmp_output).await;

    let args = build_rough_cut_args(input, start_sec, end_sec, &tmp_output);
    let mut cmd = tokio::process::Command::new(ffmpeg_bin);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_no_window_tokio(&mut cmd);

    let out = cmd.output().await.map_err(|e| {
        AppError::Ffmpeg(format!(
            "failed to spawn ffmpeg ({}) for rough cut: {e}",
            ffmpeg_bin.display()
        ))
    })?;

    if !out.status.success() {
        let _ = tokio::fs::remove_file(&tmp_output).await;
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(AppError::Ffmpeg(format!(
            "ffmpeg rough cut failed with {}: {}",
            out.status,
            stderr.trim()
        )));
    }

    let meta = match tokio::fs::metadata(&tmp_output).await {
        Ok(m) => m,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp_output).await;
            return Err(AppError::Ffmpeg(format!(
                "rough cut output missing after ffmpeg exited 0: {e}"
            )));
        }
    };
    if meta.len() == 0 {
        let _ = tokio::fs::remove_file(&tmp_output).await;
        return Err(AppError::Ffmpeg(
            "rough cut produced an empty 0-byte MP4 file".to_string(),
        ));
    }

    tokio::fs::rename(&tmp_output, output).await?;
    Ok(())
}

/// Run final concatenated & watermarked MP4 export with live progress callbacks,
/// multi-track audio mode selection, cancellation support, atomic `<output>.tmp.mp4` staging,
/// and one-shot `h264_nvenc` -> `libx264` fallback.
///
/// Returns any deduplicated fallback warnings emitted when requested audio tracks were absent.
#[allow(clippy::too_many_arguments)]
pub async fn run_export<F>(
    ffmpeg_bin: &Path,
    segments: &[ExportSegment],
    watermark: &WatermarkConfig,
    resolved_image: Option<&Path>,
    audio_mode: ExportAudioMode,
    output: &Path,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<Vec<String>, AppError>
where
    F: Fn(ExportProgress) + Send + Sync,
{
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    let total_sec = validate_segments(segments)?;

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    let resolved_font: Option<PathBuf> = if watermark.enabled && watermark.mode == WatermarkMode::Text
    {
        watermark
            .font_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(detect_default_cjk_font)
    } else {
        None
    };

    let effective_image: Option<PathBuf> =
        if watermark.enabled && watermark.mode == WatermarkMode::Image {
            resolved_image.map(Path::to_path_buf).or_else(|| {
                watermark
                    .image_path
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_file())
            })
        } else {
            None
        };

    let ffmpeg_for_probe = ffmpeg_bin.to_path_buf();
    let initial_encoder =
        tokio::task::spawn_blocking(move || detect_best_export_encoder(&ffmpeg_for_probe))
            .await
            .unwrap_or(VideoEncoder::Libx264);

    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    match run_export_attempt(
        ffmpeg_bin,
        segments,
        watermark,
        resolved_font.as_deref(),
        effective_image.as_deref(),
        initial_encoder,
        audio_mode,
        output,
        total_sec,
        &cancel,
        &on_progress,
    )
    .await
    {
        Ok(warnings) => {
            for warning in &warnings {
                tracing::warn!("{warning}");
            }
            Ok(warnings)
        }
        Err(AppError::Cancelled) => Err(AppError::Cancelled),
        Err(nvenc_err) if initial_encoder == VideoEncoder::H264Nvenc => {
            tracing::warn!(
                "h264_nvenc export failed ({nvenc_err}); retrying once with libx264 fallback"
            );
            let warnings = run_export_attempt(
                ffmpeg_bin,
                segments,
                watermark,
                resolved_font.as_deref(),
                effective_image.as_deref(),
                VideoEncoder::Libx264,
                audio_mode,
                output,
                total_sec,
                &cancel,
                &on_progress,
            )
            .await?;
            for warning in &warnings {
                tracing::warn!("{warning}");
            }
            Ok(warnings)
        }
        Err(err) => Err(err),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_export_attempt<F>(
    ffmpeg_bin: &Path,
    segments: &[ExportSegment],
    watermark: &WatermarkConfig,
    resolved_font: Option<&Path>,
    resolved_image: Option<&Path>,
    encoder: VideoEncoder,
    audio_mode: ExportAudioMode,
    output: &Path,
    total_sec: f64,
    cancel: &CancellationToken,
    on_progress: &F,
) -> Result<Vec<String>, AppError>
where
    F: Fn(ExportProgress) + Send + Sync,
{
    let tmp_output = temp_mp4_path(output);
    let _ = tokio::fs::remove_file(&tmp_output).await;

    let plan = build_export_args(
        segments,
        watermark,
        resolved_font,
        resolved_image,
        encoder,
        audio_mode,
        &tmp_output,
    )?;

    let mut cmd = tokio::process::Command::new(ffmpeg_bin);
    cmd.args(&plan.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_no_window_tokio(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| {
        AppError::Ffmpeg(format!(
            "failed to spawn ffmpeg ({}) for export: {e}",
            ffmpeg_bin.display()
        ))
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Ffmpeg("failed to capture ffmpeg stdout pipe".to_string()))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| AppError::Ffmpeg("failed to capture ffmpeg stderr pipe".to_string()))?;

    // Drain stderr concurrently to prevent child pipe buffer deadlock.
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf).await;
        buf
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut emitted_complete = false;

    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = stderr_task.await;
                let _ = tokio::fs::remove_file(&tmp_output).await;
                return Err(AppError::Cancelled);
            }
            line_res = lines.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        if let Some(progress) = parse_progress_line(&line, total_sec) {
                            if progress.percent >= 100.0 {
                                emitted_complete = true;
                            }
                            on_progress(progress);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("error reading ffmpeg progress stream: {e}");
                        break;
                    }
                }
            }
        }
    }

    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = stderr_task.await;
            let _ = tokio::fs::remove_file(&tmp_output).await;
            return Err(AppError::Cancelled);
        }
        status_res = child.wait() => {
            status_res.map_err(|e| AppError::Ffmpeg(format!("failed waiting on ffmpeg: {e}")))?
        }
    };

    let stderr_bytes = stderr_task.await.unwrap_or_default();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);

    if !status.success() {
        let _ = tokio::fs::remove_file(&tmp_output).await;
        return Err(AppError::Ffmpeg(format!(
            "ffmpeg export failed with {status}: {}",
            stderr_text.trim()
        )));
    }

    let meta = match tokio::fs::metadata(&tmp_output).await {
        Ok(m) => m,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp_output).await;
            return Err(AppError::Ffmpeg(format!(
                "export temp output missing after ffmpeg exited 0: {e}"
            )));
        }
    };
    if meta.len() == 0 {
        let _ = tokio::fs::remove_file(&tmp_output).await;
        return Err(AppError::Ffmpeg(
            "export produced an empty 0-byte MP4 file".to_string(),
        ));
    }

    tokio::fs::rename(&tmp_output, output).await?;

    if !emitted_complete {
        on_progress(ExportProgress {
            percent: 100.0,
            out_time_sec: total_sec,
            total_sec,
        });
    }

    Ok(plan.fallback_warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn filter_complex_arg(args: &[String]) -> &str {
        args.iter()
            .skip_while(|a| *a != "-filter_complex")
            .nth(1)
            .expect("-filter_complex argument missing")
            .as_str()
    }

    fn system_ffmpeg_available() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[test]
    fn rough_cut_uses_lossless_copy_and_faststart() {
        let args = build_rough_cut_args(
            Path::new("in.mp4"),
            12.5,
            52.5,
            Path::new("clip_01.mp4"),
        );
        assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-avoid_negative_ts", "make_zero"]));
        assert!(args.windows(2).any(|w| w == ["-ss", "12.500"]));
        assert!(args.windows(2).any(|w| w == ["-to", "52.500"]));
        assert_eq!(args.last().map(String::as_str), Some("clip_01.mp4"));
    }

    #[test]
    fn rough_cut_args_map_video_and_all_audio_streams() {
        let args = build_rough_cut_args(Path::new("in.mp4"), 10.0, 45.0, Path::new("out.mp4"));
        let joined = args.join(" ");
        assert!(joined.contains("-map 0:v:0 -map 0:a?"));
        assert!(joined.contains("-c copy"));
        assert!(
            joined.contains("-map 0:v:0 -map 0:a? -c copy"),
            "expected stream maps immediately before -c copy: {joined}"
        );
    }

    #[test]
    fn escapes_drawtext_cjk_special_chars_and_windows_font_path() {
        let text = escape_drawtext_text(r"绝地求生: 100% '下饭'\台");
        assert_eq!(text, r"绝地求生\: 100%% \'下饭\'\\台");

        let multiline = escape_drawtext_text("第一行\r\n第二行\n第三行");
        assert_eq!(multiline, "第一行 第二行 第三行");

        let font = escape_filter_path(r"C:\Windows\Fonts\msyh.ttc");
        assert_eq!(font, r"C\:/Windows/Fonts/msyh.ttc");

        let quoted_font = escape_filter_path(r"C:\Users\O'Brien\Fonts\msyh.ttc");
        assert_eq!(quoted_font, r"C\:/Users/O\'Brien/Fonts/msyh.ttc");
    }

    #[test]
    fn builds_concat_with_anullsrc_for_audioless_segment_and_text_watermark() {
        let segs = vec![
            ExportSegment {
                clip_path: "a.mp4".into(),
                trim_start_sec: 1.0,
                trim_end_sec: 5.0,
                has_audio: true,
                audio_stream_count: 1,
            },
            ExportSegment {
                clip_path: "b.mp4".into(),
                trim_start_sec: 2.0,
                trim_end_sec: 6.0,
                has_audio: false,
                audio_stream_count: 0,
            },
        ];
        let wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: "PUBG: 100%".into(),
            ..Default::default()
        };
        let plan = build_export_args(
            &segs,
            &wm,
            Some(Path::new(r"C:\Windows\Fonts\msyh.ttc")),
            None,
            VideoEncoder::H264Nvenc,
            ExportAudioMode::All,
            Path::new("out.mp4"),
        )
        .unwrap();
        assert!(plan.fallback_warnings.is_empty());
        let args = &plan.args;
        let fc = filter_complex_arg(args);
        assert!(fc.contains("anullsrc=channel_layout=stereo:sample_rate=48000,atrim=duration=4.000,asetpts=PTS-STARTPTS[a1]"));
        assert!(fc.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[vcat][acat]"));
        assert!(fc.contains("drawtext="));
        assert!(fc.contains(r"fontfile='C\:/Windows/Fonts/msyh.ttc'"));
        assert!(fc.contains(r"text='PUBG\: 100%%'"));
        assert!(fc.contains("shadowcolor=black@0.6:shadowx=2:shadowy=2"));
        assert!(args.contains(&"h264_nvenc".to_string()));
        assert!(args.windows(2).any(|w| w == ["-progress", "pipe:1"]));
        assert!(args.contains(&"-nostats".to_string()));
        assert!(args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    }

    #[test]
    fn builds_image_watermark_with_scale2ref_and_opacity_overlay() {
        let segs = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: 0.0,
            trim_end_sec: 4.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        let wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Image,
            scale_percent: 15,
            opacity: 0.7,
            position: WatermarkPosition::TopRight,
            ..Default::default()
        };
        let plan = build_export_args(
            &segs,
            &wm,
            None,
            Some(Path::new("logo.png")),
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("out.mp4"),
        )
        .unwrap();
        assert!(plan.fallback_warnings.is_empty());
        let args = &plan.args;
        let fc = filter_complex_arg(args);
        assert!(fc.contains("scale2ref=w=iw*0.1500:h=ow/mdar[wm_s][vbase]"));
        assert!(fc.contains("colorchannelmixer=aa=0.70"));
        assert!(fc.contains("overlay=W-w-24:24[vout]"));
        assert!(args.contains(&"libx264".to_string()));
        assert!(args.windows(2).any(|w| w == ["-i", "logo.png"]));
    }

    #[test]
    fn expands_short_hex_colors_and_escapes_two_pass_apostrophes() {
        let segs = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: 0.0,
            trim_end_sec: 2.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        let wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: "Player's Highlight".to_string(),
            color: "#f5a".to_string(),
            ..Default::default()
        };
        let plan = build_export_args(
            &segs,
            &wm,
            Some(Path::new(r"C:\Users\O'Brien\Fonts\msyh.ttc")),
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("out.mp4"),
        )
        .unwrap();
        let fc = filter_complex_arg(&plan.args);
        assert!(fc.contains("fontcolor=#ff55aa@0.75"), "unexpected fc: {fc}");
        assert!(
            fc.contains(r"text='Player'\\\''s Highlight'"),
            "unexpected fc: {fc}"
        );
        assert!(
            fc.contains(r"fontfile='C\:/Users/O'\\\''Brien/Fonts/msyh.ttc'"),
            "unexpected fc: {fc}"
        );

        assert_eq!(normalize_drawtext_color("#FFF"), "#FFFFFF");
        assert_eq!(normalize_drawtext_color("#F5A623"), "#F5A623");
        assert_eq!(normalize_drawtext_color("bad:color"), "#FFFFFF");
    }

    #[test]
    fn parses_ffmpeg_progress_out_time_us_and_media_probe_stderr() {
        let p = parse_progress_line("out_time_us=15000000", 30.0).unwrap();
        assert!((p.percent - 50.0).abs() < 0.01);
        assert!((p.out_time_sec - 15.0).abs() < 0.01);
        assert!((p.total_sec - 30.0).abs() < 0.01);

        let clamped = parse_progress_line("out_time_us=45000000", 30.0).unwrap();
        assert!((clamped.percent - 100.0).abs() < 0.01);

        let end = parse_progress_line("progress=end", 30.0).unwrap();
        assert!((end.percent - 100.0).abs() < 0.01);

        assert!(parse_progress_line("out_time_us=N/A", 30.0).is_none());
        assert!(parse_progress_line("frame=120", 30.0).is_none());
        assert!(parse_progress_line("progress=continue", 30.0).is_none());

        let stderr_with_audio = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'clip_01.mp4':
  Duration: 00:01:23.45, start: 0.000000, bitrate: 8512 kb/s
  Stream #0:0[0x1](und): Video: h264 (High), yuv420p, 1920x1080, 60 fps
  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo, fltp, 192 kb/s
At least one output file must be specified
";
        let (dur, has_audio) = parse_probe_stderr(stderr_with_audio).unwrap();
        assert!((dur - 83.45).abs() < 0.001);
        assert!(has_audio);

        let stderr_no_audio = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'silent.mp4':
  Duration: 01:02:03.50, start: 0.000000, bitrate: 5000 kb/s
  Stream #0:0(und): Video: h264 (Main), yuv420p, 1280x720, 30 fps
";
        let (dur2, has_audio2) = parse_probe_stderr(stderr_no_audio).unwrap();
        assert!((dur2 - 3723.5).abs() < 0.001);
        assert!(!has_audio2);

        assert!(parse_probe_stderr("Duration: N/A, bitrate: N/A").is_err());
        assert!(parse_probe_stderr("No such file or directory").is_err());
    }

    #[test]
    fn parse_probe_stderr_info_counts_multiple_audio_streams() {
        let stderr = "  Duration: 00:05:12.50, start: 0.000000\n\
          Stream #0:0[0x1]: Video: h264\n\
          Stream #0:1[0x2]: Audio: aac, 48000 Hz, stereo\n\
          Stream #0:2[0x3]: Audio: aac, 48000 Hz, stereo\n\
          Stream #0:3[0x4]: Audio: aac, 48000 Hz, stereo\n";
        let info = parse_probe_stderr_info(stderr).unwrap();
        assert!((info.duration_sec - 312.5).abs() < 0.01);
        assert_eq!(info.audio_stream_count, 3);

        let stderr_zero = "  Duration: 00:00:10.00, start: 0.000000\n\
          Stream #0:0[0x1]: Video: h264\n";
        let info_zero = parse_probe_stderr_info(stderr_zero).unwrap();
        assert!((info_zero.duration_sec - 10.0).abs() < 0.01);
        assert_eq!(info_zero.audio_stream_count, 0);

        let mut saturating_stderr = String::from("  Duration: 00:00:05.00, start: 0.000000\n");
        for i in 1..=300 {
            saturating_stderr.push_str(&format!("  Stream #0:{i}: Audio: aac, 48000 Hz, stereo\n"));
        }
        let info_sat = parse_probe_stderr_info(&saturating_stderr).unwrap();
        assert_eq!(info_sat.audio_stream_count, u8::MAX);

        assert!(audio_track_labels_for_count(0).is_empty());
        assert_eq!(audio_track_labels_for_count(1), vec!["full_mix"]);
        assert_eq!(
            audio_track_labels_for_count(2),
            vec!["full_mix", "desktop_only"]
        );
        assert_eq!(
            audio_track_labels_for_count(3),
            vec!["full_mix", "desktop_only", "mic_only"]
        );
        assert_eq!(
            audio_track_labels_for_count(4),
            vec!["full_mix", "desktop_only", "mic_only", "game_only"]
        );
        assert_eq!(
            audio_track_labels_for_count(6),
            vec!["full_mix", "desktop_only", "mic_only", "game_only"]
        );
    }

    #[test]
    fn build_export_args_selects_track_for_exclude_mic_game_only_mute_and_legacy_fallback() {
        let seg_4 = ExportSegment {
            clip_path: PathBuf::from("c1.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 5.0,
            has_audio: true,
            audio_stream_count: 4,
        };
        let wm = WatermarkConfig::default();

        // All -> 0:a:0
        let p_all = build_export_args(
            std::slice::from_ref(&seg_4),
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4"),
        )
        .unwrap();
        assert!(p_all.args.join(" ").contains("[0:a:0]atrim="));
        assert!(p_all.fallback_warnings.is_empty());

        // ExcludeMic -> 0:a:1
        let p_ex = build_export_args(
            std::slice::from_ref(&seg_4),
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::ExcludeMic,
            Path::new("o.mp4"),
        )
        .unwrap();
        assert!(p_ex.args.join(" ").contains("[0:a:1]atrim="));
        assert!(p_ex.fallback_warnings.is_empty());

        // GameOnly -> 0:a:3
        let p_game = build_export_args(
            std::slice::from_ref(&seg_4),
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::GameOnly,
            Path::new("o.mp4"),
        )
        .unwrap();
        assert!(p_game.args.join(" ").contains("[0:a:3]atrim="));
        assert!(p_game.fallback_warnings.is_empty());

        // Mute -> concat v=1:a=0 + -an (no [acat], no -c:a / -b:a)
        let p_mute = build_export_args(
            std::slice::from_ref(&seg_4),
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::Mute,
            Path::new("o.mp4"),
        )
        .unwrap();
        let mute_joined = p_mute.args.join(" ");
        assert!(mute_joined.contains("concat=n=1:v=1:a=0[vcat]"));
        assert!(p_mute.args.contains(&"-an".to_string()));
        assert!(!mute_joined.contains("[acat]"));
        assert!(!p_mute.args.contains(&"-c:a".to_string()));
        assert!(!p_mute.args.contains(&"-b:a".to_string()));
        assert!(p_mute.fallback_warnings.is_empty());

        // Legacy 1-track clip with ExcludeMic -> falls back to 0:a:0 + warning (Review Focus #2)
        let legacy_seg = ExportSegment {
            clip_path: PathBuf::from("old.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 5.0,
            has_audio: true,
            audio_stream_count: 1,
        };
        let p_fb = build_export_args(
            std::slice::from_ref(&legacy_seg),
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::ExcludeMic,
            Path::new("o.mp4"),
        )
        .unwrap();
        assert!(p_fb.args.join(" ").contains("[0:a:0]atrim="));
        assert_eq!(p_fb.fallback_warnings.len(), 1);
        assert!(p_fb.fallback_warnings[0].contains("剔除麦克风"));

        // 3-track clip with GameOnly -> falls back to 0:a:0 + deduplicated warning
        let seg_3 = ExportSegment {
            clip_path: PathBuf::from("three_track.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 5.0,
            has_audio: true,
            audio_stream_count: 3,
        };
        let p_3_fb = build_export_args(
            &[seg_3.clone(), legacy_seg.clone()],
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::GameOnly,
            Path::new("o.mp4"),
        )
        .unwrap();
        let fc_3 = filter_complex_arg(&p_3_fb.args);
        assert!(fc_3.contains("[0:a:0]atrim="));
        assert!(fc_3.contains("[1:a:0]atrim="));
        assert_eq!(
            p_3_fb.fallback_warnings.len(),
            1,
            "multiple fallback segments must deduplicate into one warning"
        );
        assert!(p_3_fb.fallback_warnings[0].contains("纯游戏原声"));

        // Legacy struct with has_audio=true & audio_stream_count=0 -> treated as effective 1-track
        let legacy_zero_count = ExportSegment {
            clip_path: PathBuf::from("legacy_zero.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 4.0,
            has_audio: true,
            audio_stream_count: 0,
        };
        let p_zero_fb = build_export_args(
            &[legacy_zero_count],
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::ExcludeMic,
            Path::new("o.mp4"),
        )
        .unwrap();
        let fc_zero = filter_complex_arg(&p_zero_fb.args);
        assert!(fc_zero.contains("[0:a:0]atrim="));
        assert!(!fc_zero.contains("anullsrc"));
        assert_eq!(p_zero_fb.fallback_warnings.len(), 1);

        // Mixed 4-track + silent segment under ExcludeMic -> anullsrc for silent, no fallback warning
        let silent_seg = ExportSegment {
            clip_path: PathBuf::from("silent.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 3.0,
            has_audio: false,
            audio_stream_count: 0,
        };
        let p_mixed = build_export_args(
            &[seg_4.clone(), silent_seg.clone()],
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::ExcludeMic,
            Path::new("o.mp4"),
        )
        .unwrap();
        let fc_mixed = filter_complex_arg(&p_mixed.args);
        assert!(fc_mixed.contains("[0:a:1]atrim="));
        assert!(fc_mixed.contains("anullsrc=channel_layout=stereo:sample_rate=48000,atrim=duration=3.000,asetpts=PTS-STARTPTS[a1]"));
        assert!(p_mixed.fallback_warnings.is_empty());

        // Multi-segment Mute with text watermark omits all audio filters and maps [vout] + -an
        let wm_text = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: "PUBGAutoRec".to_string(),
            ..Default::default()
        };
        let p_mute_multi = build_export_args(
            &[seg_4, silent_seg],
            &wm_text,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::Mute,
            Path::new("o.mp4"),
        )
        .unwrap();
        let fc_mm = filter_complex_arg(&p_mute_multi.args);
        assert!(fc_mm.contains("[v0][v1]concat=n=2:v=1:a=0[vcat]"));
        assert!(!fc_mm.contains("atrim="));
        assert!(!fc_mm.contains("anullsrc"));
        assert!(p_mute_multi
            .args
            .windows(2)
            .any(|w| w == ["-map", "[vout]"]));
        assert!(!p_mute_multi
            .args
            .windows(2)
            .any(|w| w == ["-map", "[acat]"]));
        assert!(p_mute_multi.args.contains(&"-an".to_string()));
    }

    #[test]
    fn build_export_args_rejects_empty_segments_and_invalid_trim_ranges() {
        let wm = WatermarkConfig::default();
        assert!(build_export_args(
            &[],
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4")
        )
        .is_err());

        let equal = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: 5.0,
            trim_end_sec: 5.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        assert!(build_export_args(
            &equal,
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4")
        )
        .is_err());

        let inverted = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: 8.0,
            trim_end_sec: 4.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        assert!(build_export_args(
            &inverted,
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4")
        )
        .is_err());

        let negative = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: -1.0,
            trim_end_sec: 4.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        assert!(build_export_args(
            &negative,
            &wm,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4")
        )
        .is_err());
    }

    #[test]
    fn builds_all_four_corner_positions_for_text_and_image_watermarks() {
        let segs = vec![ExportSegment {
            clip_path: "a.mp4".into(),
            trim_start_sec: 0.0,
            trim_end_sec: 3.0,
            has_audio: true,
            audio_stream_count: 1,
        }];

        let text_cases = [
            (WatermarkPosition::TopLeft, "x=16:y=20"),
            (WatermarkPosition::TopRight, "x=w-tw-16:y=20"),
            (WatermarkPosition::BottomLeft, "x=16:y=h-th-20"),
            (WatermarkPosition::BottomRight, "x=w-tw-16:y=h-th-20"),
        ];
        for (pos, expected) in text_cases {
            let wm = WatermarkConfig {
                enabled: true,
                mode: WatermarkMode::Text,
                position: pos,
                margin_x: 16,
                margin_y: 20,
                ..Default::default()
            };
            let plan = build_export_args(
                &segs,
                &wm,
                None,
                None,
                VideoEncoder::Libx264,
                ExportAudioMode::All,
                Path::new("o.mp4"),
            )
            .unwrap();
            let fc = filter_complex_arg(&plan.args);
            assert!(fc.contains(expected), "missing {expected} in {fc}");
            assert!(plan.args.windows(2).any(|w| w == ["-map", "[vout]"]));
        }

        let img_cases = [
            (WatermarkPosition::TopLeft, "overlay=16:20[vout]"),
            (WatermarkPosition::TopRight, "overlay=W-w-16:20[vout]"),
            (WatermarkPosition::BottomLeft, "overlay=16:H-h-20[vout]"),
            (WatermarkPosition::BottomRight, "overlay=W-w-16:H-h-20[vout]"),
        ];
        for (pos, expected) in img_cases {
            let wm = WatermarkConfig {
                enabled: true,
                mode: WatermarkMode::Image,
                position: pos,
                margin_x: 16,
                margin_y: 20,
                ..Default::default()
            };
            let plan = build_export_args(
                &segs,
                &wm,
                None,
                Some(Path::new("logo.png")),
                VideoEncoder::Libx264,
                ExportAudioMode::All,
                Path::new("o.mp4"),
            )
            .unwrap();
            let fc = filter_complex_arg(&plan.args);
            assert!(fc.contains(expected), "missing {expected} in {fc}");
        }

        // Disabled watermark maps [vcat] directly without drawtext or overlay.
        let wm_off = WatermarkConfig::default();
        let plan_off = build_export_args(
            &segs,
            &wm_off,
            None,
            None,
            VideoEncoder::Libx264,
            ExportAudioMode::All,
            Path::new("o.mp4"),
        )
        .unwrap();
        let fc_off = filter_complex_arg(&plan_off.args);
        assert!(!fc_off.contains("drawtext="));
        assert!(!fc_off.contains("overlay="));
        assert!(plan_off.args.windows(2).any(|w| w == ["-map", "[vcat]"]));
    }

    #[test]
    fn resolve_ffmpeg_binary_prefers_portable_bin_and_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(resolve_ffmpeg_binary(tmp.path()), PathBuf::from("ffmpeg"));

        let bin_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let unix_bin = bin_dir.join("ffmpeg");
        std::fs::write(&unix_bin, b"stub").unwrap();
        assert_eq!(resolve_ffmpeg_binary(tmp.path()), unix_bin);

        let win_bin = bin_dir.join("ffmpeg.exe");
        std::fs::write(&win_bin, b"stub").unwrap();
        assert_eq!(resolve_ffmpeg_binary(tmp.path()), win_bin);
    }

    #[tokio::test]
    async fn run_export_respects_pre_cancelled_token() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("cancelled.mp4");
        let segs = vec![ExportSegment {
            clip_path: tmp.path().join("missing.mp4"),
            trim_start_sec: 0.0,
            trim_end_sec: 2.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        let cancel = CancellationToken::new();
        cancel.cancel();

        let res = run_export(
            Path::new("ffmpeg"),
            &segs,
            &WatermarkConfig::default(),
            None,
            ExportAudioMode::All,
            &out,
            cancel,
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(AppError::Cancelled)));
        assert!(!out.exists());
        assert!(!temp_mp4_path(&out).exists());
    }

    #[tokio::test]
    async fn smoke_real_ffmpeg_rough_cut_probe_and_concat_with_audioless_segment() {
        if !system_ffmpeg_available() {
            return;
        }

        let ffmpeg_bin = Path::new("ffmpeg");
        let tmp = tempfile::tempdir().unwrap();
        let clip_with_audio = tmp.path().join("with_audio.mp4");
        let clip_no_audio = tmp.path().join("no_audio.mp4");
        let logo_png = tmp.path().join("logo.png");

        // 1. Generate synthetic 3s MP4 WITH audio (keyint=30 = 1s).
        let s1 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=3",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                clip_with_audio.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s1.success());

        // 2. Generate synthetic 2s MP4 WITHOUT audio.
        let s2 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                clip_no_audio.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s2.success());

        // 3. Generate synthetic 64x64 RGBA PNG logo.
        let s3 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=orange:size=64x64:duration=1",
                "-frames:v",
                "1",
                logo_png.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s3.success());

        // 4. Verify probe_media_info accurately reports duration & audio stream presence.
        let (dur_a, has_a) = probe_media_info(ffmpeg_bin, &clip_with_audio).unwrap();
        assert!((dur_a - 3.0).abs() < 0.3, "unexpected duration {dur_a}");
        assert!(has_a);

        let (dur_b, has_b) = probe_media_info(ffmpeg_bin, &clip_no_audio).unwrap();
        assert!((dur_b - 2.0).abs() < 0.3, "unexpected duration {dur_b}");
        assert!(!has_b);

        // 5. Verify lossless rough cut produces non-empty playable MP4.
        let rough_cut_out = tmp.path().join("rough_01.mp4");
        run_rough_cut(ffmpeg_bin, &clip_with_audio, 1.0, 2.5, &rough_cut_out)
            .await
            .unwrap();
        assert!(rough_cut_out.is_file());
        assert!(std::fs::metadata(&rough_cut_out).unwrap().len() > 0);
        assert!(!temp_mp4_path(&rough_cut_out).exists());
        let (rc_dur, rc_audio) = probe_media_info(ffmpeg_bin, &rough_cut_out).unwrap();
        assert!(rc_dur > 0.8 && rc_dur < 2.6, "unexpected rough cut duration {rc_dur}");
        assert!(rc_audio);

        // 6. Verify concat export mixing audio + audio-less segment with CJK text watermark containing quotes/colons/percent/backslash.
        let segments = vec![
            ExportSegment {
                clip_path: clip_with_audio.clone(),
                trim_start_sec: 0.5,
                trim_end_sec: 2.0,
                has_audio: true,
                audio_stream_count: 1,
            },
            ExportSegment {
                clip_path: clip_no_audio.clone(),
                trim_start_sec: 0.0,
                trim_end_sec: 1.5,
                has_audio: false,
                audio_stream_count: 0,
            },
        ];

        let text_wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: r"绝地求生: 100% '下饭'\台".to_string(),
            position: WatermarkPosition::BottomRight,
            ..Default::default()
        };

        let text_out = tmp.path().join("export_text.mp4");
        let events: Arc<Mutex<Vec<ExportProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let text_warnings = run_export(
            ffmpeg_bin,
            &segments,
            &text_wm,
            None,
            ExportAudioMode::All,
            &text_out,
            CancellationToken::new(),
            move |p| {
                events_cb.lock().unwrap().push(p);
            },
        )
        .await
        .unwrap();
        assert!(text_warnings.is_empty());

        assert!(text_out.is_file());
        assert!(!temp_mp4_path(&text_out).exists());
        let (out_dur, out_has_audio) = probe_media_info(ffmpeg_bin, &text_out).unwrap();
        assert!((out_dur - 3.0).abs() < 0.35, "expected ~3.0s export, got {out_dur}");
        assert!(out_has_audio);
        {
            let recorded = events.lock().unwrap();
            assert!(!recorded.is_empty(), "expected at least one progress event");
            assert!((recorded.last().unwrap().percent - 100.0).abs() < 0.01);
        }

        // 7. Verify image watermark export with scale2ref + opacity overlay.
        let img_wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Image,
            scale_percent: 15,
            opacity: 0.7,
            position: WatermarkPosition::TopRight,
            ..Default::default()
        };

        let img_out = tmp.path().join("export_image.mp4");
        let img_warnings = run_export(
            ffmpeg_bin,
            &segments,
            &img_wm,
            Some(&logo_png),
            ExportAudioMode::All,
            &img_out,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(img_warnings.is_empty());

        assert!(img_out.is_file());
        assert!(!temp_mp4_path(&img_out).exists());
        let (img_dur, img_has_audio) = probe_media_info(ffmpeg_bin, &img_out).unwrap();
        assert!((img_dur - 3.0).abs() < 0.35, "expected ~3.0s image export, got {img_dur}");
        assert!(img_has_audio);

        // 8. Verify odd-apostrophe watermark text, 3-digit #FFF hex expansion, and apostrophe in fontfile path.
        let apostrophe_font = detect_default_cjk_font().map(|sys_font| {
            let dir = tmp.path().join("O'Brien");
            std::fs::create_dir_all(&dir).unwrap();
            let ext = sys_font
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("ttf");
            let dest = dir.join(format!("font.{ext}"));
            std::fs::copy(&sys_font, &dest).unwrap();
            dest.to_string_lossy().into_owned()
        });
        let odd_apos_wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: "Player's Highlight".to_string(),
            color: "#FFF".to_string(),
            font_path: apostrophe_font,
            position: WatermarkPosition::TopLeft,
            ..Default::default()
        };
        let apos_out = tmp.path().join("export_apostrophe.mp4");
        let apos_warnings = run_export(
            ffmpeg_bin,
            &segments[..1],
            &odd_apos_wm,
            None,
            ExportAudioMode::All,
            &apos_out,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(apos_warnings.is_empty());
        assert!(apos_out.is_file());
        assert!(!temp_mp4_path(&apos_out).exists());
        let (apos_dur, apos_has_audio) = probe_media_info(ffmpeg_bin, &apos_out).unwrap();
        assert!((apos_dur - 1.5).abs() < 0.35, "expected ~1.5s apostrophe export, got {apos_dur}");
        assert!(apos_has_audio);
    }

    #[tokio::test]
    async fn smoke_real_ffmpeg_multi_track_rough_cut_and_export_modes() {
        if !system_ffmpeg_available() {
            return;
        }

        let ffmpeg_bin = Path::new("ffmpeg");
        let tmp = tempfile::tempdir().unwrap();
        let four_track_src = tmp.path().join("four_track.mp4");
        let three_track_src = tmp.path().join("three_track.mp4");
        let single_track_src = tmp.path().join("legacy_single.mp4");
        let silent_src = tmp.path().join("silent.mp4");

        // 1. Synthesize 3s 4-track MP4 (video + 4 stereo AAC audio tracks).
        let s4 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=220:sample_rate=48000:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:sample_rate=48000:duration=3",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:sample_rate=48000:duration=3",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "2:a:0",
                "-map",
                "3:a:0",
                "-map",
                "4:a:0",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-shortest",
                four_track_src.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s4.success());

        // 2. Synthesize 2s 3-track MP4 (default OBS RecTracks=7 without Track 4).
        let s3 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=220:sample_rate=48000:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:sample_rate=48000:duration=2",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "2:a:0",
                "-map",
                "3:a:0",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-shortest",
                three_track_src.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s3.success());

        // 3. Synthesize 2s legacy 1-track MP4 and 2s silent MP4.
        let s1 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-shortest",
                single_track_src.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s1.success());

        let s0 = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                silent_src.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s0.success());

        // 4. Verify probe_media_streams counts exact audio tracks.
        let info4 = probe_media_streams(ffmpeg_bin, &four_track_src).unwrap();
        assert_eq!(info4.audio_stream_count, 4);
        assert_eq!(
            audio_track_labels_for_count(info4.audio_stream_count),
            vec!["full_mix", "desktop_only", "mic_only", "game_only"]
        );
        assert_eq!(
            probe_media_streams(ffmpeg_bin, &three_track_src)
                .unwrap()
                .audio_stream_count,
            3
        );
        assert_eq!(
            probe_media_streams(ffmpeg_bin, &single_track_src)
                .unwrap()
                .audio_stream_count,
            1
        );
        assert_eq!(
            probe_media_streams(ffmpeg_bin, &silent_src)
                .unwrap()
                .audio_stream_count,
            0
        );

        // 5. Verify lossless rough-cut preserves ALL 4 audio streams AND works on 0-audio clip.
        let rough_4 = tmp.path().join("rough_4track.mp4");
        run_rough_cut(ffmpeg_bin, &four_track_src, 0.5, 2.5, &rough_4)
            .await
            .unwrap();
        let rough_4_info = probe_media_streams(ffmpeg_bin, &rough_4).unwrap();
        assert_eq!(
            rough_4_info.audio_stream_count, 4,
            "rough-cut must preserve all 4 audio tracks via -map 0:v:0 -map 0:a?"
        );
        assert!(rough_4_info.duration_sec > 1.2 && rough_4_info.duration_sec < 2.8);

        let rough_0 = tmp.path().join("rough_silent.mp4");
        run_rough_cut(ffmpeg_bin, &silent_src, 0.0, 1.5, &rough_0)
            .await
            .unwrap();
        assert_eq!(
            probe_media_streams(ffmpeg_bin, &rough_0)
                .unwrap()
                .audio_stream_count,
            0
        );

        let seg_rough_4 = ExportSegment {
            clip_path: rough_4.clone(),
            trim_start_sec: 0.0,
            trim_end_sec: 1.2,
            has_audio: true,
            audio_stream_count: rough_4_info.audio_stream_count,
        };
        let wm = WatermarkConfig::default();

        // 6. Export ExcludeMic (Track 2 / 0:a:1) from 4-track rough cut.
        let out_exclude_mic = tmp.path().join("export_exclude_mic.mp4");
        let w_ex = run_export(
            ffmpeg_bin,
            std::slice::from_ref(&seg_rough_4),
            &wm,
            None,
            ExportAudioMode::ExcludeMic,
            &out_exclude_mic,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(w_ex.is_empty());
        let ex_info = probe_media_streams(ffmpeg_bin, &out_exclude_mic).unwrap();
        assert_eq!(ex_info.audio_stream_count, 1);
        assert!((ex_info.duration_sec - 1.2).abs() < 0.35);

        // 7. Export GameOnly (Track 4 / 0:a:3) from 4-track rough cut.
        let out_game_only = tmp.path().join("export_game_only.mp4");
        let w_game = run_export(
            ffmpeg_bin,
            std::slice::from_ref(&seg_rough_4),
            &wm,
            None,
            ExportAudioMode::GameOnly,
            &out_game_only,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(w_game.is_empty());
        let game_info = probe_media_streams(ffmpeg_bin, &out_game_only).unwrap();
        assert_eq!(game_info.audio_stream_count, 1);
        assert!((game_info.duration_sec - 1.2).abs() < 0.35);

        // 8. Export Mute (multi-segment concat + text watermark) produces 0 audio streams.
        let mute_wm = WatermarkConfig {
            enabled: true,
            mode: WatermarkMode::Text,
            text: "PUBGAutoRec Mute".to_string(),
            ..Default::default()
        };
        let out_mute = tmp.path().join("export_mute.mp4");
        let w_mute = run_export(
            ffmpeg_bin,
            &[
                seg_rough_4,
                ExportSegment {
                    clip_path: single_track_src.clone(),
                    trim_start_sec: 0.0,
                    trim_end_sec: 1.0,
                    has_audio: true,
                    audio_stream_count: 1,
                },
            ],
            &mute_wm,
            None,
            ExportAudioMode::Mute,
            &out_mute,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(w_mute.is_empty());
        let mute_info = probe_media_streams(ffmpeg_bin, &out_mute).unwrap();
        assert_eq!(mute_info.audio_stream_count, 0);
        assert!((mute_info.duration_sec - 2.2).abs() < 0.35);

        // 9. Review Focus #2: Legacy 1-track clip with ExcludeMic falls back to Track 1 cleanly.
        let out_legacy_fb = tmp.path().join("export_legacy_fallback.mp4");
        let w_legacy = run_export(
            ffmpeg_bin,
            &[ExportSegment {
                clip_path: single_track_src,
                trim_start_sec: 0.0,
                trim_end_sec: 1.2,
                has_audio: true,
                audio_stream_count: 1,
            }],
            &wm,
            None,
            ExportAudioMode::ExcludeMic,
            &out_legacy_fb,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(w_legacy.len(), 1);
        let legacy_info = probe_media_streams(ffmpeg_bin, &out_legacy_fb).unwrap();
        assert_eq!(legacy_info.audio_stream_count, 1);

        // 10. 3-track clip with GameOnly falls back to Track 1 cleanly with 1 warning.
        let out_3track_fb = tmp.path().join("export_3track_game_fallback.mp4");
        let w_3track = run_export(
            ffmpeg_bin,
            &[ExportSegment {
                clip_path: three_track_src,
                trim_start_sec: 0.0,
                trim_end_sec: 1.2,
                has_audio: true,
                audio_stream_count: 3,
            }],
            &wm,
            None,
            ExportAudioMode::GameOnly,
            &out_3track_fb,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(w_3track.len(), 1);
        let fb3_info = probe_media_streams(ffmpeg_bin, &out_3track_fb).unwrap();
        assert_eq!(fb3_info.audio_stream_count, 1);
    }

    #[tokio::test]
    async fn smoke_real_ffmpeg_export_cancellation_cleans_up_temp_file() {
        if !system_ffmpeg_available() {
            return;
        }

        let ffmpeg_bin = Path::new("ffmpeg");
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("long.mp4");

        // Create a 10s synthetic video to give cancellation plenty of time to fire mid-encode.
        let s = std::process::Command::new(ffmpeg_bin)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=30:duration=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=10",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                src.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(s.success());

        let segments = vec![ExportSegment {
            clip_path: src,
            trim_start_sec: 0.0,
            trim_end_sec: 10.0,
            has_audio: true,
            audio_stream_count: 1,
        }];
        let out = tmp.path().join("cancelled_export.mp4");
        let cancel = CancellationToken::new();
        let cancel_on_first = cancel.clone();

        let res = run_export(
            ffmpeg_bin,
            &segments,
            &WatermarkConfig::default(),
            None,
            ExportAudioMode::All,
            &out,
            cancel,
            move |_p| {
                cancel_on_first.cancel();
            },
        )
        .await;

        assert!(matches!(res, Err(AppError::Cancelled)));
        assert!(!out.exists());
        assert!(!temp_mp4_path(&out).exists());
    }
}
