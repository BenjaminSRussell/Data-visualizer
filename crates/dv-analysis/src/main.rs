//! `dv-analysis` command line: Rust port of the analysis-driving parts of `manage.py`
//! (typer) plus the `scripts/` helpers.

use anyhow::Result;
use clap::{Parser, Subcommand};
use dv_analysis::config::{project_root, Settings};
use dv_analysis::{
    data_validator, load_urls, master_pipeline, scripts, summary_aggregator, url_normalizer,
};
use std::io::{BufRead, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "dv-analysis",
    version,
    about = "Data visualizer analysis CLI (Rust port of manage.py + analysis/ + scripts/)"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run analysis pipeline (manage.py analyze)
    Analyze {
        #[arg(short, long, default_value = "data/input/site_02.jsonl")]
        input: PathBuf,
        #[arg(short, long, default_value = "data/output")]
        output: PathBuf,
        /// basic|enhanced|mlx|all
        #[arg(short = 't', long = "type", default_value = "all")]
        analysis_type: String,
        #[arg(long)]
        skip_validation: bool,
    },
    /// Validate JSONL data (manage.py validate)
    Validate {
        input_path: PathBuf,
        #[arg(long)]
        strict: bool,
    },
    /// Clear analysis artifacts (manage.py flush)
    Flush {
        /// Do not remove output directories
        #[arg(long)]
        no_outputs: bool,
        /// Delete database file
        #[arg(long)]
        database: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Generate aggregated summary (manage.py summary)
    Summary {
        #[arg(short, long, default_value = "data/output")]
        output: PathBuf,
    },
    /// Run the master pipeline directly (analysis/pipeline/master_pipeline.py)
    Pipeline {
        input_file: String,
        output_dir: Option<String>,
        config_path: Option<String>,
    },
    /// Run a single analyzer and print its JSON result
    RunAnalyzer { name: String, input: PathBuf },
    /// Normalize a JSONL file (analysis/url_normalizer.py)
    Normalize {
        input: String,
        output: String,
        #[arg(long)]
        keep_fragments: bool,
    },
    /// Load/validate URL lists (analysis/load_urls.py)
    LoadUrls {
        file: String,
        #[arg(long)]
        validate: bool,
    },
    /// Fetch a URL with retry/timeout controls (analysis/fetch_content.py); prints JSON
    FetchContent {
        url: String,
        /// Request timeout in seconds (default: ANALYSIS_REQUEST_TIMEOUT_SECONDS / 30)
        #[arg(long)]
        timeout: Option<f64>,
        /// Max attempts (default: ANALYSIS_MAX_RETRIES / 3)
        #[arg(long)]
        max_retries: Option<i64>,
        /// Extra request header, `Name: value` (repeatable)
        #[arg(long = "header", short = 'H')]
        headers: Vec<String>,
    },
    /// scripts/check_no_emoji.py
    CheckNoEmoji { paths: Vec<String> },
    /// scripts/check_quality.py
    CheckQuality {
        #[arg(default_value = "crawl_results.jsonl")]
        data_file: String,
    },
    /// scripts/cleanup_cache.py
    CleanupCache {
        #[arg(long)]
        execute: bool,
        #[arg(long, default_value_t = 30)]
        keep_days: i64,
    },
    /// scripts/find_duplicates.py
    FindDuplicates {
        #[arg(default_value = "crawl_results.jsonl")]
        data_file: String,
        #[arg(long)]
        by_fragment: bool,
        #[arg(long)]
        by_params: bool,
    },
    /// scripts/save_metrics.py
    SaveMetrics {
        run_id: Option<String>,
        #[arg(long, num_args = 0..)]
        metadata: Vec<String>,
        #[arg(long, default_value = "output/summary.json")]
        results_file: String,
    },
    /// scripts/view_trends.py
    ViewTrends {
        #[arg(long)]
        list: bool,
        #[arg(long, num_args = 2, value_names = ["ID1", "ID2"])]
        compare: Option<Vec<String>>,
        #[arg(long)]
        metric: Option<String>,
    },
}

fn analyze(input: PathBuf, output: PathBuf, ty: &str, skip_validation: bool) -> Result<i32> {
    if !input.exists() {
        eprintln!("Input file not found: {}", input.display());
        return Ok(2);
    }
    let settings = Settings::from_env()?;
    if !skip_validation {
        let rc = data_validator::run_cli(&input, false, &settings)?;
        if rc != 0 {
            eprintln!("Validation failed for {}.", input.display());
            return Ok(rc);
        }
        println!("Validation finished for {}.", input.display());
    }
    let types: Vec<&str> = if ty == "all" {
        vec!["basic", "enhanced", "mlx"]
    } else {
        vec![ty]
    };
    for t in types {
        let dir = output.join(t);
        std::fs::create_dir_all(&dir)?;
        println!("Running pipeline: {t}");
        let rc = master_pipeline::run_main(
            &input.to_string_lossy(),
            Some(&dir.to_string_lossy()),
            Some("global.yml"),
        )?;
        if rc != 0 {
            eprintln!("Analysis failed.");
            return Ok(rc);
        }
        println!("Analysis complete: {}/", dir.display());
    }
    println!("Generating summary...");
    let rc = summary_aggregator::run(&output.to_string_lossy(), false)?;
    if rc == 0 {
        println!("Summary saved to {}/SUMMARY/", output.display());
    } else {
        eprintln!("Summary generation failed.");
    }
    Ok(0)
}

fn flush(no_outputs: bool, database: bool, yes: bool) -> Result<i32> {
    let root = project_root();
    let output_root = root.join("data").join("output");
    let legacy = [
        root.join("analysis").join("results"),
        root.join("analysis").join("enhanced_results"),
    ];
    let db = root.join("url_analyzer.db");
    if !yes {
        print!("Remove generated data? [y/N]: ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("Cancelled");
            return Ok(0);
        }
    }
    if !no_outputs {
        if output_root.exists() {
            std::fs::remove_dir_all(&output_root)?;
            println!("Removed {}", output_root.display());
        } else {
            println!("{} not found", output_root.display());
        }
        std::fs::create_dir_all(&output_root)?;
        for sub in ["basic", "enhanced", "mlx", "SUMMARY", "logs", "cache"] {
            std::fs::create_dir_all(output_root.join(sub))?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(output_root.join(sub).join(".gitkeep"))?;
        }
        for l in &legacy {
            if l.exists() {
                std::fs::remove_dir_all(l)?;
                println!("Removed {}", l.display());
            } else {
                println!("{} not found", l.display());
            }
        }
    }
    if database {
        if db.exists() {
            std::fs::remove_file(&db)?;
            println!("Deleted {}", db.display());
        } else {
            println!("{} not found", db.display());
        }
    }
    println!("Flush complete");
    Ok(0)
}

fn run_analyzer(name: &str, input: &std::path::Path) -> Result<i32> {
    let data = load_urls::execute(&input.to_string_lossy());
    let reg = master_pipeline::analyzers();
    let Some((_, f)) = reg.iter().find(|(n, _)| *n == name) else {
        eprintln!(
            "Unknown analyzer {name}; choose one of: {}",
            reg.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
        );
        return Ok(2);
    };
    println!("{}", serde_json::to_string_pretty(&f(&data)?)?);
    Ok(0)
}

fn real_main() -> Result<i32> {
    let cli = Cli::parse();
    match cli.command {
        Cmd::Analyze {
            input,
            output,
            analysis_type,
            skip_validation,
        } => analyze(input, output, &analysis_type, skip_validation),
        Cmd::Validate { input_path, strict } => {
            data_validator::run_cli(&input_path, strict, &Settings::from_env()?)
        }
        Cmd::Flush {
            no_outputs,
            database,
            yes,
        } => flush(no_outputs, database, yes),
        Cmd::Summary { output } => summary_aggregator::run(&output.to_string_lossy(), true),
        Cmd::Pipeline {
            input_file,
            output_dir,
            config_path,
        } => master_pipeline::run_main(&input_file, output_dir.as_deref(), config_path.as_deref()),
        Cmd::RunAnalyzer { name, input } => run_analyzer(&name, &input),
        Cmd::Normalize {
            input,
            output,
            keep_fragments,
        } => {
            url_normalizer::normalize_jsonl_file(&input, &output, !keep_fragments)?;
            Ok(0)
        }
        Cmd::LoadUrls { file, validate } => {
            if validate {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&load_urls::validate(&file))?
                );
            } else {
                let urls = load_urls::execute(&file);
                println!("Loaded {} URLs from {file}", urls.len());
            }
            Ok(0)
        }
        Cmd::FetchContent {
            url,
            timeout,
            max_retries,
            headers,
        } => {
            let settings = Settings::from_env()?;
            let mut map = indexmap::IndexMap::new();
            for h in &headers {
                let (k, v) = h
                    .split_once(':')
                    .ok_or_else(|| anyhow::anyhow!("header must be `Name: value`: {h}"))?;
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
            let r = dv_analysis::fetch_content::execute(
                &url,
                timeout.unwrap_or(settings.performance.request_timeout_seconds),
                max_retries.unwrap_or(settings.max_retries),
                Some(&map),
            )?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(if r.error.is_none() { 0 } else { 1 })
        }
        Cmd::CheckNoEmoji { paths } => {
            let (rc, lines) = scripts::check_no_emoji(&paths);
            for l in lines {
                println!("{l}");
            }
            Ok(rc)
        }
        Cmd::CheckQuality { data_file } => scripts::check_quality(&data_file),
        Cmd::CleanupCache { execute, keep_days } => scripts::cleanup_cache(execute, keep_days),
        Cmd::FindDuplicates {
            data_file,
            by_fragment,
            by_params,
        } => scripts::find_duplicates(&data_file, by_fragment, by_params),
        Cmd::SaveMetrics {
            run_id,
            metadata,
            results_file,
        } => scripts::save_metrics(run_id.as_deref(), &metadata, &results_file),
        Cmd::ViewTrends {
            list,
            compare,
            metric,
        } => {
            let cmp = compare.as_ref().map(|v| (v[0].as_str(), v[1].as_str()));
            scripts::view_trends(list, cmp, metric.as_deref())
        }
    }
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}
