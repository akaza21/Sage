use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range, Uri};
use serde_json::Value;

use crate::error::Result;
use crate::manager_types::LSP_MAX_FILE_BYTES;
use crate::uri::path_to_uri_in_roots;

#[derive(Default)]
struct SourceLineCache {
    files: HashMap<PathBuf, Option<String>>,
}

impl SourceLineCache {
    fn line_str(&mut self, abs_path: &Path, line_0: u32) -> Option<&str> {
        let text = self.files.entry(abs_path.to_path_buf()).or_insert_with(|| {
            let meta = std::fs::metadata(abs_path).ok()?;
            if meta.len() > LSP_MAX_FILE_BYTES as u64 {
                return None;
            }
            std::fs::read_to_string(abs_path).ok()
        });
        let line_str = text.as_deref()?.split('\n').nth(line_0 as usize)?;
        Some(line_str.trim_end_matches('\r'))
    }

    fn pos_1based_to_utf16(
        &mut self,
        abs_path: &Path,
        line: Option<u64>,
        col: Option<u64>,
    ) -> Position {
        let l = line.unwrap_or(1).saturating_sub(1) as u32;
        let col_0 = col.unwrap_or(1).saturating_sub(1);
        let Some(line_str) = self.line_str(abs_path, l) else {
            return Position::new(l, col_0 as u32);
        };
        let c = line_str
            .chars()
            .take(col_0 as usize)
            .map(|ch| ch.len_utf16() as u32)
            .sum();
        Position::new(l, c)
    }

    fn span_1based_len_to_utf16(
        &mut self,
        abs_path: &Path,
        line: Option<u64>,
        col: Option<u64>,
        len: u64,
    ) -> Range {
        let l = line.unwrap_or(1).saturating_sub(1) as u32;
        let col_0 = col.unwrap_or(1).saturating_sub(1);
        let Some(line_str) = self.line_str(abs_path, l) else {
            let start = Position::new(l, col_0 as u32);
            let end = Position::new(l, start.character.saturating_add(len as u32));
            return Range::new(start, end);
        };
        let mut chars = line_str.chars();
        let start_c: u32 = (&mut chars)
            .take(col_0 as usize)
            .map(|ch| ch.len_utf16() as u32)
            .sum();
        let span_c: u32 = chars
            .take(len as usize)
            .map(|ch| ch.len_utf16() as u32)
            .sum();
        let start = Position::new(l, start_c);
        let end = Position::new(l, start_c.saturating_add(span_c));
        Range::new(start, end)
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
    let mut cache = SourceLineCache::default();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(filename) = item.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let Some(message) = item.get("message").and_then(Value::as_str) else {
            continue;
        };
        let (abs, uri) = resolve_diag_target(workspace_root, filename)?;
        let start = cache.pos_1based_to_utf16(
            &abs,
            item.pointer("/location/row").and_then(Value::as_u64),
            item.pointer("/location/column").and_then(Value::as_u64),
        );
        let end = cache.pos_1based_to_utf16(
            &abs,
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
    let mut cache = SourceLineCache::default();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(filename) = item.get("filename").and_then(Value::as_str) else {
            continue;
        };
        let Some(message) = item.get("message").and_then(Value::as_str) else {
            continue;
        };
        let (abs, uri) = resolve_diag_target(workspace_root, filename)?;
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
            .unwrap_or(1);
        let range = cache.span_1based_len_to_utf16(&abs, line, col, len);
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
                range,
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
    let mut cache = SourceLineCache::default();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(file) = item
            .pointer("/location/path/file")
            .or_else(|| item.pointer("/location/path"))
            .and_then(Value::as_str)
        else {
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
        let (abs, uri) = resolve_diag_target(workspace_root, file)?;
        let range = biome_range(item, &abs, &mut cache);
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
    let mut cache = SourceLineCache::default();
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
        let (abs, uri) = resolve_diag_target(workspace_root, file_name)?;
        let start = cache.pos_1based_to_utf16(
            &abs,
            span.get("line_start").and_then(Value::as_u64),
            span.get("column_start").and_then(Value::as_u64),
        );
        let end = cache.pos_1based_to_utf16(
            &abs,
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

fn resolve_diag_target(workspace_root: &Path, raw: &str) -> Result<(PathBuf, Uri)> {
    let candidate = Path::new(raw);
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        workspace_root.join(candidate)
    };
    let uri = path_to_uri_in_roots(&abs, &[workspace_root])?;
    Ok((abs, uri))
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

fn biome_range(item: &Value, abs_path: &Path, cache: &mut SourceLineCache) -> Range {
    if item.pointer("/location/start").is_some() {
        let start_line = item.pointer("/location/start/line").and_then(Value::as_u64);
        let start_col = item
            .pointer("/location/start/column")
            .and_then(Value::as_u64);
        let end_line = item
            .pointer("/location/end/line")
            .and_then(Value::as_u64)
            .or(start_line);
        let end_col = item
            .pointer("/location/end/column")
            .and_then(Value::as_u64)
            .or(start_col);
        return Range::new(
            cache.pos_1based_to_utf16(abs_path, start_line, start_col),
            cache.pos_1based_to_utf16(abs_path, end_line, end_col),
        );
    }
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
    let mut clamped = offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oxlint_and_byte_offset_handle_astral_utf8_and_mid_codepoint_offsets() {
        let ns = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("sl_oxlint_{}_{ns}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.ts"), "const s = \"🚀\"; const bad = 1;\n").unwrap();
        let json = br#"{"diagnostics":[{"filename":"app.ts","message":"unused","severity":"warning","labels":[{"span":{"line":1,"column":22,"length":3}}]}]}"#;
        assert_eq!(
            parse_oxlint_json(json, &dir).unwrap()[0].1.range,
            Range::new(Position::new(0, 22), Position::new(0, 25))
        );
        let rocket_json = br#"{"diagnostics":[{"filename":"app.ts","message":"emoji","labels":[{"span":{"line":1,"column":12,"length":1}}]}]}"#;
        assert_eq!(
            parse_oxlint_json(rocket_json, &dir).unwrap()[0].1.range,
            Range::new(Position::new(0, 11), Position::new(0, 13))
        );
        assert_eq!(byte_offset_to_pos("a🚀b", 2), Position::new(0, 1));
        assert_eq!(byte_offset_to_pos("a🚀b", 5), Position::new(0, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
