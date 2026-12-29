use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::AppError;
pub use crate::{APP_DISPLAY_VERSION, APP_SEMVER};

pub const CONFIG_FILE_NAME: &str = "config.json";
pub const DEFAULT_CACHE_DIR: &str = "./cache";
pub const DEFAULT_CLIPS_DIR: &str = "./clips";
pub const DEFAULT_EXPORT_DIR: &str = "./exports";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventWindow {
    pub enabled: bool,
    pub pre_sec: u32,
    pub post_sec: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventWindowsConfig {
    pub knockout: EventWindow,
    pub kill: EventWindow,
    pub knocked: EventWindow,
    pub death: EventWindow,
    pub manual: EventWindow,
}

impl Default for EventWindowsConfig {
    fn default() -> Self {
        Self {
            knockout: EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10,
            },
            kill: EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10,
            },
            knocked: EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10,
            },
            death: EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10,
            },
            manual: EventWindow {
                enabled: true,
                pre_sec: 25,
                post_sec: 5,
            },
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkMode {
    #[default]
    Text,
    Image,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatermarkConfig {
    pub enabled: bool,
    pub mode: WatermarkMode,
    pub text: String,
    pub font_size: u32,
    pub color: String,
    pub font_path: Option<String>,
    pub image_path: Option<String>,
    pub scale_percent: u32,
    pub position: WatermarkPosition,
    pub margin_x: u32,
    pub margin_y: u32,
    pub opacity: f32,
}

impl Default for WatermarkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: WatermarkMode::Text,
            text: "PUBGAutoRec".to_string(),
            font_size: 28,
            color: "#FFFFFF".to_string(),
            font_path: None,
            image_path: None,
            scale_percent: 12,
            position: WatermarkPosition::BottomRight,
            margin_x: 24,
            margin_y: 24,
            opacity: 0.75,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    #[default]
    Game,
    GameFullscreen,
    WindowWgc,
    Display,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportAudioMode {
    #[default]
    All,
    ExcludeMic,
    GameOnly,
    Mute,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSource {
    #[default]
    Github,
    Mirror,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorPreset {
    #[default]
    GhProxy,
    #[serde(rename = "ghfast", alias = "gh_fast")]
    GhFast,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdaterConfig {
    pub auto_check_on_startup: bool,
    pub include_prerelease: bool,
    pub source: UpdateSource,
    pub mirror_preset: MirrorPreset,
    pub custom_mirror_url: String,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            auto_check_on_startup: true,
            include_prerelease: true,
            source: UpdateSource::Github,
            mirror_preset: MirrorPreset::GhProxy,
            custom_mirror_url: String::new(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordResolution {
    #[default]
    #[serde(rename = "native_cap_1080p", alias = "native_cap1080p")]
    NativeCap1080p,
    Native,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsConfig {
    pub ephemeral_auth_on_exit: bool,
    pub last_plugin_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub cache_dir: String,
    pub clips_dir: String,
    pub export_dir: String,
    pub pubg_demos_dir: Option<String>,
    pub player_nickname_override: Option<String>,
    pub obs_ws_port: u16,
    pub obs_ws_password: String,
    pub capture_mode: CaptureMode,
    pub record_resolution: RecordResolution,
    pub record_fps: u32,
    pub max_cache_segment_min: u32,
    pub auto_record_on_pubg: bool,
    pub record_mic: bool,
    pub close_to_tray: bool,
    pub auto_enable_pubg_replay: bool,
    pub desktop_audio_device_id: String,
    pub mic_audio_device_id: String,
    pub capture_pubg_audio_track: bool,
    pub default_export_audio_mode: ExportAudioMode,
    pub delete_cache_after_rough_cut: bool,
    pub delete_zero_event_cache: bool,
    pub manual_hotkey: String,
    pub merge_gap_sec: u32,
    pub default_export_pre_sec: u32,
    pub default_export_post_sec: u32,
    pub event_windows: EventWindowsConfig,
    pub watermark: WatermarkConfig,
    #[serde(default)]
    pub plugins: PluginsConfig,
    #[serde(default)]
    pub updater: UpdaterConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            cache_dir: DEFAULT_CACHE_DIR.to_string(),
            clips_dir: DEFAULT_CLIPS_DIR.to_string(),
            export_dir: DEFAULT_EXPORT_DIR.to_string(),
            pubg_demos_dir: None,
            player_nickname_override: None,
            obs_ws_port: 44551,
            obs_ws_password: String::new(),
            capture_mode: CaptureMode::Game,
            record_resolution: RecordResolution::NativeCap1080p,
            record_fps: 60,
            max_cache_segment_min: 45,
            auto_record_on_pubg: true,
            record_mic: true,
            close_to_tray: true,
            auto_enable_pubg_replay: true,
            desktop_audio_device_id: "default".to_string(),
            mic_audio_device_id: "default".to_string(),
            capture_pubg_audio_track: false,
            default_export_audio_mode: ExportAudioMode::All,
            delete_cache_after_rough_cut: true,
            delete_zero_event_cache: true,
            manual_hotkey: "F8".to_string(),
            merge_gap_sec: 25,
            default_export_pre_sec: 15,
            default_export_post_sec: 5,
            event_windows: EventWindowsConfig::default(),
            watermark: WatermarkConfig::default(),
            plugins: PluginsConfig::default(),
            updater: UpdaterConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPaths {
    pub app_root: PathBuf,
    pub cache_dir: PathBuf,
    pub clips_dir: PathBuf,
    pub export_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub demos_dir: Option<PathBuf>,
    pub watermark_image: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub paths: ResolvedPaths,
    pub warnings: Vec<String>,
}

/// Loads `config.json` from `app_root`, creating a default portable config when missing.
/// Resolves all configured paths with netcafe-safe fallbacks and collects user-facing warnings.
pub fn load_or_init_config(app_root: &Path) -> Result<LoadedConfig, AppError> {
    fs::create_dir_all(app_root)?;
    let config_path = app_root.join(CONFIG_FILE_NAME);

    let (mut config, created) = if config_path.exists() {
        let raw = fs::read_to_string(&config_path)?;
        let parsed: AppConfig = serde_json::from_str(&raw)?;
        (parsed, false)
    } else {
        (AppConfig::default(), true)
    };

    let (paths, warnings) = resolve_paths(app_root, &mut config)?;

    if created {
        save_config(app_root, &config)?;
    }

    Ok(LoadedConfig {
        config,
        paths,
        warnings,
    })
}

/// Atomically persists `config.json` inside `app_root` using a temporary file and rename.
pub fn save_config(app_root: &Path, config: &AppConfig) -> Result<(), AppError> {
    fs::create_dir_all(app_root)?;
    let target = app_root.join(CONFIG_FILE_NAME);
    let tmp = app_root.join(format!("{CONFIG_FILE_NAME}.tmp"));
    let serialized = serde_json::to_string_pretty(config)?;
    fs::write(&tmp, serialized)?;
    fs::rename(&tmp, &target)?;
    Ok(())
}

/// Resolves relative and custom paths against `app_root`, creating portable directories as needed.
/// If a custom directory's drive/parent does not exist or cannot be created, resets it to its
/// default portable relative path and records a descriptive warning.
/// If an enabled image watermark file is missing, disables/clears the image watermark with a warning.
pub fn resolve_paths(
    app_root: &Path,
    config: &mut AppConfig,
) -> Result<(ResolvedPaths, Vec<String>), AppError> {
    fs::create_dir_all(app_root)?;
    let mut warnings = Vec::new();

    let cache_dir = resolve_dir_with_fallback(
        app_root,
        "缓存目录",
        &mut config.cache_dir,
        DEFAULT_CACHE_DIR,
        &mut warnings,
    )?;
    let clips_dir = resolve_dir_with_fallback(
        app_root,
        "素材目录",
        &mut config.clips_dir,
        DEFAULT_CLIPS_DIR,
        &mut warnings,
    )?;
    let export_dir = resolve_dir_with_fallback(
        app_root,
        "导出目录",
        &mut config.export_dir,
        DEFAULT_EXPORT_DIR,
        &mut warnings,
    )?;

    let plugins_dir = app_root.join("plugins");
    let demos_dir = resolve_demos_dir(app_root, &mut config.pubg_demos_dir, &mut warnings);
    let watermark_image = resolve_watermark_paths(app_root, &mut config.watermark, &mut warnings);

    Ok((
        ResolvedPaths {
            app_root: app_root.to_path_buf(),
            cache_dir,
            clips_dir,
            export_dir,
            plugins_dir,
            demos_dir,
            watermark_image,
        },
        warnings,
    ))
}

/// Validates and copies a watermark image (`.png`, `.webp`, `.jpg`, `.jpeg`, case-insensitive)
/// into `<app_root>/assets/watermark.<ext>` and returns the portable relative path
/// `./assets/watermark.<ext>`.
pub fn copy_watermark_image(app_root: &Path, src: &Path) -> Result<String, AppError> {
    if !src.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Watermark image file does not exist: {}",
            src.display()
        )));
    }

    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .ok_or_else(|| {
            AppError::InvalidInput(
                "Watermark image must have an allowed extension (png, webp, jpg, jpeg)".to_string(),
            )
        })?;

    if !matches!(ext.as_str(), "png" | "webp" | "jpg" | "jpeg") {
        return Err(AppError::InvalidInput(format!(
            "Unsupported watermark image extension '.{ext}'; allowed: png, webp, jpg, jpeg"
        )));
    }

    let assets_dir = app_root.join("assets");
    fs::create_dir_all(&assets_dir)?;
    let dest = assets_dir.join(format!("watermark.{ext}"));

    let is_same_file = match (fs::canonicalize(src), fs::canonicalize(&dest)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !is_same_file {
        fs::copy(src, &dest)?;
    }

    Ok(format!("./assets/watermark.{ext}"))
}

fn is_windows_drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/'
}

fn join_relative(app_root: &Path, rel: &str) -> PathBuf {
    let normalized = rel.replace('\\', "/");
    let mut out = app_root.to_path_buf();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => out.push(seg),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// Resolves a configured path string against `app_root`.
/// Returns `(resolved_path, is_custom_absolute, is_foreign_windows_drive)`.
fn resolve_configured_path(app_root: &Path, raw: &str) -> (PathBuf, bool, bool) {
    let trimmed = raw.trim();
    if is_windows_drive_path(trimmed) {
        let foreign_drive = !cfg!(windows);
        return (PathBuf::from(trimmed), true, foreign_drive);
    }

    let path = Path::new(trimmed);
    if path.is_absolute() || path.has_root() {
        (path.to_path_buf(), true, false)
    } else {
        (join_relative(app_root, trimmed), false, false)
    }
}

fn resolve_dir_with_fallback(
    app_root: &Path,
    label: &str,
    field: &mut String,
    default_rel: &str,
    warnings: &mut Vec<String>,
) -> Result<PathBuf, AppError> {
    let trimmed = field.trim().to_string();
    if trimmed.is_empty() {
        warnings.push(format!(
            "{label}配置为空，已自动回退到便携默认目录 {default_rel}"
        ));
        *field = default_rel.to_string();
        let fallback = join_relative(app_root, default_rel);
        fs::create_dir_all(&fallback)?;
        return Ok(fallback);
    }

    let (candidate, is_abs, is_foreign_drive) = resolve_configured_path(app_root, &trimmed);

    let usable = if is_foreign_drive {
        false
    } else if is_abs {
        if candidate.is_dir() {
            true
        } else {
            // Only create an absolute custom directory if its immediate parent exists,
            // preventing silent recreation of nonexistent netcafe drives or old PC paths.
            candidate.parent().is_some_and(|p| p.is_dir())
                && fs::create_dir_all(&candidate).is_ok()
                && candidate.is_dir()
        }
    } else {
        fs::create_dir_all(&candidate).is_ok() && candidate.is_dir()
    };

    if usable {
        return Ok(candidate);
    }

    warnings.push(format!(
        "{label} \"{trimmed}\" 不存在或不可用（可能已更换网吧机器或盘符），已自动回退到便携默认目录 {default_rel}"
    ));
    *field = default_rel.to_string();
    let fallback = join_relative(app_root, default_rel);
    fs::create_dir_all(&fallback)?;
    Ok(fallback)
}

fn default_pubg_demos_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|local| {
            PathBuf::from(local)
                .join("TslGame")
                .join("Saved")
                .join("Demos")
        })
}

fn resolve_demos_dir(
    app_root: &Path,
    configured: &mut Option<String>,
    warnings: &mut Vec<String>,
) -> Option<PathBuf> {
    let raw = match configured.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => return default_pubg_demos_dir(),
    };

    let (candidate, is_abs, is_foreign_drive) = resolve_configured_path(app_root, &raw);
    if !is_foreign_drive
        && (!is_abs || candidate.is_dir() || candidate.parent().is_some_and(|p| p.is_dir()))
    {
        return Some(candidate);
    }

    warnings.push(format!(
        "自定义 PUBG 回放目录 \"{raw}\" 不存在或不可用，已自动回退到系统默认路径"
    ));
    *configured = None;
    default_pubg_demos_dir()
}

fn resolve_watermark_paths(
    app_root: &Path,
    watermark: &mut WatermarkConfig,
    warnings: &mut Vec<String>,
) -> Option<PathBuf> {
    if watermark.enabled && watermark.mode == WatermarkMode::Text {
        if let Some(font_raw) = watermark
            .font_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        {
            let (font_candidate, _, is_foreign_drive) = resolve_configured_path(app_root, &font_raw);
            if is_foreign_drive || !font_candidate.is_file() {
                warnings.push(format!(
                    "自定义水印字体 \"{font_raw}\" 不存在，已自动回退到系统默认中文字体"
                ));
                watermark.font_path = None;
            }
        }
    }

    let raw_image = watermark
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if watermark.enabled && watermark.mode == WatermarkMode::Image {
        match raw_image {
            Some(raw) => {
                let (candidate, _, is_foreign_drive) = resolve_configured_path(app_root, &raw);
                if !is_foreign_drive && candidate.is_file() {
                    Some(candidate)
                } else {
                    watermark.enabled = false;
                    watermark.image_path = None;
                    warnings.push(format!(
                        "自定义水印图片 \"{raw}\" 不存在（可能已更换网吧机器或盘符），已自动关闭图片水印"
                    ));
                    None
                }
            }
            None => {
                watermark.enabled = false;
                warnings.push("已开启图片水印但未设置水印图片路径，已自动关闭图片水印".to_string());
                None
            }
        }
    } else if let Some(raw) = raw_image {
        let (candidate, _, is_foreign_drive) = resolve_configured_path(app_root, &raw);
        if !is_foreign_drive && candidate.is_file() {
            Some(candidate)
        } else {
            None
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_creates_default_portable_config_and_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let loaded = load_or_init_config(tmp.path()).unwrap();
        assert_eq!(loaded.config.schema_version, 1);
        assert_eq!(loaded.config.obs_ws_port, 44551);
        assert_eq!(loaded.config.merge_gap_sec, 25);
        assert_eq!(loaded.config.max_cache_segment_min, 45);
        assert_eq!(
            loaded.config.event_windows.knockout,
            EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10
            }
        );
        assert_eq!(
            loaded.config.event_windows.manual,
            EventWindow {
                enabled: true,
                pre_sec: 25,
                post_sec: 5
            }
        );
        assert!(!loaded.config.watermark.enabled);
        assert_eq!(loaded.config.watermark.mode, WatermarkMode::Text);
        assert_eq!(loaded.config.watermark.position, WatermarkPosition::BottomRight);
        assert_eq!(loaded.config.capture_mode, CaptureMode::Game);
        assert_eq!(
            loaded.config.record_resolution,
            RecordResolution::NativeCap1080p
        );
        assert_eq!(APP_DISPLAY_VERSION, "alpha0.4");
        assert_eq!(APP_SEMVER, "0.4.0-alpha.4");
        assert!(tmp.path().join("config.json").exists());
        assert!(loaded.paths.cache_dir.ends_with("cache") && loaded.paths.cache_dir.is_dir());
        assert!(loaded.paths.clips_dir.ends_with("clips") && loaded.paths.clips_dir.is_dir());
        assert!(loaded.paths.export_dir.ends_with("exports") && loaded.paths.export_dir.is_dir());
        assert_eq!(loaded.paths.plugins_dir, tmp.path().join("plugins"));
        assert!(!loaded.paths.plugins_dir.exists());
        assert_eq!(loaded.config.plugins, PluginsConfig::default());
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn alpha01_config_without_plugins_field_deserializes_with_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        // Write minimal alpha0.1 config.json omitting "plugins"
        std::fs::write(
            tmp.path().join("config.json"),
            r#"{"schema_version":1,"obs_ws_port":44551}"#,
        )
        .unwrap();
        let loaded = load_or_init_config(tmp.path()).unwrap();
        assert!(!loaded.config.plugins.ephemeral_auth_on_exit);
        assert_eq!(loaded.config.plugins.last_plugin_id, None);
        assert_eq!(loaded.paths.plugins_dir, tmp.path().join("plugins"));
        assert!(!loaded.paths.plugins_dir.exists());

        // Verify saving & reloading plugins config roundtrips cleanly
        let mut updated = loaded.config;
        updated.plugins.ephemeral_auth_on_exit = true;
        updated.plugins.last_plugin_id = Some("pan115".to_string());
        save_config(tmp.path(), &updated).unwrap();

        let reloaded = load_or_init_config(tmp.path()).unwrap();
        assert!(reloaded.config.plugins.ephemeral_auth_on_exit);
        assert_eq!(
            reloaded.config.plugins.last_plugin_id.as_deref(),
            Some("pan115")
        );
    }

    #[test]
    fn missing_custom_dir_and_watermark_image_fall_back_with_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        // Simulate a non-existent root / unmounted netcafe drive path that cannot be created
        let cfg = AppConfig {
            clips_dir: "/nonexistent_root_drive_z_pubgautorec/clips".into(),
            watermark: WatermarkConfig {
                enabled: true,
                mode: WatermarkMode::Image,
                image_path: Some("/nonexistent_root_drive_z_pubgautorec/logo.png".into()),
                ..WatermarkConfig::default()
            },
            ..AppConfig::default()
        };
        save_config(tmp.path(), &cfg).unwrap();

        let loaded = load_or_init_config(tmp.path()).unwrap();
        assert_eq!(loaded.paths.clips_dir, tmp.path().join("clips"));
        assert!(loaded.paths.clips_dir.is_dir());
        assert_eq!(loaded.config.clips_dir, "./clips");
        assert_eq!(loaded.paths.watermark_image, None);
        assert_eq!(loaded.config.watermark.image_path, None);
        assert!(!loaded.config.watermark.enabled);
        assert!(loaded.warnings.len() >= 2);
    }

    #[test]
    fn save_and_reload_roundtrips_watermark_and_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.watermark.enabled = true;
        cfg.watermark.text = "下饭时刻".into();
        cfg.watermark.opacity = 0.6;
        cfg.event_windows.death.pre_sec = 45;
        save_config(tmp.path(), &cfg).unwrap();

        // Verify no leftover atomic temp file remains
        assert!(!tmp.path().join("config.json.tmp").exists());

        let reloaded = load_or_init_config(tmp.path()).unwrap();
        assert_eq!(reloaded.config.watermark.text, "下饭时刻");
        assert!((reloaded.config.watermark.opacity - 0.6).abs() < f32::EPSILON);
        assert_eq!(reloaded.config.event_windows.death.pre_sec, 45);
    }

    #[test]
    fn copy_watermark_image_copies_allowed_format_and_rejects_invalid_ext() {
        let tmp = tempfile::tempdir().unwrap();
        let src_png = tmp.path().join("src.png");
        fs::write(&src_png, b"fake-png").unwrap();
        let rel = copy_watermark_image(tmp.path(), &src_png).unwrap();
        assert_eq!(rel, "./assets/watermark.png");
        assert!(tmp.path().join("assets/watermark.png").exists());

        // Case-insensitive extension support (.WEBP, .JPEG)
        let src_webp = tmp.path().join("LOGO.WEBP");
        fs::write(&src_webp, b"fake-webp").unwrap();
        let rel_webp = copy_watermark_image(tmp.path(), &src_webp).unwrap();
        assert_eq!(rel_webp, "./assets/watermark.webp");
        assert!(tmp.path().join("assets/watermark.webp").exists());

        let src_jpeg = tmp.path().join("brand.JpEg");
        fs::write(&src_jpeg, b"fake-jpeg").unwrap();
        let rel_jpeg = copy_watermark_image(tmp.path(), &src_jpeg).unwrap();
        assert_eq!(rel_jpeg, "./assets/watermark.jpeg");
        assert!(tmp.path().join("assets/watermark.jpeg").exists());

        let bad = tmp.path().join("bad.exe");
        fs::write(&bad, b"nope").unwrap();
        assert!(copy_watermark_image(tmp.path(), &bad).is_err());

        // Missing source file rejected
        assert!(copy_watermark_image(tmp.path(), &tmp.path().join("missing.png")).is_err());
    }

    #[test]
    fn partial_json_deserializes_with_spec_defaults_and_exact_enum_strings() {
        let tmp = tempfile::tempdir().unwrap();
        let partial_json = r#"{
            "obs_ws_port": 44552,
            "capture_mode": "display",
            "record_resolution": "native_cap_1080p",
            "event_windows": {
                "kill": { "enabled": false, "pre_sec": 20, "post_sec": 8 }
            },
            "watermark": {
                "enabled": true,
                "mode": "text",
                "position": "top_left"
            }
        }"#;
        fs::write(tmp.path().join("config.json"), partial_json).unwrap();

        let loaded = load_or_init_config(tmp.path()).unwrap();
        assert_eq!(loaded.config.schema_version, 1);
        assert_eq!(loaded.config.obs_ws_port, 44552);
        assert_eq!(loaded.config.capture_mode, CaptureMode::Display);
        assert_eq!(
            loaded.config.record_resolution,
            RecordResolution::NativeCap1080p
        );
        assert_eq!(loaded.config.merge_gap_sec, 25);
        assert_eq!(loaded.config.manual_hotkey, "F8");
        assert_eq!(
            loaded.config.event_windows.kill,
            EventWindow {
                enabled: false,
                pre_sec: 20,
                post_sec: 8
            }
        );
        assert_eq!(
            loaded.config.event_windows.knockout,
            EventWindow {
                enabled: true,
                pre_sec: 30,
                post_sec: 10
            }
        );
        assert_eq!(loaded.config.watermark.position, WatermarkPosition::TopLeft);
        assert_eq!(loaded.config.watermark.text, "PUBGAutoRec");
        assert_eq!(loaded.config.watermark.scale_percent, 12);

        // Verify Spec §6.1 JSON wire serialization of record_resolution
        let serialized = serde_json::to_string(&loaded.config).unwrap();
        assert!(serialized.contains(r#""record_resolution":"native_cap_1080p""#));
        assert!(serialized.contains(r#""capture_mode":"display""#));
        assert!(serialized.contains(r#""position":"top_left""#));
    }

    #[test]
    fn valid_portable_watermark_image_resolves_without_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("logo.png");
        fs::write(&src, b"png-bytes").unwrap();
        let rel = copy_watermark_image(tmp.path(), &src).unwrap();

        let mut cfg = AppConfig::default();
        cfg.watermark.enabled = true;
        cfg.watermark.mode = WatermarkMode::Image;
        cfg.watermark.image_path = Some(rel);
        save_config(tmp.path(), &cfg).unwrap();

        let loaded = load_or_init_config(tmp.path()).unwrap();
        assert!(loaded.config.watermark.enabled);
        assert_eq!(
            loaded.paths.watermark_image,
            Some(tmp.path().join("assets").join("watermark.png"))
        );
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn version_constants_match_alpha03_and_legacy_alpha02_config_deserializes() {
        assert_eq!(APP_DISPLAY_VERSION, "alpha0.4");
        assert_eq!(APP_SEMVER, "0.4.0-alpha.4");

        let legacy_json = r#"{
            "schema_version": 1,
            "capture_mode": "game",
            "obs_ws_port": 44551,
            "record_mic": true
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert!(cfg.close_to_tray);
        assert!(cfg.auto_enable_pubg_replay);
        assert_eq!(cfg.desktop_audio_device_id, "default");
        assert_eq!(cfg.mic_audio_device_id, "default");
        assert!(!cfg.capture_pubg_audio_track);
        assert_eq!(cfg.default_export_audio_mode, ExportAudioMode::All);
        assert!(cfg.updater.auto_check_on_startup);
        assert!(cfg.updater.include_prerelease);
        assert_eq!(cfg.updater.source, UpdateSource::Github);
        assert_eq!(cfg.updater.mirror_preset, MirrorPreset::GhProxy);
        assert_eq!(cfg.updater.custom_mirror_url, "");

        let mode: CaptureMode = serde_json::from_str("\"game_fullscreen\"").unwrap();
        assert_eq!(mode, CaptureMode::GameFullscreen);
        assert_eq!(
            serde_json::to_string(&CaptureMode::GameFullscreen).unwrap(),
            "\"game_fullscreen\""
        );

        assert_eq!(
            serde_json::from_str::<ExportAudioMode>("\"exclude_mic\"").unwrap(),
            ExportAudioMode::ExcludeMic
        );
        assert_eq!(
            serde_json::from_str::<ExportAudioMode>("\"game_only\"").unwrap(),
            ExportAudioMode::GameOnly
        );
        assert_eq!(
            serde_json::from_str::<ExportAudioMode>("\"mute\"").unwrap(),
            ExportAudioMode::Mute
        );
        assert_eq!(
            serde_json::to_string(&MirrorPreset::GhFast).unwrap(),
            "\"ghfast\""
        );
        assert_eq!(
            serde_json::from_str::<MirrorPreset>("\"ghfast\"").unwrap(),
            MirrorPreset::GhFast
        );
        assert_eq!(
            serde_json::from_str::<MirrorPreset>("\"gh_fast\"").unwrap(),
            MirrorPreset::GhFast
        );
    }

    #[test]
    fn version_constants_match_alpha04_and_capture_mode_window_wgc_round_trips() {
        assert_eq!(APP_DISPLAY_VERSION, "alpha0.4");
        assert_eq!(APP_SEMVER, "0.4.0-alpha.4");

        // Legacy alpha0.3 config JSON without any alpha0.4 fields deserializes cleanly
        let legacy_json = r#"{
            "schema_version": 1,
            "capture_mode": "game_fullscreen",
            "obs_ws_port": 44551,
            "record_mic": true,
            "close_to_tray": true
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(cfg.capture_mode, CaptureMode::GameFullscreen);

        // New 4th mode WindowWgc round-trips as "window_wgc"
        let mode: CaptureMode = serde_json::from_str("\"window_wgc\"").unwrap();
        assert_eq!(mode, CaptureMode::WindowWgc);
        assert_eq!(
            serde_json::to_string(&CaptureMode::WindowWgc).unwrap(),
            "\"window_wgc\""
        );
    }
}
