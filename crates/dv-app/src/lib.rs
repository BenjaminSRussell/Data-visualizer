//! Rust port of the FastAPI web app in `app/` (axum + sqlx + minijinja).

pub mod analysis_config;
pub mod api;
pub mod app;
pub mod cache;
pub mod config;
pub mod datasets;
pub mod db;
pub mod http;
pub mod middleware;
pub mod pyfmt;
pub mod ui;

pub use app::{build_router, AppState, Shared};
