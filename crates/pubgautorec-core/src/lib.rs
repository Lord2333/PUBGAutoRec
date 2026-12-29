pub const APP_DISPLAY_VERSION: &str = "alpha0.4";
pub const APP_SEMVER: &str = "0.4.0-alpha.4";

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("FFmpeg error: {0}")]
    Ffmpeg(String),
    #[error("OBS error: {0}")]
    Obs(String),
    #[error("Plugin error: {0}")]
    Plugin(String),
    #[error("Cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

pub mod config;
pub mod diagnostics;
pub mod gpu_probe;
pub mod pubg_demo;
pub mod pubg_settings;
pub mod planner;
pub mod library;
pub mod ffmpeg;
pub mod obs_controller;
pub mod rough_cut_queue;
pub mod recorder_loop;
pub mod plugins;
pub mod updater;
