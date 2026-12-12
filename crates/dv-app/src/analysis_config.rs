//! Port of `config/__init__.py`: environment-driven analysis settings, plus `global.yml` loading.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisSettings {
    pub input_dir: PathBuf,
    pub output_dir: PathBuf,
    pub baseline_file: PathBuf,
    pub current_file: PathBuf,
    pub max_workers: i64,
    pub request_timeout_seconds: f64,
    pub batch_size: i64,
    pub max_retries: i64,
    pub duplicate_percent: f64,
    pub statistical_outlier: f64,
    pub network_cluster_threshold: f64,
    pub response_time_warning_ms: f64,
    pub remove_fragments: bool,
    pub merge_metadata: bool,
    pub summary_dir: PathBuf,
    pub save_individual_results: bool,
    pub global_config_path: PathBuf,
}

/// Project root: `DV_PROJECT_ROOT` or two levels above this crate (the repository root).
pub fn project_root() -> PathBuf {
    std::env::var_os("DV_PROJECT_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."))
}

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

fn env_str(get: Lookup, name: &str, default: &str) -> String {
    match get(name) {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => default.to_string(),
    }
}

fn env_num<T: std::str::FromStr>(
    get: Lookup,
    name: &str,
    default: T,
    kind: &str,
) -> Result<T, String> {
    match get(name) {
        Some(v) if !v.is_empty() => v
            .parse::<T>()
            .map_err(|_| format!("Environment variable {name} must be {kind}.")),
        _ => Ok(default),
    }
}

fn env_bool(get: Lookup, name: &str, default: bool) -> Result<bool, String> {
    match get(name) {
        None => Ok(default),
        Some(v) => match v.trim().to_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => Ok(true),
            "0" | "false" | "f" | "no" | "n" | "off" => Ok(false),
            _ => Err(format!("Environment variable {name} must be a boolean.")),
        },
    }
}

fn resolve(root: &Path, value: &str) -> PathBuf {
    let p = if let Some(rest) = value.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| value.into())
    } else {
        PathBuf::from(value)
    };
    if p.is_absolute() {
        p
    } else {
        root.join(p)
    }
}

impl AnalysisSettings {
    pub fn from_lookup(root: &Path, get: Lookup) -> Result<Self, String> {
        Ok(Self {
            input_dir: resolve(root, &env_str(get, "ANALYSIS_INPUT_DIR", "data/input")),
            output_dir: resolve(root, &env_str(get, "ANALYSIS_OUTPUT_DIR", "data/output")),
            baseline_file: resolve(
                root,
                &env_str(get, "ANALYSIS_BASELINE_FILE", "data/input/site_01.jsonl"),
            ),
            current_file: resolve(
                root,
                &env_str(get, "ANALYSIS_CURRENT_FILE", "data/input/site_02.jsonl"),
            ),
            max_workers: env_num(get, "ANALYSIS_MAX_WORKERS", 6, "an integer")?,
            request_timeout_seconds: env_num(
                get,
                "ANALYSIS_REQUEST_TIMEOUT_SECONDS",
                30.0,
                "a float",
            )?,
            batch_size: env_num(get, "ANALYSIS_BATCH_SIZE", 1000, "an integer")?,
            max_retries: env_num(get, "ANALYSIS_MAX_RETRIES", 3, "an integer")?,
            duplicate_percent: env_num(get, "ANALYSIS_DUPLICATE_PERCENT", 60.0, "a float")?,
            statistical_outlier: env_num(get, "ANALYSIS_STATISTICAL_OUTLIER", 3.0, "a float")?,
            network_cluster_threshold: env_num(
                get,
                "ANALYSIS_NETWORK_CLUSTER_THRESHOLD",
                0.5,
                "a float",
            )?,
            response_time_warning_ms: env_num(
                get,
                "ANALYSIS_RESPONSE_TIME_WARNING_MS",
                2000.0,
                "a float",
            )?,
            remove_fragments: env_bool(get, "ANALYSIS_REMOVE_FRAGMENTS", true)?,
            merge_metadata: env_bool(get, "ANALYSIS_MERGE_METADATA", true)?,
            summary_dir: resolve(root, &env_str(get, "ANALYSIS_SUMMARY_DIR", "SUMMARY")),
            save_individual_results: env_bool(get, "ANALYSIS_SAVE_INDIVIDUAL_RESULTS", true)?,
            global_config_path: resolve(
                root,
                &env_str(get, "ANALYSIS_GLOBAL_CONFIG", "global.yml"),
            ),
        })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(&project_root(), &|k| std::env::var(k).ok())
    }
}

/// Load `global.yml` (or any YAML file) as a JSON value.
pub fn load_global_config(path: &Path) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_yaml::from_str::<serde_json::Value>(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let root = Path::new("/proj");
        let s = AnalysisSettings::from_lookup(root, &|_| None).unwrap();
        assert_eq!(s.input_dir, root.join("data/input"));
        assert_eq!(s.max_workers, 6);
        assert!(s.remove_fragments);
        let env = |k: &str| match k {
            "ANALYSIS_MAX_WORKERS" => Some("2".to_string()),
            "ANALYSIS_REMOVE_FRAGMENTS" => Some("off".to_string()),
            "ANALYSIS_SUMMARY_DIR" => Some("  ".to_string()),
            _ => None,
        };
        let s = AnalysisSettings::from_lookup(root, &env).unwrap();
        assert_eq!(s.max_workers, 2);
        assert!(!s.remove_fragments);
        assert_eq!(s.summary_dir, root.join("SUMMARY"));
        let bad = |k: &str| (k == "ANALYSIS_BATCH_SIZE").then(|| "x".to_string());
        assert!(AnalysisSettings::from_lookup(root, &bad).is_err());
    }

    #[test]
    fn loads_repo_global_yml() {
        let p = project_root().join("global.yml");
        if !p.exists() {
            return;
        }
        let v = load_global_config(&p).unwrap();
        assert_eq!(v["statistical"]["outlier_threshold"], 3.0);
        assert_eq!(v["performance"]["max_workers"], 6);
    }
}
