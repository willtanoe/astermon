//! Astermon — Self-hosted server management, file storage, and web desktop.
//!
//! A self-hosted server administration toolkit with a desktop-like web UI:
//! file station, application deployment, resource monitoring, control panel,
//! backups and audit logs — shipped as a single Rust binary.

pub mod access;
pub mod api;
pub mod appearance;
pub mod audit;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod jobs;
pub mod monitor;
pub mod notifications;
pub mod ops;
pub mod secrets;
pub mod server;
pub mod state;
pub mod update;
pub mod users;

/// Product name.
pub const NAME: &str = "Astermon";
/// Semantic version of this build (from Cargo.toml).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short Git commit SHA embedded at build time.
pub const GIT_SHA: &str = env!("ASTERMON_GIT_SHA");
/// Product description used in UI/metadata.
pub const DESCRIPTION: &str = "Self-hosted server management, file storage, and web desktop";
