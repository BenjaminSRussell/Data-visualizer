//! Port of `analysis/pipeline/master_pipeline.py`.

use crate::analyzers::{
    network_analyzer, semantic_path_analyzer, statistical_analyzer, subdomain_analyzer,
    url_component_parser,
};
use crate::config::Settings;
use crate::load_urls::py_type_name;
use crate::pathway_mapper;
use crate::pattern_recognition::PatternRecognizer;
use crate::url_normalizer::URLNormalizer;
use crate::util::{commas, truthy};
use anyhow::Result;
use chrono::Local;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

pub type AnalyzerFn = fn(&[Value]) -> Result<Value>;

/// `ANALYZERS` registry.
pub fn analyzers() -> Vec<(&'static str, AnalyzerFn)> {
    vec![
        ("statistical", statistical_analyzer::execute),
        ("network", network_analyzer::execute),
        ("semantic_path", semantic_path_analyzer::execute),
        ("pathway", pathway_mapper::execute),
        ("subdomain", subdomain_analyzer::execute),
        ("url_components", url_component_parser::execute),
    ]
}

/// Minimal file logger mirroring `"%(asctime)s [%(levelname)s] %(message)s"`.
pub struct PipelineLogger {
    file: Mutex<Option<std::fs::File>>,
}

impl PipelineLogger {
    fn new(path: &Path) -> Self {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok();
        Self {
            file: Mutex::new(f),
        }
    }
    fn log(&self, level: &str, msg: &str) {
        if let Ok(mut g) = self.file.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(
                    f,
                    "{} [{}] {}",
                    Local::now().format("%Y-%m-%d %H:%M:%S,%3f"),
                    level,
                    msg
                );
            }
        }
    }
    pub fn info(&self, msg: &str) {
        self.log("INFO", msg);
    }
    pub fn warning(&self, msg: &str) {
        self.log("WARNING", msg);
    }
    pub fn error(&self, msg: &str) {
        self.log("ERROR", msg);
    }
}

pub struct MasterPipeline {
    pub settings: Settings,
    pub config_path: PathBuf,
    pub config: Value,
    pub input_path: PathBuf,
    pub input_file: String,
    pub output_dir: PathBuf,
    pub data: Vec<Value>,
    pub normalized_data: Vec<Value>,
    pub results: Map<String, Value>,
    pub execution_times: Map<String, Value>,
    pub logger: PipelineLogger,
}

fn deep_merge(base: &Value, over: &Value) -> Value {
    let (Value::Object(b), Value::Object(o)) = (base, over) else {
        return over.clone();
    };
    let mut r = b.clone();
    for (k, v) in o {
        let merged = match (r.get(k), v) {
            (Some(Value::Object(_)), Value::Object(_)) => deep_merge(&r[k], v),
            _ => v.clone(),
        };
        r.insert(k.clone(), merged);
    }
    Value::Object(r)
}

impl MasterPipeline {
    pub fn new(
        input_file: &str,
        output_dir: Option<&str>,
        config_path: Option<&str>,
        settings: Option<Settings>,
    ) -> Result<Self> {
        let settings = match settings {
            Some(s) => s,
            None => Settings::from_env()?,
        };
        let config_path =
            config_path.map_or_else(|| settings.global_config_path.clone(), PathBuf::from);
        let out = output_dir.map_or_else(|| settings.data.output_dir.clone(), PathBuf::from);
        std::fs::create_dir_all(&out)?;
        let log_dir = out.join("logs");
        std::fs::create_dir_all(&log_dir)?;
        let logger = PipelineLogger::new(&log_dir.join("master_pipeline.log"));
        let mut p = Self {
            config: Value::Null,
            input_path: PathBuf::from(input_file),
            input_file: PathBuf::from(input_file).to_string_lossy().into_owned(),
            output_dir: out,
            data: vec![],
            normalized_data: vec![],
            results: Map::new(),
            execution_times: Map::new(),
            logger,
            config_path: config_path.clone(),
            settings,
        };
        p.config = p.load_config(&config_path);
        Ok(p)
    }

    fn default_config(&self) -> Value {
        json!({
            "data": {"output_dir": self.settings.data.output_dir.to_string_lossy()},
            "analysis": {"types": {
                "basic": {"enabled": true, "analyzers": ["statistical", "network", "semantic_path", "pathway"]},
                "enhanced": {"enabled": true, "analyzers": ["subdomain", "url_components"]},
                "mlx": {"enabled": false},
            }},
            "performance": {"max_workers": self.settings.performance.max_workers},
            "output": {
                "save_individual_results": self.settings.output.save_individual_results,
                "summary_dir": self.settings.output.summary_dir.to_string_lossy(),
            },
            "normalization": {
                "remove_fragments": self.settings.normalization.remove_fragments,
                "merge_metadata": self.settings.normalization.merge_metadata,
            },
            "mlx": {"embedding_dim": 128, "training_epochs": 3, "window_size": 3, "temporal_window_minutes": 5},
        })
    }

    fn load_config(&self, path: &Path) -> Value {
        if !path.exists() {
            self.logger.warning(&format!(
                "Config file {} not found. Using defaults.",
                path.display()
            ));
            return self.default_config();
        }
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                self.logger.error(&format!(
                    "Unable to read {}: {e}. Using defaults.",
                    path.display()
                ));
                return self.default_config();
            }
        };
        match serde_yaml::from_str::<Value>(&text) {
            Ok(Value::Null) => deep_merge(&self.default_config(), &json!({})),
            Ok(loaded) => deep_merge(&self.default_config(), &loaded),
            Err(e) => {
                self.logger.error(&format!(
                    "Invalid YAML in {}: {e}. Using defaults.",
                    path.display()
                ));
                self.default_config()
            }
        }
    }

    fn analysis_config(&self, tier: &str) -> Value {
        self.config
            .pointer(&format!("/analysis/types/{tier}"))
            .filter(|v| truthy(v))
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    pub fn load_data(&mut self) -> bool {
        self.logger
            .info(&format!("Loading data from {}", self.input_file));
        if !self.input_path.exists() {
            self.logger
                .error(&format!("Input file {} not found.", self.input_file));
            return false;
        }
        let text = match std::fs::read_to_string(&self.input_path) {
            Ok(t) => t,
            Err(e) => {
                self.logger
                    .error(&format!("Failed to read {}: {e}", self.input_file));
                return false;
            }
        };
        for (i, line) in text.lines().enumerate() {
            let entry = line.trim();
            if entry.is_empty() {
                continue;
            }
            let record: Value = match serde_json::from_str(entry) {
                Ok(v) => v,
                Err(e) => {
                    self.logger.warning(&format!(
                        "Line {} is not valid JSON: {}",
                        i + 1,
                        crate::pyjson::message(entry, &e)
                    ));
                    continue;
                }
            };
            if let Some(n) = self.normalize_record(record, i + 1) {
                self.data.push(n);
            }
        }
        self.logger
            .info(&format!("Loaded {} URLs", commas(self.data.len() as i64)));
        true
    }

    fn normalize_record(&self, record: Value, line_num: usize) -> Option<Value> {
        match &record {
            Value::Object(o) => {
                if o.get("url").is_some_and(truthy) {
                    Some(record)
                } else {
                    self.logger
                        .warning(&format!("Line {line_num} missing 'url' field."));
                    None
                }
            }
            Value::String(s) if !s.is_empty() => Some(json!({"url": s})),
            other => {
                self.logger.warning(&format!(
                    "Line {line_num} has unsupported payload type: {}",
                    py_type_name(other)
                ));
                None
            }
        }
    }

    fn select_analyzers(&self, names: &[String]) -> Vec<(String, AnalyzerFn)> {
        let reg = analyzers();
        let mut sel = Vec::new();
        for n in names {
            match reg.iter().find(|(k, _)| k == n) {
                Some((_, f)) => sel.push((n.clone(), *f)),
                None => self
                    .logger
                    .warning(&format!("Analyzer {n} is not registered.")),
            }
        }
        sel
    }

    pub fn run_analyzer(&self, name: &str, func: AnalyzerFn, data: &[Value]) -> (Value, f64) {
        self.logger.info(&format!("Running analyzer: {name}"));
        let start = Instant::now();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| func(data)));
        match outcome {
            Ok(Ok(r)) => {
                let el = start.elapsed().as_secs_f64();
                self.logger
                    .info(&format!("Analyzer {name} completed in {el:.2}s"));
                (r, el)
            }
            Ok(Err(e)) => {
                self.logger.error(&format!("Analyzer {name} failed: {e}"));
                (json!({"error": e.to_string()}), 0.0)
            }
            Err(_) => {
                self.logger.error(&format!("Analyzer {name} panicked"));
                (json!({"error": "analyzer panicked"}), 0.0)
            }
        }
    }

    fn tier_analyzers(&self, tier: &str) -> Vec<String> {
        self.analysis_config(tier)
            .get("analyzers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn run_tier(&mut self, tier: &str) {
        let cfg = self.analysis_config(tier);
        if cfg.get("enabled").is_some_and(|v| !truthy(v)) {
            return;
        }
        let selected = self.select_analyzers(&self.tier_analyzers(tier));
        if selected.is_empty() {
            self.logger.info(&format!(
                "{} analysis skipped because no analyzers are configured.",
                crate::util::title(tier)
            ));
            return;
        }
        self.logger.info(&format!("Starting {tier} analysis"));
        self.run_analyzers(selected, tier);
    }

    pub fn run_basic_analysis(&mut self) {
        self.run_tier("basic");
    }
    pub fn run_enhanced_analysis(&mut self) {
        self.run_tier("enhanced");
    }

    pub fn run_mlx_analysis(&mut self) -> Result<()> {
        if !self
            .analysis_config("mlx")
            .get("enabled")
            .is_some_and(truthy)
        {
            return Ok(());
        }
        self.logger.info("Starting pattern recognition analysis");
        let norm = self
            .config
            .get("normalization")
            .cloned()
            .unwrap_or(json!({}));
        let remove_fragments = norm
            .get("remove_fragments")
            .and_then(Value::as_bool)
            .unwrap_or(self.settings.normalization.remove_fragments);
        let merge_metadata = norm
            .get("merge_metadata")
            .and_then(Value::as_bool)
            .unwrap_or(self.settings.normalization.merge_metadata);
        let mut normalizer = URLNormalizer::new();
        self.logger.info("Normalizing URLs");
        let start = Instant::now();
        self.normalized_data =
            normalizer.normalize_batch(&self.data, remove_fragments, merge_metadata)?;
        self.results
            .insert("normalization".into(), normalizer.get_stats());
        self.execution_times
            .insert("normalization".into(), start.elapsed().as_secs_f64().into());
        self.logger.info("Analyzing URL patterns");
        let start = Instant::now();
        let patterns = PatternRecognizer::new().analyze_patterns(&self.normalized_data)?;
        self.results.insert("patterns".into(), patterns);
        self.execution_times.insert(
            "pattern_recognition".into(),
            start.elapsed().as_secs_f64().into(),
        );
        Ok(())
    }

    fn run_analyzers(&mut self, selected: Vec<(String, AnalyzerFn)>, analysis_type: &str) {
        let max_workers = self
            .config
            .pointer("/performance/max_workers")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .unwrap_or(self.settings.performance.max_workers)
            .max(1) as usize;
        let me: &Self = self;
        let mut outputs: Vec<(String, Value, f64)> = Vec::new();
        for chunk in selected.chunks(max_workers) {
            let results: Vec<(String, Value, f64)> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|(name, f)| {
                        let data = &me.data;
                        s.spawn(move || {
                            let (r, t) = me.run_analyzer(name, *f, data);
                            (name.clone(), r, t)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("analyzer thread"))
                    .collect()
            });
            outputs.extend(results);
        }
        for (name, result, elapsed) in outputs {
            self.results
                .insert(format!("{analysis_type}_{name}"), result);
            self.execution_times
                .insert(format!("{analysis_type}_{name}"), elapsed.into());
        }
    }

    pub fn execute(&mut self) -> Result<Option<&Map<String, Value>>> {
        self.logger.info("Starting master analysis pipeline");
        self.logger
            .info(&format!("Input file: {}", self.input_file));
        self.logger
            .info(&format!("Output directory: {}", self.output_dir.display()));
        if !self.load_data() {
            return Ok(None);
        }
        let start = Instant::now();
        self.run_basic_analysis();
        self.run_enhanced_analysis();
        self.run_mlx_analysis()?;
        let total = start.elapsed().as_secs_f64();
        self.results.insert(
            "metadata".into(),
            json!({
                "input_file": self.input_file,
                "total_urls": self.data.len(),
                "analysis_timestamp": Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string(),
                "total_execution_time": total,
                "execution_times": self.execution_times,
                "config": self.config,
            }),
        );
        Ok(Some(&self.results))
    }

    pub fn save_results(&self, subdir: &str) -> Result<()> {
        let out = if subdir.is_empty() {
            self.output_dir.clone()
        } else {
            self.output_dir.join(subdir)
        };
        std::fs::create_dir_all(&out)?;
        self.logger
            .info(&format!("Saving results to {}", out.display()));
        let f = out.join("analysis_results.json");
        std::fs::write(&f, serde_json::to_string_pretty(&self.results)?)?;
        self.logger
            .info(&format!("Full results written to {}", f.display()));
        let save_individual = self
            .config
            .pointer("/output/save_individual_results")
            .and_then(Value::as_bool)
            .unwrap_or(self.settings.output.save_individual_results);
        if save_individual {
            for (k, v) in &self.results {
                if k == "metadata" || k == "insights" {
                    continue;
                }
                std::fs::write(
                    out.join(format!("{k}_results.json")),
                    serde_json::to_string_pretty(v)?,
                )?;
            }
        }
        self.save_summary_report(&out)
    }

    fn save_summary_report(&self, out: &Path) -> Result<()> {
        let mut s = String::new();
        s += &format!(
            "{}\nURL ANALYSIS REPORT\n{}\n\n",
            "=".repeat(80),
            "=".repeat(80)
        );
        let meta = self.results.get("metadata").cloned().unwrap_or(json!({}));
        s += &format!(
            "Input File: {}\n",
            meta.get("input_file")
                .and_then(Value::as_str)
                .unwrap_or("N/A")
        );
        s += &format!(
            "Total URLs: {}\n",
            commas(meta.get("total_urls").and_then(Value::as_i64).unwrap_or(0))
        );
        s += &format!(
            "Analysis Date: {}\n",
            meta.get("analysis_timestamp")
                .and_then(Value::as_str)
                .unwrap_or("N/A")
        );
        s += &format!(
            "Execution Time: {:.2}s\n\n",
            meta.get("total_execution_time")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
        );
        for (k, v) in &self.results {
            if k == "metadata"
                || k == "insights"
                || !v.is_object()
                || v.get("error").is_some_and(truthy)
            {
                continue;
            }
            s += &format!(
                "\n{}\n{}\nAnalysis completed successfully\n",
                k.to_uppercase(),
                "-".repeat(80)
            );
        }
        std::fs::write(out.join("analysis_report.txt"), s)?;
        self.logger.info(&format!(
            "Summary report written to {}",
            out.join("analysis_report.txt").display()
        ));
        Ok(())
    }

    pub fn format_summary(&self) -> String {
        let meta = self.results.get("metadata").cloned().unwrap_or(json!({}));
        let mut lines = vec![
            "Analysis Summary".to_string(),
            format!(
                "Input File: {}",
                meta.get("input_file")
                    .and_then(Value::as_str)
                    .unwrap_or("N/A")
            ),
            format!(
                "Total URLs Analyzed: {}",
                commas(meta.get("total_urls").and_then(Value::as_i64).unwrap_or(0))
            ),
            format!(
                "Total Execution Time: {:.2}s",
                meta.get("total_execution_time")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
            ),
            String::new(),
            "Completed Analyses:".to_string(),
        ];
        for (k, v) in &self.results {
            if k == "metadata" || k == "insights" {
                continue;
            }
            let status = if v.is_object() && v.get("error").is_some_and(truthy) {
                "ERROR"
            } else {
                "OK"
            };
            lines.push(format!("- {k}: {status}"));
        }
        lines.join("\n").trim().to_string()
    }

    pub fn write_summary(&self, destination: Option<&Path>) -> Result<PathBuf> {
        let text = self.format_summary();
        let dest = match destination {
            None => {
                let v = self
                    .config
                    .pointer("/output/summary_dir")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| {
                        self.settings
                            .output
                            .summary_dir
                            .to_string_lossy()
                            .into_owned()
                    });
                let mut dir = PathBuf::from(v);
                if !dir.is_absolute() {
                    dir = self.output_dir.join(dir);
                }
                std::fs::create_dir_all(&dir)?;
                dir.join("pipeline_summary.txt")
            }
            Some(d) => {
                if let Some(p) = d.parent() {
                    std::fs::create_dir_all(p)?;
                }
                d.to_path_buf()
            }
        };
        std::fs::write(&dest, format!("{text}\n"))?;
        self.logger
            .info(&format!("Pipeline summary saved to {}", dest.display()));
        Ok(dest)
    }
}

/// `main()` of `master_pipeline.py`; returns the exit code.
pub fn run_main(
    input_file: &str,
    output_dir: Option<&str>,
    config_path: Option<&str>,
) -> Result<i32> {
    let mut p = MasterPipeline::new(input_file, output_dir, config_path, None)?;
    let ok = p.execute()?.is_some();
    if ok {
        p.save_results("")?;
        let sp = p.write_summary(None)?;
        p.logger.info(&format!(
            "Analysis complete. Results saved to {}",
            p.output_dir.display()
        ));
        p.logger
            .info(&format!("Summary available at {}", sp.display()));
        Ok(0)
    } else {
        p.logger.error("Analysis failed.");
        Ok(1)
    }
}
