//! `dv-app` command line: serve the web app, run migrations, seed a database, show config.

use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use dv_app::analysis_config::{load_global_config, AnalysisSettings};
use dv_app::config::Settings;
use dv_app::db::apply_migrations;
use dv_app::{app, AppState};

#[derive(Parser)]
#[command(
    name = "dv-app",
    version,
    about = "Data Visualizer web app (Rust port of the FastAPI app)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Start the HTTP server (default). HOST/PORT/DATABASE_URL/UI_AUTH_TOKEN/... come from the environment.
    Serve {
        /// Overrides HOST
        #[arg(long)]
        host: Option<String>,
        /// Overrides PORT
        #[arg(long)]
        port: Option<u16>,
    },
    /// Apply pending numbered SQL migrations and exit.
    Migrate,
    /// Run a SQL script (e.g. parity/app/seed.sql) against DATABASE_URL, after migrating.
    Seed {
        #[arg(long)]
        file: PathBuf,
    },
    /// Print effective analysis settings and the parsed global.yml (JSON).
    Config,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    let mut settings = Settings::from_env().map_err(anyhow::Error::msg)?;

    match cli.command.unwrap_or(Command::Serve {
        host: None,
        port: None,
    }) {
        Command::Serve { host, port } => {
            if let Some(h) = host {
                settings.host = h;
            }
            if let Some(p) = port {
                settings.port = p;
            }
            // Refuse all-interfaces bind when auth is off (#48)
            if let Err(msg) = settings.check_bind() {
                tracing::error!("{msg}");
                std::process::exit(2);
            }
            if settings.auth_disabled {
                tracing::warn!(
                    "AUTH_DISABLED=true - UI/API auth middleware is bypassed (loopback only)"
                );
            } else if settings.ui_auth_token.is_none() {
                tracing::warn!("UI_AUTH_TOKEN unset - the auth gate is inactive; UI/API are open (loopback only)");
            }
            let state = AppState::connect(settings)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            app::startup(&state).await;
            app::serve(state).await
        }
        Command::Migrate => {
            let state = AppState::connect(settings)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let applied = apply_migrations(&state.db)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!(
                "applied {} migration(s): {}",
                applied.len(),
                applied.join(", ")
            );
            Ok(())
        }
        Command::Seed { file } => {
            let sql = std::fs::read_to_string(&file).with_context(|| file.display().to_string())?;
            let state = AppState::connect(settings)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            apply_migrations(&state.db)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            state
                .db
                .exec_script(&sql)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("seeded from {}", file.display());
            Ok(())
        }
        Command::Config => {
            let a = AnalysisSettings::from_env().map_err(anyhow::Error::msg)?;
            let global = match load_global_config(&a.global_config_path) {
                Ok(v) => v,
                Err(e) => bail!("cannot load global config: {e}"),
            };
            let out = serde_json::json!({
                "analysis": {
                    "input_dir": a.input_dir, "output_dir": a.output_dir,
                    "baseline_file": a.baseline_file, "current_file": a.current_file,
                    "max_workers": a.max_workers, "batch_size": a.batch_size,
                    "summary_dir": a.summary_dir, "global_config_path": a.global_config_path,
                },
                "global_yml_sections": global.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
    }
}
