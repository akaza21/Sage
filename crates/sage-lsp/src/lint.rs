use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lsp_types::Diagnostic;

use crate::catalog::{LspPaths, ServerId, resolve_binary, spec_for};
use crate::diagnostics::{DiagnosticSource, DiagnosticsStore};
use crate::error::{LspError, Result};
pub use crate::lint_parsers::{
    parse_biome_json, parse_clippy_json, parse_oxlint_json, parse_ruff_json,
};
use crate::spawn::run_contained_command;
use crate::uri::path_to_uri_in_roots;

const FAST_LINT_TIMEOUT: Duration = Duration::from_secs(15);
const CLIPPY_LINT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_LINT_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_LINT_STDERR_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LintKey {
    workspace_root: PathBuf,
    tool: ServerId,
    file: Option<PathBuf>,
}

#[derive(Default)]
pub struct LintRunner {
    in_flight: Mutex<HashMap<LintKey, Arc<AtomicBool>>>,
}

impl LintRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn run_on_save(
        &self,
        tool: ServerId,
        workspace_root: &Path,
        file_path: &Path,
        paths: Option<&LspPaths>,
        custom_binary: Option<&Path>,
        store: &DiagnosticsStore,
    ) -> Result<usize> {
        let Some(binary) = resolve_binary(tool, paths, custom_binary) else {
            return Err(LspError::BinaryNotFound { server: tool.id() });
        };

        let workspace_scoped = matches!(tool, ServerId::CargoClippy);
        let key = LintKey {
            workspace_root: workspace_root.to_path_buf(),
            tool,
            file: (!workspace_scoped).then(|| file_path.to_path_buf()),
        };

        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut map = sage_core::sync::lock(&self.in_flight);
            if let Some(prev) = map.insert(key.clone(), Arc::clone(&cancel)) {
                prev.store(true, Ordering::Release);
            }
        }

        let spec = spec_for(tool);
        let mut args: Vec<OsString> = spec.lint_args.iter().map(OsString::from).collect();
        if !workspace_scoped {
            args.push(file_path.as_os_str().to_owned());
        }
        let timeout_dur = if workspace_scoped {
            CLIPPY_LINT_TIMEOUT
        } else {
            FAST_LINT_TIMEOUT
        };

        let output = run_contained_command(
            &binary,
            &args,
            workspace_root,
            timeout_dur,
            MAX_LINT_STDOUT_BYTES,
            MAX_LINT_STDERR_BYTES,
            Some(&cancel),
        )
        .await;

        {
            let mut map = sage_core::sync::lock(&self.in_flight);
            if map.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, &cancel)) {
                map.remove(&key);
            }
        }

        let output = output?;
        if cancel.load(Ordering::Acquire) {
            return Err(LspError::Cancelled);
        }
        if output.stdout_truncated {
            return Err(LspError::LintFailed {
                tool: tool.id(),
                detail: "linter JSON output exceeded 4 MiB cap".to_owned(),
            });
        }
        if !output.success && output.stdout.iter().all(u8::is_ascii_whitespace) {
            return Err(LspError::LintFailed {
                tool: tool.id(),
                detail: output.stderr,
            });
        }

        let parsed = match tool {
            ServerId::Ruff => parse_ruff_json(&output.stdout, workspace_root)?,
            ServerId::Oxlint => parse_oxlint_json(&output.stdout, workspace_root)?,
            ServerId::Biome => parse_biome_json(&output.stdout, workspace_root)?,
            ServerId::CargoClippy => parse_clippy_json(&output.stdout, workspace_root)?,
            other => {
                return Err(LspError::LintFailed {
                    tool: other.id(),
                    detail: "tool does not support CLI linting".to_owned(),
                });
            }
        };

        let count = parsed.len();
        let source = DiagnosticSource::Lint(tool);
        if workspace_scoped {
            store.replace_workspace_source_diagnostics(workspace_root, source, parsed);
        } else {
            let file_uri = path_to_uri_in_roots(file_path, &[workspace_root])?;
            let file_diags: Vec<Diagnostic> = parsed.into_iter().map(|(_, d)| d).collect();
            store.replace_file_diagnostics(workspace_root, &file_uri, source, file_diags);
        }
        Ok(count)
    }
}
