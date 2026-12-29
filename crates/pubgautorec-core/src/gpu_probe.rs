//! Windows DXGI GPU enumeration, OBS `30.2.3` native encoder probing, and
//! hybrid-laptop (Optimus / MUX) D3D11 + `UserGpuPreferences` diagnostics.
//!
//! All Windows-specific FFI (`dxgi.dll`, `LoadLibraryW`, Win32 Registry) is
//! isolated behind `#[cfg(windows)]` and the mockable [`GpuProbeEnv`] trait so
//! every classification, fallback, log-parsing, and mismatch branch is
//! deterministically tested on both Linux and Windows CI.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::obs_controller::ObsEncoder;
use crate::AppError;

pub const VENDOR_ID_AMD: u32 = 0x1002;
pub const VENDOR_ID_NVIDIA: u32 = 0x10DE;
pub const VENDOR_ID_MICROSOFT: u32 = 0x1414;
pub const VENDOR_ID_INTEL: u32 = 0x8086;

const NVENC_TEST_TIMEOUT: Duration = Duration::from_secs(4);
const AMF_TEST_TIMEOUT: Duration = Duration::from_secs(4);
const QSV_TEST_TIMEOUT: Duration = Duration::from_secs(6);
const HELPER_STDOUT_MAX_BYTES: usize = 256 * 1024;
const HELPER_POLL_INTERVAL: Duration = Duration::from_millis(20);

#[cfg(windows)]
const USER_GPU_PREFERENCES_SUBKEY: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuAdapterInfo {
    pub index: u32,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_vram_mb: u64,
    pub luid_hex: String,
    pub is_discrete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncoderProbeDetail {
    pub encoder: ObsEncoder,
    pub available: bool,
    pub method: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsGpuPreference {
    #[default]
    NotSet,
    PowerSaving,
    HighPerformance,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsLogGpuInfo {
    pub d3d11_adapter: Option<String>,
    pub nvenc_cuda_fallback: bool,
    pub log_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuDiagnostics {
    pub adapters: Vec<GpuAdapterInfo>,
    pub is_hybrid_laptop: bool,
    pub selected_encoder: ObsEncoder,
    pub selected_encoder_id: String,
    pub encoder_probes: Vec<EncoderProbeDetail>,
    pub obs_gpu_preference: ObsGpuPreference,
    pub obs_actual_d3d11_adapter: Option<String>,
    pub nvenc_cuda_fallback: bool,
    pub obs_running_on_igpu: bool,
    pub is_managed_portable_obs: bool,
    pub restart_pending: bool,
    pub warning_message: Option<String>,
}

impl Default for GpuDiagnostics {
    fn default() -> Self {
        Self {
            adapters: Vec::new(),
            is_hybrid_laptop: false,
            selected_encoder: ObsEncoder::ObsX264,
            selected_encoder_id: ObsEncoder::ObsX264.as_obs_id().to_string(),
            encoder_probes: Vec::new(),
            obs_gpu_preference: ObsGpuPreference::NotSet,
            obs_actual_d3d11_adapter: None,
            nvenc_cuda_fallback: false,
            obs_running_on_igpu: false,
            is_managed_portable_obs: false,
            restart_pending: false,
            warning_message: None,
        }
    }
}

/// Platform environment abstraction for GPU enumeration, OBS probe helpers,
/// DLL availability fallback, and DirectX GPU preference inspection.
pub trait GpuProbeEnv: Send + Sync {
    fn enumerate_dxgi_adapters(&self) -> Vec<GpuAdapterInfo>;
    fn run_obs_helper(&self, exe: &Path, timeout: Duration) -> Option<String>;
    fn can_load_dll(&self, dll_name: &str) -> bool;
    fn read_gpu_preference(&self, obs_exe: &Path) -> ObsGpuPreference;
}

/// Returns `true` when an NVIDIA PCI `DeviceId` lacks a hardware NVENC block,
/// matching OBS Studio `30.2.3` `plugins/obs-ffmpeg/obs-ffmpeg.c:85-129`.
pub fn is_nvenc_blacklisted(device_id: u32) -> bool {
    matches!(
        device_id,
        0x1D01 // GeForce GT 1030
            | 0x1D02 // GeForce GT 1030 (DDR4)
            | 0x1D10 // GeForce MX150
            | 0x1D11 // GeForce MX230
            | 0x1D12 // GeForce MX150 (variant)
            | 0x1D13 // GeForce MX250
            | 0x1D16 // GeForce MX330
            | 0x1D52 // GeForce MX250 (variant)
            | 0x1C94 // GeForce MX350
            | 0x1C96 // GeForce MX350 (variant)
            | 0x1F97 // GeForce MX450
            | 0x1F98 // GeForce MX450 (variant)
            | 0x1F9C // GeForce MX450 (variant)
            | 0x1F9F // GeForce MX550
            | 0x25A6 // GeForce MX570
            | 0x25A7 // GeForce MX570 A
    )
}

fn has_ascii_word_token(lower: &str, target: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == target)
}

fn has_intel_discrete_arc_token(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| {
            tok == "pro"
                || tok.starts_with("a3")
                || tok.starts_with("a5")
                || tok.starts_with("a7")
                || tok.starts_with("b5")
        })
}

fn classify_intel_is_discrete(adapter: &GpuAdapterInfo) -> bool {
    let lower = adapter.name.to_ascii_lowercase();
    if !lower.contains("arc") {
        return false;
    }
    if lower.contains("uhd") || lower.contains("iris") || lower.contains("hd graphics") {
        return false;
    }
    adapter.dedicated_vram_mb >= 2048 || has_intel_discrete_arc_token(&lower)
}

fn classify_amd_is_discrete(
    adapter: &GpuAdapterInfo,
    has_higher_vram_other_vendor_discrete: bool,
) -> bool {
    let lower = adapter.name.to_ascii_lowercase();
    let has_explicit_discrete_brand = has_ascii_word_token(&lower, "rx")
        || lower.contains("radeon pro")
        || lower.contains("radeon(tm) pro")
        || lower.contains("firepro");

    if has_explicit_discrete_brand {
        return true;
    }

    let is_apu_name = lower.contains("radeon(tm) graphics")
        || lower.contains("radeon graphics")
        || lower.contains("780m")
        || lower.contains("890m")
        || lower.contains("880m")
        || lower.contains("760m")
        || lower.contains("740m")
        || lower.contains("680m")
        || lower.contains("660m")
        || lower.contains("610m")
        || lower.contains("vega");

    !(is_apu_name || has_higher_vram_other_vendor_discrete)
}

/// Deterministically classifies each adapter's `is_discrete` flag and returns
/// `true` when the machine is a hybrid multi-GPU system (containing at least
/// one discrete GPU and at least one integrated GPU).
pub fn classify_adapters_and_hybrid(raw: &mut [GpuAdapterInfo]) -> bool {
    // Pass 1: classify non-AMD adapters so AMD APU fallback can compare against
    // confirmed higher-VRAM discrete GPUs from other vendors (e.g. RTX 4070).
    for adapter in raw.iter_mut() {
        adapter.is_discrete = match adapter.vendor_id {
            VENDOR_ID_NVIDIA => true,
            VENDOR_ID_INTEL => classify_intel_is_discrete(adapter),
            VENDOR_ID_MICROSOFT => false,
            VENDOR_ID_AMD => false,
            _ => adapter.dedicated_vram_mb >= 2048,
        };
    }

    let non_amd_discrete_max_vram: Vec<(u32, u64)> = raw
        .iter()
        .filter(|a| a.vendor_id != VENDOR_ID_AMD && a.is_discrete)
        .map(|a| (a.vendor_id, a.dedicated_vram_mb))
        .collect();

    // Pass 2: classify AMD adapters using explicit APU/discrete naming rules
    // plus cross-vendor VRAM comparison.
    for adapter in raw.iter_mut() {
        if adapter.vendor_id == VENDOR_ID_AMD {
            let has_higher_other_discrete = non_amd_discrete_max_vram
                .iter()
                .any(|&(_, vram)| vram > adapter.dedicated_vram_mb);
            adapter.is_discrete = classify_amd_is_discrete(adapter, has_higher_other_discrete);
        }
    }

    raw.len() >= 2 && raw.iter().any(|a| a.is_discrete) && raw.iter().any(|a| !a.is_discrete)
}

/// Parses INI-formatted stdout from OBS `30.2.3` helper tools into `(has_error, sections)`.
fn parse_obs_helper_ini(stdout: &str) -> (bool, Vec<Vec<(String, String)>>) {
    let cleaned = stdout.strip_prefix('\u{feff}').unwrap_or(stdout);
    let mut has_error = false;
    let mut sections: Vec<Vec<(String, String)>> = Vec::new();
    let mut in_error_section = false;
    let mut current_entries: Option<Vec<(String, String)>> = None;

    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(entries) = current_entries.take() {
                sections.push(entries);
            }
            let section_name = line[1..line.len() - 1].trim();
            if section_name.eq_ignore_ascii_case("error") {
                has_error = true;
                in_error_section = true;
            } else {
                in_error_section = false;
                current_entries = Some(Vec::new());
            }
            continue;
        }
        if in_error_section {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let entry = (
            key.trim().to_ascii_lowercase(),
            value.trim().to_ascii_lowercase(),
        );
        if let Some(ref mut entries) = current_entries {
            entries.push(entry);
        }
    }

    if let Some(entries) = current_entries {
        sections.push(entries);
    }

    (has_error, sections)
}

/// Parses `obs-nvenc-test.exe` stdout INI (`[0]\nis_nvidia=true`).
pub fn parse_nvenc_test_output(stdout: &str) -> bool {
    let (has_error, sections) = parse_obs_helper_ini(stdout);
    if has_error {
        return false;
    }
    sections
        .iter()
        .any(|sec| sec.iter().any(|(k, v)| k == "is_nvidia" && v == "true"))
}

/// Parses `obs-amf-test.exe` stdout INI (`[0]\nis_amd=true\nsupports_avc=true`, no `[error]`).
pub fn parse_amf_test_output(stdout: &str) -> bool {
    let (has_error, sections) = parse_obs_helper_ini(stdout);
    if has_error {
        return false;
    }
    sections.iter().any(|sec| {
        let explicitly_not_amd = sec.iter().any(|(k, v)| k == "is_amd" && v == "false");
        let supports_avc = sec.iter().any(|(k, v)| k == "supports_avc" && v == "true");
        !explicitly_not_amd && supports_avc
    })
}

/// Parses `obs-qsv-test.exe` stdout INI (`[0]\nis_intel=true`, no `[error]`).
pub fn parse_qsv_test_output(stdout: &str) -> bool {
    let (has_error, sections) = parse_obs_helper_ini(stdout);
    if has_error {
        return false;
    }
    sections
        .iter()
        .any(|sec| sec.iter().any(|(k, v)| k == "is_intel" && v == "true"))
}

fn resolve_obs_binary(obs_root: &Path, filename: &str) -> Option<PathBuf> {
    let direct = obs_root.join("bin").join("64bit").join(filename);
    if direct.is_file() {
        return Some(direct);
    }
    let nested = obs_root
        .join("obs-portable")
        .join("bin")
        .join("64bit")
        .join(filename);
    if nested.is_file() {
        return Some(nested);
    }
    None
}

/// Runs hardware GPU classification and OBS `30.2.3` native encoder probing
/// using the supplied [`GpuProbeEnv`].
pub fn probe_hardware_with_env(obs_root: Option<&Path>, env: &dyn GpuProbeEnv) -> GpuDiagnostics {
    let mut adapters = env.enumerate_dxgi_adapters();
    let is_hybrid_laptop = classify_adapters_and_hybrid(&mut adapters);

    let mut encoder_probes = Vec::with_capacity(4);

    // 1. NVENC (JimNvenc): non-blacklisted NVIDIA DXGI adapter + obs-nvenc-test.exe (4s) or nvEncodeAPI64.dll
    let has_any_nvidia = adapters.iter().any(|a| a.vendor_id == VENDOR_ID_NVIDIA);
    let eligible_nvidia: Vec<&GpuAdapterInfo> = adapters
        .iter()
        .filter(|a| a.vendor_id == VENDOR_ID_NVIDIA && !is_nvenc_blacklisted(a.device_id))
        .collect();

    let (nvenc_ok, nvenc_method, nvenc_detail) = if !has_any_nvidia {
        (
            false,
            "dxgi".to_string(),
            "No NVIDIA GPU adapter detected via DXGI".to_string(),
        )
    } else if eligible_nvidia.is_empty() {
        let blocked_ids: Vec<String> = adapters
            .iter()
            .filter(|a| a.vendor_id == VENDOR_ID_NVIDIA)
            .map(|a| format!("0x{:04X}", a.device_id))
            .collect();
        (
            false,
            "dxgi_blacklist".to_string(),
            format!(
                "NVIDIA GPU(s) blacklisted for NVENC (no hardware NVENC chip: {})",
                blocked_ids.join(", ")
            ),
        )
    } else if let Some(helper) = obs_root.and_then(|r| resolve_obs_binary(r, "obs-nvenc-test.exe"))
    {
        match env.run_obs_helper(&helper, NVENC_TEST_TIMEOUT) {
            Some(stdout) => {
                let ok = parse_nvenc_test_output(&stdout);
                let detail = if ok {
                    "obs-nvenc-test reported is_nvidia=true".to_string()
                } else if stdout.trim().is_empty() {
                    "obs-nvenc-test returned empty output (missing nvEncodeAPI64.dll or driver too old)"
                        .to_string()
                } else {
                    "obs-nvenc-test did not report a compatible NVIDIA NVENC adapter".to_string()
                };
                (ok, "obs-nvenc-test".to_string(), detail)
            }
            None => (
                false,
                "obs-nvenc-test".to_string(),
                "obs-nvenc-test failed to execute or timed out".to_string(),
            ),
        }
    } else {
        let ok = env.can_load_dll("nvEncodeAPI64.dll");
        let detail = if ok {
            "nvEncodeAPI64.dll loaded with eligible NVIDIA DXGI adapter".to_string()
        } else {
            "nvEncodeAPI64.dll could not be loaded".to_string()
        };
        (ok, "dll_load".to_string(), detail)
    };
    encoder_probes.push(EncoderProbeDetail {
        encoder: ObsEncoder::JimNvenc,
        available: nvenc_ok,
        method: nvenc_method,
        detail: nvenc_detail,
    });

    // 2. AMF (AmdAmfH264): AMD DXGI adapter + obs-amf-test.exe (4s) or amfrt64.dll
    let has_amd = adapters.iter().any(|a| a.vendor_id == VENDOR_ID_AMD);
    let (amf_ok, amf_method, amf_detail) = if !has_amd {
        (
            false,
            "dxgi".to_string(),
            "No AMD GPU adapter detected via DXGI".to_string(),
        )
    } else if let Some(helper) = obs_root.and_then(|r| resolve_obs_binary(r, "obs-amf-test.exe")) {
        match env.run_obs_helper(&helper, AMF_TEST_TIMEOUT) {
            Some(stdout) => {
                let ok = parse_amf_test_output(&stdout);
                let detail = if ok {
                    "obs-amf-test reported supports_avc=true".to_string()
                } else {
                    "obs-amf-test failed or reported no AVC support".to_string()
                };
                (ok, "obs-amf-test".to_string(), detail)
            }
            None => (
                false,
                "obs-amf-test".to_string(),
                "obs-amf-test failed to execute or timed out".to_string(),
            ),
        }
    } else {
        let ok = env.can_load_dll("amfrt64.dll");
        let detail = if ok {
            "amfrt64.dll loaded with AMD DXGI adapter".to_string()
        } else {
            "amfrt64.dll could not be loaded".to_string()
        };
        (ok, "dll_load".to_string(), detail)
    };
    encoder_probes.push(EncoderProbeDetail {
        encoder: ObsEncoder::AmdAmfH264,
        available: amf_ok,
        method: amf_method,
        detail: amf_detail,
    });

    // 3. QSV (ObsQsv11): Intel DXGI adapter + obs-qsv-test.exe (6s) or lite DXGI fallback when NVENC & AMF unavailable
    let has_intel = adapters.iter().any(|a| a.vendor_id == VENDOR_ID_INTEL);
    let (qsv_ok, qsv_method, qsv_detail) = if !has_intel {
        (
            false,
            "dxgi".to_string(),
            "No Intel GPU adapter detected via DXGI".to_string(),
        )
    } else if let Some(helper) = obs_root.and_then(|r| resolve_obs_binary(r, "obs-qsv-test.exe")) {
        match env.run_obs_helper(&helper, QSV_TEST_TIMEOUT) {
            Some(stdout) => {
                let ok = parse_qsv_test_output(&stdout);
                let detail = if ok {
                    "obs-qsv-test reported is_intel=true".to_string()
                } else {
                    "obs-qsv-test failed or reported no Intel QSV hardware".to_string()
                };
                (ok, "obs-qsv-test".to_string(), detail)
            }
            None => (
                false,
                "obs-qsv-test".to_string(),
                "obs-qsv-test failed to execute or timed out".to_string(),
            ),
        }
    } else if !nvenc_ok && !amf_ok {
        (
            true,
            "dxgi_intel_fallback".to_string(),
            "Intel DXGI adapter detected (lite fallback without obs-qsv-test.exe)".to_string(),
        )
    } else {
        (
            false,
            "dxgi_intel_skipped".to_string(),
            "Skipped lite QSV fallback because higher-priority hardware encoder is available"
                .to_string(),
        )
    };
    encoder_probes.push(EncoderProbeDetail {
        encoder: ObsEncoder::ObsQsv11,
        available: qsv_ok,
        method: qsv_method,
        detail: qsv_detail,
    });

    // 4. x264 software fallback (always available)
    encoder_probes.push(EncoderProbeDetail {
        encoder: ObsEncoder::ObsX264,
        available: true,
        method: "software".to_string(),
        detail: "CPU software fallback encoder".to_string(),
    });

    let selected_encoder = if nvenc_ok {
        ObsEncoder::JimNvenc
    } else if amf_ok {
        ObsEncoder::AmdAmfH264
    } else if qsv_ok {
        ObsEncoder::ObsQsv11
    } else {
        ObsEncoder::ObsX264
    };
    let selected_encoder_id = selected_encoder.as_obs_id().to_string();

    let obs_gpu_preference = obs_root
        .and_then(|r| resolve_obs_binary(r, "obs64.exe"))
        .map(|obs_exe| env.read_gpu_preference(&obs_exe))
        .unwrap_or(ObsGpuPreference::NotSet);

    let mut diag = GpuDiagnostics {
        adapters,
        is_hybrid_laptop,
        selected_encoder,
        selected_encoder_id,
        encoder_probes,
        obs_gpu_preference,
        obs_actual_d3d11_adapter: None,
        nvenc_cuda_fallback: false,
        obs_running_on_igpu: false,
        is_managed_portable_obs: false,
        restart_pending: false,
        warning_message: None,
    };
    evaluate_obs_gpu_mismatch(&mut diag);
    diag
}

/// Probes the local host's GPUs, OBS native hardware encoders, and read-only
/// DirectX GPU preference for portable `obs64.exe`.
pub fn probe_system_gpu_and_encoders(obs_root: Option<&Path>) -> GpuDiagnostics {
    let env = SystemGpuProbeEnv;
    probe_hardware_with_env(obs_root, &env)
}

fn system_time_to_ms(st: SystemTime) -> Option<i64> {
    let dur = st.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(dur.as_millis()).ok()
}

fn strip_trailing_adapter_index(rest: &str) -> &str {
    rest.strip_suffix(')')
        .and_then(|without_close| {
            let open_idx = without_close.rfind(" (")?;
            let idx_part = &without_close[open_idx + 2..];
            if !idx_part.is_empty() && idx_part.bytes().all(|b| b.is_ascii_digit()) {
                Some(without_close[..open_idx].trim())
            } else {
                None
            }
        })
        .unwrap_or(rest)
}

fn extract_d3d11_adapter_from_line(line: &str) -> Option<String> {
    const MARKER: &str = "Loading up D3D11 on adapter ";
    let pos = line.find(MARKER)?;
    let rest = line[pos + MARKER.len()..].trim();
    if rest.is_empty() {
        return None;
    }
    let cleaned = strip_trailing_adapter_index(rest);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn resolve_obs_logs_dir(obs_root: &Path) -> Option<PathBuf> {
    let direct = obs_root.join("config").join("obs-studio").join("logs");
    if direct.is_dir() {
        return Some(direct);
    }
    let nested = obs_root
        .join("obs-portable")
        .join("config")
        .join("obs-studio")
        .join("logs");
    if nested.is_dir() {
        return Some(nested);
    }
    None
}

/// Scans `<obs_root>/config/obs-studio/logs/*.txt` for the newest log created
/// or modified at or after `launched_after_ms` (strictly skipping older stale
/// logs), extracting OBS's actual D3D11 adapter name and detecting NVENC
/// non-texture CUDA fallback signatures.
pub fn parse_latest_obs_log_gpu_info(
    obs_root: &Path,
    launched_after_ms: Option<i64>,
) -> ObsLogGpuInfo {
    let Some(logs_dir) = resolve_obs_logs_dir(obs_root) else {
        return ObsLogGpuInfo::default();
    };
    let Ok(read_dir) = fs::read_dir(&logs_dir) else {
        return ObsLogGpuInfo::default();
    };

    let mut candidates: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_txt = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
        if !is_txt || !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().ok();
        let created = meta.created().ok();
        let mtime_ms = modified.and_then(system_time_to_ms);
        let ctime_ms = created.and_then(system_time_to_ms);

        if let Some(threshold_ms) = launched_after_ms {
            let effective_ms = match (mtime_ms, ctime_ms) {
                (Some(m), Some(c)) => Some(m.max(c)),
                (Some(m), None) => Some(m),
                (None, Some(c)) => Some(c),
                (None, None) => None,
            };
            let Some(ts_ms) = effective_ms else {
                continue;
            };
            if ts_ms < threshold_ms {
                continue;
            }
        }

        let sort_time = modified.or(created).unwrap_or(UNIX_EPOCH);
        let file_name = entry.file_name().to_string_lossy().into_owned();
        candidates.push((sort_time, file_name, path));
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let Some((_, file_name, log_path)) = candidates.into_iter().next() else {
        return ObsLogGpuInfo::default();
    };

    let Ok(bytes) = fs::read(&log_path) else {
        return ObsLogGpuInfo::default();
    };
    let content = String::from_utf8_lossy(&bytes);

    let mut d3d11_adapter = None;
    let mut nvenc_cuda_fallback = false;

    for line in content.lines() {
        if let Some(adapter) = extract_d3d11_adapter_from_line(line) {
            d3d11_adapter = Some(adapter);
        }
        if !nvenc_cuda_fallback {
            let lower = line.to_ascii_lowercase();
            if line.contains("NV_ENC_ERR_UNSUPPORTED_DEVICE")
                || lower.contains("falling back to non-texture encoder")
                || lower.contains("obs_nvenc_h264_cuda")
            {
                nvenc_cuda_fallback = true;
            }
        }
    }

    ObsLogGpuInfo {
        d3d11_adapter,
        nvenc_cuda_fallback,
        log_file: Some(file_name),
    }
}

fn adapter_names_match(a: &str, b: &str) -> bool {
    let na = a.trim().to_ascii_lowercase();
    let nb = b.trim().to_ascii_lowercase();
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    na == nb || na.contains(&nb) || nb.contains(&na)
}

/// Evaluates whether portable OBS is running on an integrated GPU that mismatches
/// the target discrete GPU of `diag.selected_encoder`, updating
/// `diag.obs_running_on_igpu` and populating a concise Chinese `warning_message`
/// when any GPU/encoder warning condition is active.
pub fn evaluate_obs_gpu_mismatch(diag: &mut GpuDiagnostics) {
    diag.obs_running_on_igpu = false;

    if let Some(actual) = diag
        .obs_actual_d3d11_adapter
        .as_deref()
        .map(str::trim)
        .filter(|s| diag.is_hybrid_laptop && !s.is_empty())
    {
        let target_dgpus: Vec<&GpuAdapterInfo> = match diag.selected_encoder {
            ObsEncoder::JimNvenc => diag
                .adapters
                .iter()
                .filter(|a| {
                    a.is_discrete
                        && a.vendor_id == VENDOR_ID_NVIDIA
                        && !is_nvenc_blacklisted(a.device_id)
                })
                .collect(),
            ObsEncoder::AmdAmfH264 => diag
                .adapters
                .iter()
                .filter(|a| a.is_discrete && a.vendor_id == VENDOR_ID_AMD)
                .collect(),
            ObsEncoder::ObsQsv11 => diag
                .adapters
                .iter()
                .filter(|a| a.is_discrete && a.vendor_id == VENDOR_ID_INTEL)
                .collect(),
            ObsEncoder::ObsX264 => diag.adapters.iter().filter(|a| a.is_discrete).collect(),
        };

        if !target_dgpus.is_empty() {
            let exact_match_target = target_dgpus
                .iter()
                .any(|a| a.name.trim().eq_ignore_ascii_case(actual));
            if !exact_match_target {
                let fuzzy_match_target = target_dgpus
                    .iter()
                    .any(|a| adapter_names_match(&a.name, actual));
                let matches_igpu = diag
                    .adapters
                    .iter()
                    .any(|a| !a.is_discrete && adapter_names_match(&a.name, actual));
                if !fuzzy_match_target || matches_igpu {
                    diag.obs_running_on_igpu = true;
                }
            }
        }
    }

    let mut warnings: Vec<&'static str> = Vec::new();
    if diag.obs_running_on_igpu && diag.nvenc_cuda_fallback {
        warnings.push(
            "检测到便携 OBS 当前运行在核显上，且 NVENC 已回退至 CUDA 非纹理编码路径，高分辨率录屏开销较大；建议点击「锁定便携 OBS 使用高性能独显」。",
        );
    } else if diag.obs_running_on_igpu {
        warnings.push(
            "检测到便携 OBS 当前运行在核显上（与目标独显编码器不一致），高分辨率录屏可能产生跨卡拷贝开销；建议点击「锁定便携 OBS 使用高性能独显」。",
        );
    } else if diag.nvenc_cuda_fallback {
        warnings.push(
            "检测到 OBS NVENC 已回退至 CUDA 非纹理编码路径（NV_ENC_ERR_UNSUPPORTED_DEVICE），高分辨率录屏性能可能受影响；建议检查显卡驱动或在双显卡笔记本上锁定便携 OBS 使用高性能独显。",
        );
    }

    if diag.obs_gpu_preference == ObsGpuPreference::PowerSaving {
        warnings.push(
            "检测到 Windows 图形首选项将便携 OBS 设为「节能模式（核显）」，可能影响录屏性能；建议切换为高性能独显或移除显卡偏好。",
        );
    }

    if diag.selected_encoder == ObsEncoder::ObsX264 {
        warnings.push("未检测到可用硬件编码器，当前使用 CPU 软编，高分辨率下可能影响帧率。");
    }

    diag.warning_message = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join(" "))
    };
}

/// Strips a leading Windows verbatim prefix (`\\?\`) so the path matches the
/// format expected by `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`,
/// while preserving extended UNC paths (`\\?\UNC\...`).
pub fn normalize_win32_registry_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let is_unc = rest
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"UNC\"));
        if is_unc {
            return raw.into_owned();
        }
        return rest.to_string();
    }
    raw.into_owned()
}

#[cfg(any(windows, test))]
fn parse_gpu_preference_value(raw: &str) -> ObsGpuPreference {
    for token in raw.split(';') {
        let Some((key, value)) = token.trim().split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("GpuPreference") {
            return match value.trim() {
                "0" => ObsGpuPreference::NotSet,
                "1" => ObsGpuPreference::PowerSaving,
                "2" => ObsGpuPreference::HighPerformance,
                _ => ObsGpuPreference::Unknown,
            };
        }
    }
    if raw.trim().is_empty() {
        ObsGpuPreference::NotSet
    } else {
        ObsGpuPreference::Unknown
    }
}

#[cfg(windows)]
fn encode_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct RegKeyGuard(windows_sys::Win32::System::Registry::HKEY);

#[cfg(windows)]
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a valid non-null HKEY opened/created by Win32 Registry APIs.
            unsafe {
                windows_sys::Win32::System::Registry::RegCloseKey(self.0);
            }
        }
    }
}

/// Reads the current user's DirectX GPU preference for `obs_exe_path` from
/// `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` (strictly read-only).
pub fn read_obs_gpu_preference(obs_exe_path: &Path) -> ObsGpuPreference {
    #[cfg(not(windows))]
    {
        let _ = obs_exe_path;
        ObsGpuPreference::NotSet
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
            REG_VALUE_TYPE,
        };

        let canonical =
            fs::canonicalize(obs_exe_path).unwrap_or_else(|_| obs_exe_path.to_path_buf());
        let value_name = normalize_win32_registry_path(&canonical);
        if value_name.trim().is_empty() {
            return ObsGpuPreference::NotSet;
        }

        let subkey_w = encode_wide_nul(USER_GPU_PREFERENCES_SUBKEY);
        let value_name_w = encode_wide_nul(&value_name);

        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `subkey_w` is null-terminated UTF-16 and `&mut hkey` is a valid out pointer.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status != ERROR_SUCCESS || hkey.is_null() {
            return ObsGpuPreference::NotSet;
        }
        let guard = RegKeyGuard(hkey);

        let mut value_type: REG_VALUE_TYPE = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: Querying size only with null output buffer.
        let size_status = unsafe {
            RegQueryValueExW(
                guard.0,
                value_name_w.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if size_status != ERROR_SUCCESS {
            return ObsGpuPreference::NotSet;
        }
        if value_type != REG_SZ {
            return ObsGpuPreference::Unknown;
        }
        if byte_len == 0 {
            return ObsGpuPreference::NotSet;
        }

        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf_u16 = vec![0u16; u16_len];
        let mut actual_bytes = u32::try_from(buf_u16.len().saturating_mul(2)).unwrap_or(u32::MAX);
        // SAFETY: `buf_u16` has capacity `actual_bytes` bytes and is valid for writing.
        let read_status = unsafe {
            RegQueryValueExW(
                guard.0,
                value_name_w.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                buf_u16.as_mut_ptr().cast::<u8>(),
                &mut actual_bytes,
            )
        };
        if read_status != ERROR_SUCCESS || value_type != REG_SZ {
            return ObsGpuPreference::NotSet;
        }

        let valid_u16 = ((actual_bytes as usize) / 2).min(buf_u16.len());
        let slice = &buf_u16[..valid_u16];
        let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let raw_str = String::from_utf16_lossy(&slice[..nul_pos]);
        parse_gpu_preference_value(&raw_str)
    }
}

/// Explicitly writes (`"high_performance"` -> `"GpuPreference=2;"`) or removes
/// (`"remove"`) the single registry entry for `obs_exe_path` under
/// `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`.
///
/// Must ONLY be invoked on explicit user action for a managed portable OBS.
pub fn write_obs_gpu_preference(
    obs_exe_path: &Path,
    mode: &str,
) -> Result<ObsGpuPreference, AppError> {
    match mode {
        "high_performance" | "remove" => {}
        other => {
            return Err(AppError::InvalidInput(format!(
                "Unsupported OBS GPU preference mode '{other}'; expected 'high_performance' or 'remove'"
            )));
        }
    }

    #[cfg(not(windows))]
    {
        let _ = obs_exe_path;
        Err(AppError::Other(
            "Windows DirectX UserGpuPreferences is only supported on Windows".to_string(),
        ))
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        };

        let canonical =
            fs::canonicalize(obs_exe_path).unwrap_or_else(|_| obs_exe_path.to_path_buf());
        let value_name = normalize_win32_registry_path(&canonical);
        if value_name.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "OBS executable path cannot be empty".to_string(),
            ));
        }

        let subkey_w = encode_wide_nul(USER_GPU_PREFERENCES_SUBKEY);
        let value_name_w = encode_wide_nul(&value_name);

        if mode == "high_performance" {
            let mut hkey: HKEY = std::ptr::null_mut();
            // SAFETY: Valid null-terminated UTF-16 subkey and out HKEY pointer.
            let status = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_w.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    std::ptr::null(),
                    &mut hkey,
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS || hkey.is_null() {
                return Err(AppError::Other(format!(
                    "Failed to open or create UserGpuPreferences key (Win32 error {status})"
                )));
            }
            let guard = RegKeyGuard(hkey);

            let data_w = encode_wide_nul("GpuPreference=2;");
            let byte_len = u32::try_from(data_w.len().saturating_mul(2))
                .map_err(|_| AppError::Other("Registry value size overflow".to_string()))?;
            // SAFETY: `value_name_w` and `data_w` are valid null-terminated UTF-16 buffers.
            let set_status = unsafe {
                RegSetValueExW(
                    guard.0,
                    value_name_w.as_ptr(),
                    0,
                    REG_SZ,
                    data_w.as_ptr().cast::<u8>(),
                    byte_len,
                )
            };
            if set_status != ERROR_SUCCESS {
                return Err(AppError::Other(format!(
                    "Failed to write OBS high-performance GPU preference (Win32 error {set_status})"
                )));
            }
            Ok(ObsGpuPreference::HighPerformance)
        } else {
            let mut hkey: HKEY = std::ptr::null_mut();
            // SAFETY: Valid null-terminated UTF-16 subkey and out HKEY pointer.
            let open_status = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_w.as_ptr(),
                    0,
                    KEY_SET_VALUE,
                    &mut hkey,
                )
            };
            if open_status == ERROR_FILE_NOT_FOUND {
                return Ok(ObsGpuPreference::NotSet);
            }
            if open_status != ERROR_SUCCESS || hkey.is_null() {
                return Err(AppError::Other(format!(
                    "Failed to open UserGpuPreferences key for removal (Win32 error {open_status})"
                )));
            }
            let guard = RegKeyGuard(hkey);

            // SAFETY: `guard.0` is an open writable HKEY and `value_name_w` is null-terminated UTF-16.
            let del_status = unsafe { RegDeleteValueW(guard.0, value_name_w.as_ptr()) };
            if del_status == ERROR_SUCCESS || del_status == ERROR_FILE_NOT_FOUND {
                Ok(ObsGpuPreference::NotSet)
            } else {
                Err(AppError::Other(format!(
                    "Failed to delete OBS GPU preference value (Win32 error {del_status})"
                )))
            }
        }
    }
}

/// Exact Win32 `LUID` (`{ LowPart: DWORD, HighPart: LONG }`) layout matching `dxgi.h`.
#[cfg(any(windows, test))]
#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct DxgiLuid {
    low_part: u32,
    high_part: i32,
}

/// Exact Win32 `DXGI_ADAPTER_DESC1` layout matching `dxgi.h`.
#[cfg(any(windows, test))]
#[allow(dead_code)]
#[repr(C)]
struct DxgiAdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    adapter_luid: DxgiLuid,
    flags: u32,
}

/// Exact COM `IUnknown` vtable prefix (slots 0..=2).
#[cfg(any(windows, test))]
#[allow(dead_code)]
#[repr(C)]
struct IUnknownVtbl {
    query_interface: *const std::ffi::c_void,
    add_ref: *const std::ffi::c_void,
    release: unsafe extern "system" fn(this: *mut std::ffi::c_void) -> u32,
}

/// Exact COM `IDXGIFactory1` vtable layout (`IUnknown` 3 + `IDXGIObject` 4 +
/// `IDXGIFactory` 5 + `IDXGIFactory1::EnumAdapters1` at slot 12).
#[cfg(any(windows, test))]
#[allow(dead_code)]
#[repr(C)]
struct IDxgiFactory1Vtbl {
    // IUnknown (slots 0..=2)
    query_interface: *const std::ffi::c_void,
    add_ref: *const std::ffi::c_void,
    release: unsafe extern "system" fn(this: *mut std::ffi::c_void) -> u32,
    // IDXGIObject (slots 3..=6)
    set_private_data: *const std::ffi::c_void,
    set_private_data_interface: *const std::ffi::c_void,
    get_private_data: *const std::ffi::c_void,
    get_parent: *const std::ffi::c_void,
    // IDXGIFactory (slots 7..=11)
    enum_adapters: *const std::ffi::c_void,
    make_window_association: *const std::ffi::c_void,
    get_window_association: *const std::ffi::c_void,
    create_swap_chain: *const std::ffi::c_void,
    create_software_adapter: *const std::ffi::c_void,
    // IDXGIFactory1 (slots 12..=13)
    enum_adapters1: unsafe extern "system" fn(
        this: *mut std::ffi::c_void,
        adapter: u32,
        pp_adapter: *mut *mut std::ffi::c_void,
    ) -> i32,
    is_current: *const std::ffi::c_void,
}

/// Exact COM `IDXGIAdapter1` vtable layout (`IUnknown` 3 + `IDXGIObject` 4 +
/// `IDXGIAdapter` 3 + `IDXGIAdapter1::GetDesc1` at slot 10).
#[cfg(any(windows, test))]
#[allow(dead_code)]
#[repr(C)]
struct IDxgiAdapter1Vtbl {
    // IUnknown (slots 0..=2)
    query_interface: *const std::ffi::c_void,
    add_ref: *const std::ffi::c_void,
    release: unsafe extern "system" fn(this: *mut std::ffi::c_void) -> u32,
    // IDXGIObject (slots 3..=6)
    set_private_data: *const std::ffi::c_void,
    set_private_data_interface: *const std::ffi::c_void,
    get_private_data: *const std::ffi::c_void,
    get_parent: *const std::ffi::c_void,
    // IDXGIAdapter (slots 7..=9)
    enum_outputs: *const std::ffi::c_void,
    get_desc: *const std::ffi::c_void,
    check_interface_support: *const std::ffi::c_void,
    // IDXGIAdapter1 (slot 10)
    get_desc1: unsafe extern "system" fn(
        this: *mut std::ffi::c_void,
        p_desc: *mut DxgiAdapterDesc1,
    ) -> i32,
}

#[cfg(windows)]
fn enumerate_dxgi_adapters_win32() -> Vec<GpuAdapterInfo> {
    use std::ffi::c_void;
    use windows_sys::core::{GUID, HRESULT};
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const DXGI_ERROR_NOT_FOUND: HRESULT = 0x887A_0002_u32 as HRESULT;
    const IID_IDXGIFACTORY1: GUID = GUID {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    type CreateDxgiFactory1Fn =
        unsafe extern "system" fn(riid: *const GUID, pp_factory: *mut *mut c_void) -> HRESULT;

    struct ModuleGuard(HMODULE);
    impl Drop for ModuleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid non-null HMODULE loaded by LoadLibraryW.
                unsafe {
                    FreeLibrary(self.0);
                }
            }
        }
    }

    struct ComObjectGuard(*mut c_void);
    impl Drop for ComObjectGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Valid COM pointer whose vtable begins with IUnknown (Release at slot 2).
                unsafe {
                    let vtbl = *self.0.cast::<*const IUnknownVtbl>();
                    if !vtbl.is_null() {
                        ((*vtbl).release)(self.0);
                    }
                }
            }
        }
    }

    let dxgi_w = encode_wide_nul("dxgi.dll");
    // SAFETY: `dxgi_w` is null-terminated UTF-16.
    let module = unsafe { LoadLibraryW(dxgi_w.as_ptr()) };
    if module.is_null() {
        return Vec::new();
    }
    let _module_guard = ModuleGuard(module);

    // SAFETY: `module` is loaded; proc name is null-terminated ASCII.
    let proc_opt = unsafe { GetProcAddress(module, c"CreateDXGIFactory1".as_ptr().cast::<u8>()) };
    let Some(proc_fn) = proc_opt else {
        return Vec::new();
    };
    // SAFETY: `CreateDXGIFactory1` exported by dxgi.dll matches `CreateDxgiFactory1Fn`.
    let create_factory: CreateDxgiFactory1Fn = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateDxgiFactory1Fn>(proc_fn)
    };

    let mut factory: *mut c_void = std::ptr::null_mut();
    // SAFETY: Valid IID_IDXGIFACTORY1 pointer and out factory pointer.
    let hr = unsafe { create_factory(&IID_IDXGIFACTORY1, &mut factory) };
    if hr < 0 || factory.is_null() {
        return Vec::new();
    }
    let _factory_guard = ComObjectGuard(factory);

    // SAFETY: `factory` is a valid non-null IDXGIFactory1 pointer.
    let factory_vtbl = unsafe { *factory.cast::<*const IDxgiFactory1Vtbl>() };
    if factory_vtbl.is_null() {
        return Vec::new();
    }

    let mut adapters = Vec::new();
    for raw_index in 0..64u32 {
        let mut adapter_ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `factory` and `factory_vtbl` are valid IDXGIFactory1 pointers; slot 12 is EnumAdapters1.
        let enum_hr =
            unsafe { ((*factory_vtbl).enum_adapters1)(factory, raw_index, &mut adapter_ptr) };
        if enum_hr == DXGI_ERROR_NOT_FOUND {
            break;
        }
        if enum_hr < 0 || adapter_ptr.is_null() {
            tracing::debug!(
                "DXGI EnumAdapters1 stopped at index {raw_index} with HRESULT 0x{enum_hr:08x}"
            );
            break;
        }
        let _adapter_guard = ComObjectGuard(adapter_ptr);

        // SAFETY: `adapter_ptr` is a valid non-null IDXGIAdapter1 pointer.
        let adapter_vtbl = unsafe { *adapter_ptr.cast::<*const IDxgiAdapter1Vtbl>() };
        if adapter_vtbl.is_null() {
            continue;
        }

        let mut desc = DxgiAdapterDesc1 {
            description: [0u16; 128],
            vendor_id: 0,
            device_id: 0,
            sub_sys_id: 0,
            revision: 0,
            dedicated_video_memory: 0,
            dedicated_system_memory: 0,
            shared_system_memory: 0,
            adapter_luid: DxgiLuid {
                low_part: 0,
                high_part: 0,
            },
            flags: 0,
        };
        // SAFETY: `adapter_ptr` and `adapter_vtbl` are valid IDXGIAdapter1 pointers; slot 10 is GetDesc1.
        let desc_hr = unsafe { ((*adapter_vtbl).get_desc1)(adapter_ptr, &mut desc) };
        if desc_hr < 0 {
            continue;
        }

        if (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0 || desc.vendor_id == VENDOR_ID_MICROSOFT {
            continue;
        }

        let nul_pos = desc
            .description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.description.len());
        let name = String::from_utf16_lossy(&desc.description[..nul_pos])
            .trim()
            .to_string();
        let dedicated_vram_mb =
            u64::try_from(desc.dedicated_video_memory).unwrap_or(u64::MAX) / (1024 * 1024);
        let luid_hex = format!(
            "{:08x}:{:08x}",
            desc.adapter_luid.high_part, desc.adapter_luid.low_part
        );

        adapters.push(GpuAdapterInfo {
            index: raw_index,
            name,
            vendor_id: desc.vendor_id,
            device_id: desc.device_id,
            dedicated_vram_mb,
            luid_hex,
            is_discrete: false,
        });
    }

    adapters
}

#[cfg(windows)]
fn can_load_dll_win32(dll_name: &str) -> bool {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide = encode_wide_nul(dll_name);
    // SAFETY: `wide` is null-terminated UTF-16.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        return false;
    }
    // SAFETY: `module` is a non-null HMODULE returned by LoadLibraryW.
    unsafe {
        FreeLibrary(module);
    }
    true
}

fn run_child_stdout_with_timeout(exe: &Path, timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(parent) = exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        cmd.current_dir(parent);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;

    // Drain stdout concurrently on a background thread with a strict byte cap
    // so the helper process can never deadlock on a full pipe buffer.
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe
            .take(HELPER_STDOUT_MAX_BYTES as u64)
            .read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(HELPER_POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let bytes = reader_handle.join().unwrap_or_default();
    let status = exit_status?;
    if !status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&bytes).into_owned())
}

struct SystemGpuProbeEnv;

impl GpuProbeEnv for SystemGpuProbeEnv {
    fn enumerate_dxgi_adapters(&self) -> Vec<GpuAdapterInfo> {
        #[cfg(windows)]
        {
            enumerate_dxgi_adapters_win32()
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }

    fn run_obs_helper(&self, exe: &Path, timeout: Duration) -> Option<String> {
        run_child_stdout_with_timeout(exe, timeout)
    }

    fn can_load_dll(&self, dll_name: &str) -> bool {
        #[cfg(windows)]
        {
            can_load_dll_win32(dll_name)
        }
        #[cfg(not(windows))]
        {
            let _ = dll_name;
            false
        }
    }

    fn read_gpu_preference(&self, obs_exe: &Path) -> ObsGpuPreference {
        read_obs_gpu_preference(obs_exe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn adapter(
        index: u32,
        name: &str,
        vendor_id: u32,
        device_id: u32,
        dedicated_vram_mb: u64,
    ) -> GpuAdapterInfo {
        GpuAdapterInfo {
            index,
            name: name.to_string(),
            vendor_id,
            device_id,
            dedicated_vram_mb,
            luid_hex: format!("00000000:{index:08x}"),
            is_discrete: false,
        }
    }

    struct MockGpuProbeEnv {
        adapters: Vec<GpuAdapterInfo>,
        helper_outputs: HashMap<String, Option<String>>,
        dlls: HashMap<String, bool>,
        gpu_preference: ObsGpuPreference,
    }

    impl MockGpuProbeEnv {
        fn new(adapters: Vec<GpuAdapterInfo>) -> Self {
            Self {
                adapters,
                helper_outputs: HashMap::new(),
                dlls: HashMap::new(),
                gpu_preference: ObsGpuPreference::NotSet,
            }
        }
    }

    impl GpuProbeEnv for MockGpuProbeEnv {
        fn enumerate_dxgi_adapters(&self) -> Vec<GpuAdapterInfo> {
            self.adapters.clone()
        }

        fn run_obs_helper(&self, exe: &Path, _timeout: Duration) -> Option<String> {
            let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
            self.helper_outputs.get(&name).cloned().flatten()
        }

        fn can_load_dll(&self, dll_name: &str) -> bool {
            *self
                .dlls
                .get(&dll_name.to_ascii_lowercase())
                .unwrap_or(&false)
        }

        fn read_gpu_preference(&self, _obs_exe: &Path) -> ObsGpuPreference {
            self.gpu_preference
        }
    }

    fn mock_mx150_plus_intel_qsv_env() -> MockGpuProbeEnv {
        let mut env = MockGpuProbeEnv::new(vec![
            adapter(0, "Intel(R) UHD Graphics 620", VENDOR_ID_INTEL, 0x5917, 128),
            adapter(1, "NVIDIA GeForce MX150", VENDOR_ID_NVIDIA, 0x1D10, 2048),
        ]);
        env.dlls.insert("nvencodeapi64.dll".to_string(), true);
        env
    }

    #[test]
    fn classifies_ryzen_780m_4gb_uma_plus_rtx_4070_laptop_as_hybrid_and_detects_igpu_mismatch() {
        let mut adapters = vec![
            adapter(
                0,
                "AMD Radeon(TM) 780M Graphics",
                VENDOR_ID_AMD,
                0x15BF,
                4096,
            ),
            adapter(
                1,
                "NVIDIA GeForce RTX 4070 Laptop GPU",
                VENDOR_ID_NVIDIA,
                0x2860,
                8192,
            ),
        ];
        assert!(classify_adapters_and_hybrid(&mut adapters));
        assert_eq!(
            (adapters[0].is_discrete, adapters[1].is_discrete),
            (false, true)
        );

        let mut diag = GpuDiagnostics {
            adapters,
            is_hybrid_laptop: true,
            selected_encoder: ObsEncoder::JimNvenc,
            selected_encoder_id: "jim_nvenc".into(),
            obs_actual_d3d11_adapter: Some("AMD Radeon(TM) 780M Graphics".into()),
            nvenc_cuda_fallback: true,
            ..Default::default()
        };
        evaluate_obs_gpu_mismatch(&mut diag);
        assert!(diag.obs_running_on_igpu);
        assert!(diag
            .warning_message
            .as_deref()
            .unwrap_or("")
            .contains("核显"));

        diag.obs_actual_d3d11_adapter = Some("NVIDIA GeForce RTX 4070 Laptop GPU".into());
        diag.nvenc_cuda_fallback = false;
        evaluate_obs_gpu_mismatch(&mut diag);
        assert!(!diag.obs_running_on_igpu && diag.warning_message.is_none());
    }

    #[test]
    fn filters_blacklisted_mx150_parses_obs_helper_ini_and_falls_back_in_priority_order() {
        assert!(
            is_nvenc_blacklisted(0x1D10)
                && is_nvenc_blacklisted(0x1D01)
                && !is_nvenc_blacklisted(0x2860)
        );
        assert!(parse_nvenc_test_output("[0]\nis_nvidia=true\n") && !parse_nvenc_test_output(""));
        assert!(
            parse_amf_test_output("[0]\nis_amd=true\nsupports_avc=true\n")
                && !parse_amf_test_output("[error]\nstring=err\n")
        );
        assert!(
            parse_qsv_test_output("[0]\nis_intel=true\n")
                && !parse_qsv_test_output("[error]\nstring=No Intel\n")
        );

        let diag = probe_hardware_with_env(None, &mock_mx150_plus_intel_qsv_env());
        assert_eq!(diag.selected_encoder, ObsEncoder::ObsQsv11);
        assert_eq!(diag.selected_encoder_id, diag.selected_encoder.as_obs_id());
    }

    #[test]
    fn parses_post_launch_obs_log_for_d3d11_and_nv_enc_err_unsupported_device_ignoring_stale_logs()
    {
        let tmp = tempfile::tempdir().unwrap();
        let logs_dir = tmp.path().join("config").join("obs-studio").join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        fs::write(
            logs_dir.join("2026-12-29 11-00-00.txt"),
            "11:00:01.000: Loading up D3D11 on adapter NVIDIA GeForce RTX 4070 Laptop GPU (1)\n",
        )
        .unwrap();
        fs::write(
            logs_dir.join("2026-12-29 12-00-00.txt"),
            concat!(
                "12:00:01.100: Loading up D3D11 on adapter AMD Radeon(TM) 780M Graphics (0)\n",
                "12:00:05.200: [jim-nvenc] nvenc_create_session: NV_ENC_ERR_UNSUPPORTED_DEVICE\n",
            ),
        )
        .unwrap();

        let future_ms = chrono::Utc::now().timestamp_millis() + 60_000;
        let skipped = parse_latest_obs_log_gpu_info(tmp.path(), Some(future_ms));
        assert!(skipped.d3d11_adapter.is_none() && !skipped.nvenc_cuda_fallback);
        assert!(skipped.log_file.is_none());

        let parsed = parse_latest_obs_log_gpu_info(tmp.path(), Some(0));
        assert_eq!(
            parsed.d3d11_adapter.as_deref(),
            Some("AMD Radeon(TM) 780M Graphics")
        );
        assert!(parsed.nvenc_cuda_fallback);
        assert_eq!(parsed.log_file.as_deref(), Some("2026-12-29 12-00-00.txt"));
    }

    #[test]
    fn strips_windows_verbatim_prefix_for_directx_registry_key() {
        assert_eq!(
            normalize_win32_registry_path(Path::new(
                r"\\?\D:\PUBGAutoRec\obs-portable\bin\64bit\obs64.exe"
            )),
            r"D:\PUBGAutoRec\obs-portable\bin\64bit\obs64.exe"
        );
        assert_eq!(
            normalize_win32_registry_path(Path::new(r"C:\Games\obs64.exe")),
            r"C:\Games\obs64.exe"
        );
        assert_eq!(
            normalize_win32_registry_path(Path::new(r"\\?\UNC\nas\share\obs64.exe")),
            r"\\?\UNC\nas\share\obs64.exe"
        );
    }

    #[test]
    fn classifies_amd_rx_discrete_vs_apu_and_intel_arc_vs_uhd() {
        // Standalone AMD RX discrete desktop GPU -> discrete, not hybrid
        let mut amd_rx_only = vec![adapter(
            0,
            "AMD Radeon RX 7800 XT",
            VENDOR_ID_AMD,
            0x747E,
            16384,
        )];
        assert!(!classify_adapters_and_hybrid(&mut amd_rx_only));
        assert!(amd_rx_only[0].is_discrete);

        // AMD desktop with Ryzen iGPU + RX 7800 XT -> hybrid
        let mut amd_hybrid = vec![
            adapter(0, "AMD Radeon(TM) Graphics", VENDOR_ID_AMD, 0x164E, 512),
            adapter(1, "AMD Radeon RX 7800 XT", VENDOR_ID_AMD, 0x747E, 16384),
        ];
        assert!(classify_adapters_and_hybrid(&mut amd_hybrid));
        assert!(!amd_hybrid[0].is_discrete);
        assert!(amd_hybrid[1].is_discrete);

        // AMD RX Vega 64 discrete vs Vega 8 APU
        let mut amd_vega = vec![
            adapter(
                0,
                "AMD Radeon(TM) Vega 8 Graphics",
                VENDOR_ID_AMD,
                0x15DD,
                2048,
            ),
            adapter(1, "AMD Radeon RX Vega 64", VENDOR_ID_AMD, 0x687F, 8192),
        ];
        assert!(classify_adapters_and_hybrid(&mut amd_vega));
        assert!(!amd_vega[0].is_discrete);
        assert!(amd_vega[1].is_discrete);

        // Future unknown AMD APU (4 GB UMA) + RTX 4070 Laptop (8 GB) -> hybrid via cross-vendor VRAM
        let mut future_apu = vec![
            adapter(0, "AMD Radeon(TM) 990M", VENDOR_ID_AMD, 0x1999, 4096),
            adapter(
                1,
                "NVIDIA GeForce RTX 4070 Laptop GPU",
                VENDOR_ID_NVIDIA,
                0x2860,
                8192,
            ),
        ];
        assert!(classify_adapters_and_hybrid(&mut future_apu));
        assert!(!future_apu[0].is_discrete);
        assert!(future_apu[1].is_discrete);

        // Intel Arc A770 discrete + Intel UHD 770 iGPU -> hybrid
        let mut intel_arc_hybrid = vec![
            adapter(0, "Intel(R) UHD Graphics 770", VENDOR_ID_INTEL, 0x4680, 128),
            adapter(
                1,
                "Intel(R) Arc(TM) A770 Graphics",
                VENDOR_ID_INTEL,
                0x56A0,
                16384,
            ),
        ];
        assert!(classify_adapters_and_hybrid(&mut intel_arc_hybrid));
        assert!(!intel_arc_hybrid[0].is_discrete);
        assert!(intel_arc_hybrid[1].is_discrete);

        // Integrated Meteor Lake Arc Graphics (128 MB) without discrete token -> iGPU
        let mut intel_igpu_arc = vec![
            adapter(0, "Intel(R) Arc(TM) Graphics", VENDOR_ID_INTEL, 0x7D55, 128),
            adapter(
                1,
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                VENDOR_ID_NVIDIA,
                0x28E0,
                8192,
            ),
        ];
        assert!(classify_adapters_and_hybrid(&mut intel_igpu_arc));
        assert!(!intel_igpu_arc[0].is_discrete);
        assert!(intel_igpu_arc[1].is_discrete);
    }

    #[test]
    fn parses_obs_helper_outputs_across_error_and_multi_adapter_cases() {
        // Multi-adapter NVENC output (adapter 0 iGPU, adapter 1 NVIDIA) with CRLF + BOM
        assert!(parse_nvenc_test_output(
            "\u{feff}[0]\r\nis_nvidia=false\r\n[1]\r\nis_nvidia=true\r\n"
        ));
        assert!(!parse_nvenc_test_output(
            "[error]\nstring=Failed\n[0]\nis_nvidia=true\n"
        ));

        // AMF error & supports_avc=false
        assert!(!parse_amf_test_output(
            "[0]\nis_amd=true\nsupports_avc=false\n"
        ));
        assert!(!parse_amf_test_output(
            "[error]\nstring=Failed to load amfrt64.dll\n"
        ));
        assert!(parse_amf_test_output(
            "[0]\nis_amd=false\n[1]\nis_amd=true\nsupports_avc=true\n"
        ));

        // QSV error & multi-adapter
        assert!(!parse_qsv_test_output("[0]\nis_intel=false\n"));
        assert!(!parse_qsv_test_output("[error]\nstring=No Intel GPU\n"));
        assert!(parse_qsv_test_output(
            "[0]\nis_intel=false\n[1]\nis_intel=true\nis_dgpu=true\n"
        ));
    }

    #[test]
    fn probes_obs_helper_binaries_priority_and_x264_and_power_saving_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let bin64 = tmp.path().join("bin").join("64bit");
        fs::create_dir_all(&bin64).unwrap();
        fs::write(bin64.join("obs64.exe"), b"").unwrap();
        fs::write(bin64.join("obs-nvenc-test.exe"), b"").unwrap();
        fs::write(bin64.join("obs-amf-test.exe"), b"").unwrap();
        fs::write(bin64.join("obs-qsv-test.exe"), b"").unwrap();

        // NVENC helper returns empty (outdated driver) -> falls through to AMF helper
        let mut env = MockGpuProbeEnv::new(vec![
            adapter(
                0,
                "AMD Radeon(TM) 780M Graphics",
                VENDOR_ID_AMD,
                0x15BF,
                4096,
            ),
            adapter(
                1,
                "NVIDIA GeForce RTX 4070 Laptop GPU",
                VENDOR_ID_NVIDIA,
                0x2860,
                8192,
            ),
        ]);
        env.helper_outputs
            .insert("obs-nvenc-test.exe".to_string(), Some(String::new()));
        env.helper_outputs.insert(
            "obs-amf-test.exe".to_string(),
            Some("[0]\nis_amd=true\nsupports_avc=true\n".to_string()),
        );
        env.gpu_preference = ObsGpuPreference::PowerSaving;

        let diag = probe_hardware_with_env(Some(tmp.path()), &env);
        assert!(diag.is_hybrid_laptop);
        assert_eq!(diag.selected_encoder, ObsEncoder::AmdAmfH264);
        assert_eq!(diag.selected_encoder_id, ObsEncoder::AmdAmfH264.as_obs_id());
        assert_eq!(diag.obs_gpu_preference, ObsGpuPreference::PowerSaving);
        assert!(
            diag.warning_message
                .as_deref()
                .unwrap_or("")
                .contains("节能"),
            "expected PowerSaving warning, got {:?}",
            diag.warning_message
        );

        // No adapters at all -> ObsX264 with CPU software warning
        let empty_env = MockGpuProbeEnv::new(Vec::new());
        let x264_diag = probe_hardware_with_env(None, &empty_env);
        assert_eq!(x264_diag.selected_encoder, ObsEncoder::ObsX264);
        assert_eq!(x264_diag.selected_encoder_id, "obs_x264");
        assert!(x264_diag
            .warning_message
            .as_deref()
            .unwrap_or("")
            .contains("CPU 软编"));
    }

    #[test]
    fn parses_gpu_preference_registry_values_and_validates_write_mode() {
        assert_eq!(
            parse_gpu_preference_value("GpuPreference=2;"),
            ObsGpuPreference::HighPerformance
        );
        assert_eq!(
            parse_gpu_preference_value("GpuPreference=1;"),
            ObsGpuPreference::PowerSaving
        );
        assert_eq!(
            parse_gpu_preference_value("GpuPreference=0;"),
            ObsGpuPreference::NotSet
        );
        assert_eq!(
            parse_gpu_preference_value(
                "SwapEffectUpgradeEnable=1;GpuPreference=2;AutoHDREnable=0;"
            ),
            ObsGpuPreference::HighPerformance
        );
        assert_eq!(
            parse_gpu_preference_value("GpuPreference=9;"),
            ObsGpuPreference::Unknown
        );
        assert_eq!(parse_gpu_preference_value(""), ObsGpuPreference::NotSet);

        let err = write_obs_gpu_preference(Path::new("obs64.exe"), "invalid_mode").unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
    }

    #[test]
    fn parses_alternative_cuda_fallback_markers_and_defaults_backward_compatibly() {
        let tmp = tempfile::tempdir().unwrap();
        let logs_dir = tmp.path().join("config").join("obs-studio").join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        fs::write(
            logs_dir.join("2026-12-29 14-00-00.txt"),
            concat!(
                "14:00:01.000: Loading up D3D11 on adapter Intel(R) UHD Graphics (CometLake) (0)\n",
                "14:00:04.000: [jim-nvenc] falling back to non-texture encoder\n",
            ),
        )
        .unwrap();

        let parsed = parse_latest_obs_log_gpu_info(tmp.path(), None);
        assert_eq!(
            parsed.d3d11_adapter.as_deref(),
            Some("Intel(R) UHD Graphics (CometLake)")
        );
        assert!(parsed.nvenc_cuda_fallback);

        // Backward-compatible empty JSON deserialization
        let diag: GpuDiagnostics = serde_json::from_str("{}").unwrap();
        assert_eq!(diag.selected_encoder, ObsEncoder::ObsX264);
        assert_eq!(diag.selected_encoder_id, "obs_x264");
        assert_eq!(diag.obs_gpu_preference, ObsGpuPreference::NotSet);
    }

    #[test]
    fn dxgi_com_vtable_slots_and_adapter_desc1_layout_match_win32_abi() {
        let ptr_size = std::mem::size_of::<usize>();
        assert_eq!(std::mem::offset_of!(IUnknownVtbl, release), 2 * ptr_size);
        assert_eq!(
            std::mem::offset_of!(IDxgiFactory1Vtbl, release),
            2 * ptr_size
        );
        assert_eq!(
            std::mem::offset_of!(IDxgiFactory1Vtbl, enum_adapters1),
            12 * ptr_size
        );
        assert_eq!(
            std::mem::offset_of!(IDxgiAdapter1Vtbl, release),
            2 * ptr_size
        );
        assert_eq!(
            std::mem::offset_of!(IDxgiAdapter1Vtbl, get_desc1),
            10 * ptr_size
        );

        assert_eq!(std::mem::offset_of!(DxgiAdapterDesc1, vendor_id), 256);
        assert_eq!(std::mem::offset_of!(DxgiAdapterDesc1, device_id), 260);
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(
                std::mem::offset_of!(DxgiAdapterDesc1, dedicated_video_memory),
                272
            );
            assert_eq!(std::mem::offset_of!(DxgiAdapterDesc1, adapter_luid), 296);
            assert_eq!(std::mem::offset_of!(DxgiAdapterDesc1, flags), 304);
            assert_eq!(std::mem::size_of::<DxgiAdapterDesc1>(), 312);
        }
    }
}
