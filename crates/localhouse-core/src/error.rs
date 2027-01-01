//! Typed errors and exit-code classification for `localhouse-core`.

use std::path::PathBuf;
use thiserror::Error;

/// Exit codes documented by the `localhouse` CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitStatusCode {
    /// Operation completed cleanly.
    Success = 0,
    /// Runtime, configuration, port conflict, or service readiness failure.
    RuntimeFailure = 1,
    /// Invalid CLI syntax or missing required arguments.
    InvalidCli = 2,
    /// Doctor/health verification or secret-leak audit failure.
    VerificationFailure = 3,
}

impl ExitStatusCode {
    /// Returns the numeric process exit code.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Core error type returned across `localhouse-core`.
#[derive(Debug, Error)]
pub enum LocalhouseError {
    /// Filesystem or OS I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Generic I/O error without an associated path.
    #[error("I/O error: {0}")]
    IoGeneric(#[from] std::io::Error),

    /// Invalid TOML syntax or schema mismatch in `localhouse.toml`.
    #[error("failed to parse config {path}: {source}")]
    ConfigParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    /// Failed to serialize config to TOML.
    #[error("failed to serialize config: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    /// Logical validation failure in `localhouse.toml`.
    #[error("invalid configuration: {0}")]
    ConfigValidation(String),

    /// One or more required TCP ports are already bound.
    #[error("port conflict detected:\n{0}")]
    PortConflict(String),

    /// Failed to spawn a managed child service.
    #[error("failed to spawn service '{service}' using binary '{binary}': {source}")]
    ServiceSpawn {
        service: String,
        binary: String,
        #[source]
        source: std::io::Error,
    },

    /// Service exited prematurely or timed out before passing its health probe.
    #[error("service '{service}' failed readiness check: {reason}")]
    ReadinessTimeout { service: String, reason: String },

    /// Failed to signal or wait on a managed process.
    #[error("process control error for '{service}' (pid {pid}): {reason}")]
    ProcessControl {
        service: String,
        pid: u32,
        reason: String,
    },

    /// Failed to read, parse, or persist runtime state.
    #[error("runtime state error: {0}")]
    State(String),

    /// Manifest download or schema validation error.
    #[error("release manifest error: {0}")]
    Manifest(String),

    /// Installer error while downloading or extracting a tool binary.
    #[error("install error for '{tool}': {reason}")]
    Install { tool: String, reason: String },

    /// SHA-256 verification failed before unpacking or installing an artifact.
    #[error("SHA-256 mismatch for '{tool}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        tool: String,
        expected: String,
        actual: String,
    },

    /// Unsafe archive entry (path traversal, absolute path, symlink, or missing binary).
    #[error("unsafe archive for '{tool}': {reason}")]
    ArchiveSafety { tool: String, reason: String },

    /// HTTP client or server error.
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    /// JSON serialization/deserialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid URL supplied in configuration or manifest.
    #[error("invalid URL '{url}': {reason}")]
    InvalidUrl { url: String, reason: String },

    /// Target file already exists and `--force` was not passed.
    #[error("refusing to overwrite existing file {0} (pass --force to replace)")]
    AlreadyExists(PathBuf),

    /// Secret-leak audit detected a credential-shaped string.
    #[error("secret-leak audit failed: {0}")]
    SecretLeak(String),

    /// Health or doctor verification failed.
    #[error("verification failed: {0}")]
    Verification(String),

    /// Local OAuth server error.
    #[error("local auth server error: {0}")]
    Auth(String),

    /// Subcommand execution failed.
    #[error("exec error: {0}")]
    Exec(String),
}

impl LocalhouseError {
    /// Maps this error to a documented CLI exit code.
    #[must_use]
    pub fn exit_code(&self) -> ExitStatusCode {
        match self {
            Self::SecretLeak(_) | Self::Verification(_) => ExitStatusCode::VerificationFailure,
            _ => ExitStatusCode::RuntimeFailure,
        }
    }
}

/// Convenience result alias for `localhouse-core`.
pub type Result<T> = std::result::Result<T, LocalhouseError>;
