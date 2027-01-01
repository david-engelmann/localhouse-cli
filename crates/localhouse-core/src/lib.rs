//! Core orchestration library for the `localhouse.dev` suite.
//!
//! Provides typed `localhouse.toml` parsing and validation, shared Delta/Iceberg
//! data directory management, a local synthetic OAuth 2.0 server, TCP port
//! conflict detection, bounded secret-scrubbed ring-buffer logging, child daemon
//! supervision with graceful shutdown, SHA-256-verified manifest installation,
//! and offline environment diagnostics.

pub mod auth;
pub mod catalog;
pub mod ci_action;
pub mod config;
pub mod doctor;
pub mod error;
pub mod logs;
pub mod manifest;
pub mod orchestrator;
pub mod ports;
pub mod process;
pub mod scrub;
pub mod state;
pub mod time;

pub use config::{LocalhouseConfig, Preset, ServiceConfig, WorkspaceConfig};
pub use error::{ExitStatusCode, LocalhouseError, Result};
pub use logs::{LogBuffer, LogEntry, LogStream};
pub use orchestrator::{Orchestrator, StartOptions};
pub use state::{RuntimeState, ServiceState, ServiceStatus};
