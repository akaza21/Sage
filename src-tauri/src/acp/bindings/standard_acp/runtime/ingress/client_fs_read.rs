//! Bounded, workspace-contained `fs/read_text_file` client request handler for
//! Standard ACP runtimes (`clientCapabilities.fs.readTextFile`).

use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
};

use serde_json::Value;

use super::super::StandardAcpRuntime;
use super::{path::path_inside, path_norm::normalize_acp_path_lexical};

pub(super) const MAX_CLIENT_READ_BYTES: usize = 512 * 1024;
const MAX_CLIENT_READ_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CLIENT_READ_LINES: usize = 10_000;

impl StandardAcpRuntime {
    pub(super) fn read_client_file(&self, value: &Value) -> Result<String, i32> {
        if !self.profile.client_capabilities.read_text_file {
            return Err(-32000);
        }
        let params = value
            .get("params")
            .and_then(Value::as_object)
            .ok_or(-32602)?;
        for key in params.keys() {
            if !matches!(key.as_str(), "sessionId" | "path" | "line" | "limit") {
                return Err(-32602);
            }
        }
        let session = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or(-32602)?;
        let raw_path = params.get("path").and_then(Value::as_str).ok_or(-32602)?;
        let line = parse_positive_usize(params.get("line"))?;
        let limit = parse_positive_usize(params.get("limit"))?;

        let active = self.active.as_ref().ok_or(-32000)?;
        if active.external_id.as_str() != session || self.close_pending || self.safety_alerted {
            return Err(-32000);
        }
        if raw_path.ends_with('/') || raw_path.ends_with('\\') {
            return Err(-32000);
        }
        let normalized = normalize_acp_path_lexical(raw_path).ok_or(-32000)?;
        let normalized_str = normalized.to_str().ok_or(-32000)?;
        let admitted = path_inside(&self.workspace_root, normalized_str)
            || self
                .additional_roots
                .iter()
                .any(|root| path_inside(root, normalized_str));
        if !admitted {
            return Err(-32000);
        }
        let meta = std::fs::symlink_metadata(&normalized).map_err(|_| -32000)?;
        if !meta.is_file() {
            return Err(-32000);
        }
        let file = File::open(&normalized).map_err(|_| -32000)?;
        let file_meta = file.metadata().map_err(|_| -32000)?;
        if !file_meta.is_file() {
            return Err(-32000);
        }

        if line.is_none() && limit.is_none() {
            return read_whole_bounded(file);
        }
        if file_meta.len() > MAX_CLIENT_READ_SCAN_BYTES {
            return Err(-32000);
        }
        read_sliced_bounded(file, line.unwrap_or(1), limit)
    }
}

fn parse_positive_usize(value: Option<&Value>) -> Result<Option<usize>, i32> {
    let Some(value) = value else {
        return Ok(None);
    };
    let num = value.as_u64().filter(|n| *n >= 1).ok_or(-32602)?;
    usize::try_from(num).map(Some).map_err(|_| -32602)
}

fn read_whole_bounded(file: File) -> Result<String, i32> {
    let mut bytes = Vec::new();
    file.take((MAX_CLIENT_READ_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| -32000)?;
    if bytes.len() > MAX_CLIENT_READ_BYTES || bytes.contains(&0) {
        return Err(-32000);
    }
    String::from_utf8(bytes).map_err(|_| -32000)
}

fn read_sliced_bounded(file: File, start_line: usize, limit: Option<usize>) -> Result<String, i32> {
    let max_lines = limit
        .unwrap_or(MAX_CLIENT_READ_LINES)
        .min(MAX_CLIENT_READ_LINES);
    let mut reader = BufReader::new(file.take(MAX_CLIENT_READ_SCAN_BYTES + 1));
    let mut line_buf = Vec::new();
    let mut out = String::new();
    let mut current_line = 0usize;
    let mut collected = 0usize;
    let mut scanned: u64 = 0;

    loop {
        line_buf.clear();
        let read = reader
            .read_until(b'\n', &mut line_buf)
            .map_err(|_| -32000)?;
        if read == 0 {
            break;
        }
        scanned = scanned.saturating_add(read as u64);
        if scanned > MAX_CLIENT_READ_SCAN_BYTES || line_buf.contains(&0) {
            return Err(-32000);
        }
        let text = std::str::from_utf8(&line_buf).map_err(|_| -32000)?;
        current_line += 1;
        if current_line < start_line {
            continue;
        }
        if collected >= max_lines {
            break;
        }
        if out.len().saturating_add(text.len()) > MAX_CLIENT_READ_BYTES {
            return Err(-32000);
        }
        out.push_str(text);
        collected += 1;
    }
    Ok(out)
}
