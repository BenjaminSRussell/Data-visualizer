//! `dv-analysis`: Rust port of the Python `analysis/` package, the `scripts/` helpers and the
//! analysis-driving commands of `manage.py`.
//!
//! Analyzer results are returned as [`serde_json::Value`] (insertion-ordered) so that they
//! mirror the Python `dict` structures one-to-one.

pub mod analyzers;
pub mod config;
pub mod data_validator;
pub mod fetch_content;
pub mod general_metrics;
pub mod load_urls;
pub mod master_pipeline;
pub mod metrics_tracker;
pub mod pathway_mapper;
pub mod pattern_recognition;
pub mod pyjson;
pub mod pyurl;
pub mod scripts;
pub mod stats;
pub mod summary_aggregator;
pub mod tld;
pub mod url_components;
pub mod url_normalizer;
pub mod url_utilities;
pub mod util;

pub use analyzers::{
    network_analyzer, semantic_path_analyzer, statistical_analyzer, subdomain_analyzer,
    url_component_parser,
};
