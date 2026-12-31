//! Pure-Rust LSP stdio JSON-RPC 2.0 client, curated server catalog,
//! lifecycle-bounded manager, diagnostics store, on-save CLI linters, and
//! SHA-256 integrity-checked binary downloader.

pub mod catalog;
mod catalog_paths;
pub mod client;
mod client_methods;
mod client_protocol;
pub mod diagnostics;
pub mod download;
mod download_archive;
mod download_github;
mod download_http;
pub mod error;
mod install_cache;
pub mod lint;
mod lint_parsers;
pub mod manager;
mod manager_files;
mod manager_lifecycle;
mod manager_requests;
mod manager_types;
mod project_code;
mod spawn;
mod start_failure;
pub mod transport;
pub mod uri;

pub use catalog::{
    ALLOWED_DOWNLOAD_HOSTS, ArchiveFormat, InstallMethod, LspActivationMode, ServerId, ServerSpec,
    ToolKind, catalog, is_allowed_download_host, language_id_for_path, linter_allowed,
    server_by_id, servers_for_language, servers_for_path, spec_for,
};
pub use catalog_paths::{LspPaths, resolve_binary, resolve_binary_with_path_env};
pub use client::{CancelHandle, LspClient, PublishedDiagnostics};
pub use diagnostics::{
    DiagnosticCounts, DiagnosticSource, DiagnosticsStore, MAX_DIAGNOSTICS_PER_FILE,
    MAX_DIAGNOSTICS_PER_WORKSPACE, StoredDiagnostic,
};
#[cfg(any(test, feature = "test-support"))]
pub use download::download_and_install_with_policy;
pub use download::{
    LspDownloadPolicy, LspDownloadProgress, LspDownloadSpec, download_and_install,
    validate_download_url, verify_and_install_archive, verify_sha256,
};
pub use error::{LspError, Result};
#[cfg(any(test, feature = "test-support"))]
pub use install_cache::{active_install_count, active_install_count_for_root};
pub use lint::{
    LintRunner, parse_biome_json, parse_clippy_json, parse_oxlint_json, parse_ruff_json,
};
pub use manager::LspManager;
pub use manager_types::{
    DocumentChange, DocumentChangeBatch, EDITOR_LEAVE_SLEEP_TTL, IncrementalEdit,
    LAST_TAB_IDLE_TTL, LSP_MAX_FILE_BYTES, LSP_MAX_LINE_BYTES, LiveServerInfo, LspEvent,
    LspManagerConfig, MAX_LIVE_LSP_SERVERS, PRESSURE_IDLE_TTL, ServerKey, ServerOverride,
    ServerSyncInfo,
};
pub use start_failure::check_program;
pub use uri::{
    canonical_uri_key, canonical_uri_str_key, is_unc_or_device_path, normalize_uri, path_to_uri,
    path_to_uri_in_roots, uri_to_path, uri_to_path_in_roots,
};
