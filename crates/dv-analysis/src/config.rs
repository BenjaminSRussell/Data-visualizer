//! Port of `config/__init__.py` (environment-driven settings).

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

/// `PROJECT_ROOT`: `DV_PROJECT_ROOT` if set, otherwise the current directory.
pub fn project_root() -> PathBuf {
    std::env::var_os("DV_PROJECT_ROOT")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_path(value: &str) -> PathBuf {
    let mut p = PathBuf::from(value);
    if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            p = Path::new(&home).join(rest);
        }
    }
    if p.is_absolute() {
        p
    } else {
        project_root().join(p)
    }
}

fn env_str(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => default.to_string(),
    }
}

fn env_int(name: &str, default: i64) -> Result<i64> {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Environment variable {name} must be an integer.")),
        _ => Ok(default),
    }
}

fn env_float(name: &str, default: f64) -> Result<f64> {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Environment variable {name} must be a float.")),
        _ => Ok(default),
    }
}

fn env_bool(name: &str, default: bool) -> Result<bool> {
    match std::env::var(name) {
        Err(_) => Ok(default),
        Ok(v) => match v.trim().to_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => Ok(true),
            "0" | "false" | "f" | "no" | "n" | "off" => Ok(false),
            _ => bail!("Environment variable {name} must be a boolean."),
        },
    }
}

#[derive(Debug, Clone)]
pub struct DataSettings {
    pub input_dir: PathBuf,
    pub output_dir: PathBuf,
}
#[derive(Debug, Clone)]
pub struct PerformanceSettings {
    pub max_workers: i64,
    pub request_timeout_seconds: f64,
    pub batch_size: i64,
}
#[derive(Debug, Clone)]
pub struct ThresholdSettings {
    pub duplicate_percent: f64,
    pub statistical_outlier: f64,
    pub network_cluster_threshold: f64,
    pub response_time_warning_ms: f64,
}
#[derive(Debug, Clone)]
pub struct NormalizationSettings {
    pub remove_fragments: bool,
    pub merge_metadata: bool,
}
#[derive(Debug, Clone)]
pub struct OutputSettings {
    pub summary_dir: PathBuf,
    pub save_individual_results: bool,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub data: DataSettings,
    pub baseline_file: PathBuf,
    pub current_file: PathBuf,
    pub performance: PerformanceSettings,
    pub max_retries: i64,
    pub thresholds: ThresholdSettings,
    pub normalization: NormalizationSettings,
    pub output: OutputSettings,
    pub global_config_path: PathBuf,
}

impl Settings {
    /// `get_settings()`: defaults plus `ANALYSIS_*` environment overrides.
    pub fn from_env() -> Result<Self> {
        Ok(Settings {
            data: DataSettings {
                input_dir: resolve_path(&env_str("ANALYSIS_INPUT_DIR", "data/input")),
                output_dir: resolve_path(&env_str("ANALYSIS_OUTPUT_DIR", "data/output")),
            },
            baseline_file: resolve_path(&env_str(
                "ANALYSIS_BASELINE_FILE",
                "data/input/site_01.jsonl",
            )),
            current_file: resolve_path(&env_str(
                "ANALYSIS_CURRENT_FILE",
                "data/input/site_02.jsonl",
            )),
            performance: PerformanceSettings {
                max_workers: env_int("ANALYSIS_MAX_WORKERS", 6)?,
                request_timeout_seconds: env_float("ANALYSIS_REQUEST_TIMEOUT_SECONDS", 30.0)?,
                batch_size: env_int("ANALYSIS_BATCH_SIZE", 1000)?,
            },
            max_retries: env_int("ANALYSIS_MAX_RETRIES", 3)?,
            thresholds: ThresholdSettings {
                duplicate_percent: env_float("ANALYSIS_DUPLICATE_PERCENT", 60.0)?,
                statistical_outlier: env_float("ANALYSIS_STATISTICAL_OUTLIER", 3.0)?,
                network_cluster_threshold: env_float("ANALYSIS_NETWORK_CLUSTER_THRESHOLD", 0.5)?,
                response_time_warning_ms: env_float("ANALYSIS_RESPONSE_TIME_WARNING_MS", 2000.0)?,
            },
            normalization: NormalizationSettings {
                remove_fragments: env_bool("ANALYSIS_REMOVE_FRAGMENTS", true)?,
                merge_metadata: env_bool("ANALYSIS_MERGE_METADATA", true)?,
            },
            output: OutputSettings {
                summary_dir: resolve_path(&env_str("ANALYSIS_SUMMARY_DIR", "SUMMARY")),
                save_individual_results: env_bool("ANALYSIS_SAVE_INDIVIDUAL_RESULTS", true)?,
            },
            global_config_path: resolve_path(&env_str("ANALYSIS_GLOBAL_CONFIG", "global.yml")),
        })
    }
}

/// Python-`Path.resolve()`-like absolute path without the Windows verbatim prefix.
pub fn resolve(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    match std::fs::canonicalize(&abs) {
        Ok(c) => {
            let s = c.to_string_lossy().into_owned();
            PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
        }
        Err(_) => abs,
    }
}
