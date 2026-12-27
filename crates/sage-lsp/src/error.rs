use std::io;
use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, LspError>;

#[derive(Debug, Error)]
pub enum LspError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid file URI: {0}")]
    InvalidUri(String),
    #[error("invalid file path: {0}")]
    InvalidPath(PathBuf),
    #[error("LSP frame exceeded limit ({bytes} > {limit} bytes)")]
    FrameTooLarge { bytes: usize, limit: usize },
    #[error("malformed JSON-RPC header: {0}")]
    MalformedHeader(String),
    #[error("LSP transport closed")]
    TransportClosed,
    #[error("LSP request cancelled")]
    Cancelled,
    #[error("LSP request timed out after {secs}s")]
    Timeout { secs: u64 },
    #[error("LSP RPC error ({code}): {message}")]
    Rpc { code: i64, message: String },
    #[error("{server} stopped while starting: {reason}")]
    StoppedEarly { server: String, reason: String },
    #[error("process containment failed: {detail}")]
    Containment { detail: String },
    #[error("document exceeds LSP size limit ({bytes} > {limit} bytes)")]
    FileTooLarge { bytes: usize, limit: usize },
    #[error("document line exceeds LSP line limit ({bytes} > {limit} bytes)")]
    LineTooLong { bytes: usize, limit: usize },
    #[error("server {server} is disabled by activation mode")]
    ServerDisabled { server: &'static str },
    #[error("server {server} requires explicit user activation in OnDemand mode")]
    ActivationRequired { server: &'static str },
    #[error(
        "{server} finds no Cargo.toml here, so it would run this project's own code. Let it run project code first, then start it."
    )]
    PermissionNeeded { server: &'static str },
    #[error("binary for {server} not found")]
    BinaryNotFound { server: &'static str },
    #[error("server {server} is not running for workspace")]
    ServerNotRunning { server: &'static str },
    #[error("linter {tool} failed: {detail}")]
    LintFailed { tool: &'static str, detail: String },
    #[error("download URL rejected: {reason}")]
    DisallowedUrl { reason: String },
    #[error("download cancelled")]
    DownloadCancelled,
    #[error("download failed: {detail}")]
    DownloadFailed { detail: String },
    #[error("downloaded size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: String, actual: String },
}

impl LspError {
    pub(crate) const fn is_program_unusable(&self) -> bool {
        matches!(
            self,
            Self::BinaryNotFound { .. } | Self::StoppedEarly { .. } | Self::Containment { .. }
        )
    }
}
