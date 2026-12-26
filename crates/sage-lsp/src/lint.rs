use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, Uri};
use serde_json::Value;

use crate::catalog::{LspPaths, ServerId, resolve_binary, spec_for};
use crate::diagnostics::{DiagnosticSource, DiagnosticsStore};
use crate::error::{LspError, Result};
use crate::spawn::run_contained_command;
use crate::uri::path_to_uri;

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
            let file_uri = path_to_uri(file_path)?;
            let file_diags: Vec<Diagnostic> = parsed.into_iter().map(|(_, d)| d).collect();
            store.replace_file_diagnostics(workspace_root, &file_uri, source, file_diags);
        }
        Ok(count)
    }
}

pub fn parse_ruff_json(bytes: &[u8], workspace_root: &Path) -> Result<Vec<(Uri, Diagnostic)>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_slice(bytes)?;
    let Some(items) = val.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(filename) = item.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let Some(message) = item.get("message").and_then(Value::as_str) else {
            continue;
        };
        let uri = resolve_diag_uri(workspace_root, filename)?;
        let start = pos_1based(
            item.pointer("/location/row").and_then(Value::as_u64),
            item.pointer("/location/column").and_then(Value::as_u64),
        );
        let end = pos_1based(
            item.pointer("/end_location/row").and_then(Value::as_u64),
            item.pointer("/end_location/column").and_then(Value::as_u64),
        );
        let code = item
            .get("code")
            .and_then(Value::as_str)
            .map(|c| NumberOrString::String(c.to_owned()));
        out.push((
            uri,
            Diagnostic {
                range: Range::new(start, end),
                severity: Some(DiagnosticSeverity::WARNING),
                code,
                source: Some("ruff".to_owned()),
                message: message.to_owned(),
                ..Default::default()
            },
        ));
    }
    Ok(out)
}

pub fn parse_oxlint_json(bytes: &[u8], workspace_root: &Path) -> Result<Vec<(Uri, Diagnostic)>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_slice(bytes)?;
    let items = val
        .get("diagnostics")
        .and_then(Value::as_array)
        .or_else(|| val.as_array());
    let Some(items) = items else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(filename) = item.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let Some(message) = item.get("message").and_then(Value::as_str) else {
            continue;
        };
        let uri = resolve_diag_uri(workspace_root, filename)?;
        let span = item
            .get("labels")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|lbl| lbl.get("span"));
        let line = span
            .and_then(|s| s.get("line"))
            .or_else(|| item.get("line"))
            .and_then(Value::as_u64);
        let col = span
            .and_then(|s| s.get("column"))
            .or_else(|| item.get("column"))
            .and_then(Value::as_u64);
        let len = span
            .and_then(|s| s.get("length"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        let start = pos_1based(line, col);
        let end = Position::new(start.line, start.character.saturating_add(len));
        let severity = match item.get("severity").and_then(Value::as_str) {
            Some("error") => DiagnosticSeverity::ERROR,
            Some("info" | "advice") => DiagnosticSeverity::INFORMATION,
            _ => DiagnosticSeverity::WARNING,
        };
        let code = item
            .get("code")
            .and_then(Value::as_str)
            .map(|c| NumberOrString::String(c.to_owned()));
        out.push((
            uri,
            Diagnostic {
                range: Range::new(start, end),
                severity: Some(severity),
                code,
                source: Some("oxlint".to_owned()),
                message: message.to_owned(),
                ..Default::default()
            },
        ));
    }
    Ok(out)
}

pub fn parse_biome_json(bytes: &[u8], workspace_root: &Path) -> Result<Vec<(Uri, Diagnostic)>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_slice(bytes)?;
    let Some(items) = val.get("diagnostics").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(file) = item.pointer("/location/path/file").and_then(Value::as_str) else {
            continue;
        };
        let message = item
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| extract_biome_message(item.get("message")));
        if message.is_empty() {
            continue;
        }
        let uri = resolve_diag_uri(workspace_root, file)?;
        let range = biome_range(item);
        let severity = match item.get("severity").and_then(Value::as_str) {
            Some("error" | "fatal") => DiagnosticSeverity::ERROR,
            Some("information") => DiagnosticSeverity::INFORMATION,
            Some("hint") => DiagnosticSeverity::HINT,
            _ => DiagnosticSeverity::WARNING,
        };
        let code = item
            .get("category")
            .and_then(Value::as_str)
            .map(|c| NumberOrString::String(c.to_owned()));
        out.push((
            uri,
            Diagnostic {
                range,
                severity: Some(severity),
                code,
                source: Some("biome".to_owned()),
                message,
                ..Default::default()
            },
        ));
    }
    Ok(out)
}

pub fn parse_clippy_json(bytes: &[u8], workspace_root: &Path) -> Result<Vec<(Uri, Diagnostic)>> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = val.get("message") else {
            continue;
        };
        let Some(text_msg) = msg.get("message").and_then(Value::as_str) else {
            continue;
        };
        let spans = msg.get("spans").and_then(Value::as_array);
        let primary = spans.and_then(|arr| {
            arr.iter()
                .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
                .or_else(|| arr.first())
        });
        let Some(span) = primary else {
            continue;
        };
        let Some(file_name) = span.get("file_name").and_then(Value::as_str) else {
            continue;
        };
        let uri = resolve_diag_uri(workspace_root, file_name)?;
        let start = pos_1based(
            span.get("line_start").and_then(Value::as_u64),
            span.get("column_start").and_then(Value::as_u64),
        );
        let end = pos_1based(
            span.get("line_end").and_then(Value::as_u64),
            span.get("column_end").and_then(Value::as_u64),
        );
        let severity = match msg.get("level").and_then(Value::as_str) {
            Some("error" | "ice") => DiagnosticSeverity::ERROR,
            Some("warning") => DiagnosticSeverity::WARNING,
            Some("note" | "help") => DiagnosticSeverity::INFORMATION,
            _ => DiagnosticSeverity::WARNING,
        };
        let code = msg
            .pointer("/code/code")
            .and_then(Value::as_str)
            .map(|c| NumberOrString::String(c.to_owned()));
        out.push((
            uri,
            Diagnostic {
                range: Range::new(start, end),
                severity: Some(severity),
                code,
                source: Some("clippy".to_owned()),
                message: text_msg.to_owned(),
                ..Default::default()
            },
        ));
    }
    Ok(out)
}

fn resolve_diag_uri(workspace_root: &Path, raw: &str) -> Result<Uri> {
    let candidate = Path::new(raw);
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        workspace_root.join(candidate)
    };
    path_to_uri(&abs)
}

fn pos_1based(line: Option<u64>, col: Option<u64>) -> Position {
    let l = line.unwrap_or(1).saturating_sub(1) as u32;
    let c = col.unwrap_or(1).saturating_sub(1) as u32;
    Position::new(l, c)
}

fn extract_biome_message(val: Option<&Value>) -> String {
    let Some(arr) = val.and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    for node in arr {
        if let Some(content) = node.get("content").and_then(Value::as_str) {
            out.push_str(content);
        }
    }
    out
}

fn biome_range(item: &Value) -> Range {
    let span = item.pointer("/location/span").and_then(Value::as_array);
    let source = item.pointer("/location/sourceCode").and_then(Value::as_str);
    if let (Some(span), Some(src)) = (span, source)
        && let (Some(s), Some(e)) = (
            span.first().and_then(Value::as_u64),
            span.get(1).and_then(Value::as_u64),
        )
    {
        return Range::new(
            byte_offset_to_pos(src, s as usize),
            byte_offset_to_pos(src, e as usize),
        );
    }
    Range::default()
}

fn byte_offset_to_pos(text: &str, offset: usize) -> Position {
    let clamped = offset.min(text.len());
    let prefix = &text[..clamped];
    let mut line = 0u32;
    let mut col = 0u32;
    for ch in prefix.chars() {
        if ch == '\n' {
            line = line.saturating_add(1);
            col = 0;
        } else {
            col = col.saturating_add(ch.len_utf16() as u32);
        }
    }
    Position::new(line, col)
}
