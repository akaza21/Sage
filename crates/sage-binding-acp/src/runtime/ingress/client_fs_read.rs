use sage_acp_core::MessageFields;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
};

use serde_json::Value;

use sage_core::limits::MAX_CLIENT_READ_BYTES;

use super::super::StandardAcpRuntime;
use super::{
    client_fs::{INVALID_PARAMS, REFUSED},
    path::path_inside,
    path_norm::normalize_acp_path_lexical,
};

const MAX_CLIENT_READ_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CLIENT_READ_LINES: usize = 10_000;

impl StandardAcpRuntime {
    pub(super) fn read_client_file(&self, value: &Value) -> Result<String, i32> {
        if !self.profile.client_capabilities.read_text_file {
            return Err(REFUSED);
        }
        let params = value.object("params").ok_or(INVALID_PARAMS)?;
        let known = |key: &String| matches!(key.as_str(), "sessionId" | "path" | "line" | "limit");
        if !params.keys().all(known) {
            return Err(INVALID_PARAMS);
        }
        let session = params.text("sessionId").ok_or(INVALID_PARAMS)?;
        let raw_path = params.text("path").ok_or(INVALID_PARAMS)?;
        let line = parse_positive_usize(params.get("line"))?;
        let limit = parse_positive_usize(params.get("limit"))?;

        let active = self.active.as_ref().ok_or(REFUSED)?;
        if active.external_id.as_str() != session || self.close_pending || self.safety_alerted {
            return Err(REFUSED);
        }
        if raw_path.ends_with('/') || raw_path.ends_with('\\') {
            return Err(REFUSED);
        }
        let normalized = normalize_acp_path_lexical(raw_path).ok_or(REFUSED)?;
        let normalized_str = normalized.to_str().ok_or(REFUSED)?;
        let admitted = path_inside(&self.workspace_root, normalized_str)
            || self
                .additional_roots
                .iter()
                .any(|root| path_inside(root, normalized_str));
        if !admitted {
            return Err(REFUSED);
        }
        if !std::fs::symlink_metadata(&normalized).is_ok_and(|meta| meta.is_file()) {
            return Err(REFUSED);
        }
        let file = File::open(&normalized).map_err(|_| REFUSED)?;
        let file_meta = file.metadata().map_err(|_| REFUSED)?;
        if !file_meta.is_file() {
            return Err(REFUSED);
        }

        if line.is_none() && limit.is_none() {
            return read_whole_bounded(file);
        }
        if file_meta.len() > MAX_CLIENT_READ_SCAN_BYTES {
            return Err(REFUSED);
        }
        read_sliced_bounded(file, line.unwrap_or(1), limit)
    }
}

fn parse_positive_usize(value: Option<&Value>) -> Result<Option<usize>, i32> {
    let positive = |value: &Value| usize::try_from(value.as_u64()?).ok().filter(|n| *n >= 1);
    value.map(|v| positive(v).ok_or(INVALID_PARAMS)).transpose()
}

fn read_whole_bounded(file: File) -> Result<String, i32> {
    let bytes = sage_core::bounded_read::read_capped(file, MAX_CLIENT_READ_BYTES as u64)
        .map_err(|_| REFUSED)?
        .ok_or(REFUSED)?;
    if bytes.contains(&0) {
        return Err(REFUSED);
    }
    String::from_utf8(bytes).map_err(|_| REFUSED)
}

fn read_sliced_bounded(file: File, start_line: usize, limit: Option<usize>) -> Result<String, i32> {
    let max_lines = limit.map_or(MAX_CLIENT_READ_LINES, |limit| {
        limit.min(MAX_CLIENT_READ_LINES)
    });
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
            .map_err(|_| REFUSED)?;
        if read == 0 {
            break;
        }
        scanned = scanned.saturating_add(read as u64);
        if scanned > MAX_CLIENT_READ_SCAN_BYTES || line_buf.contains(&0) {
            return Err(REFUSED);
        }
        let text = std::str::from_utf8(&line_buf).map_err(|_| REFUSED)?;
        current_line += 1;
        if current_line < start_line {
            continue;
        }
        if collected >= max_lines {
            break;
        }
        if out.len().saturating_add(text.len()) > MAX_CLIENT_READ_BYTES {
            return Err(REFUSED);
        }
        out.push_str(text);
        collected += 1;
    }
    Ok(out)
}
