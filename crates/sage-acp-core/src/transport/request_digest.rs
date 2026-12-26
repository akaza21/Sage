use sha2::{Digest, Sha256};

use super::{Frame, StructuralError};
use crate::wire::{scalar_end, string_end};

const DOMAIN: &[u8] = b"sage-acp-request-v1\0";

/// The method is hashed as decoded UTF-8 while `params` keeps
/// its exact JSON token bytes; neither value is retained after this call.
pub fn request_payload_digest(frame: &Frame) -> Result<[u8; 32], StructuralError> {
    let (method, params) = request_parts(frame.as_bytes())?;
    Ok(digest_parts(method.as_deref(), params))
}

/// The same identity for a request Sage holds as a value, such as one a
/// binding derived from its harness's own wire frame.
pub fn request_value_digest(value: &serde_json::Value) -> [u8; 32] {
    let params = value
        .get("params")
        .and_then(|params| serde_json::to_vec(params).ok());
    digest_parts(
        value.get("method").and_then(serde_json::Value::as_str),
        params.as_deref(),
    )
}

fn digest_parts(method: Option<&str>, params: Option<&[u8]>) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    update_part(&mut digest, method.map(str::as_bytes));
    update_part(&mut digest, params);
    digest.finalize().into()
}

fn update_part(digest: &mut Sha256, value: Option<&[u8]>) {
    let bytes = value.unwrap_or_default();
    digest.update([u8::from(value.is_some())]);
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

fn request_parts(bytes: &[u8]) -> Result<(Option<String>, Option<&[u8]>), StructuralError> {
    let mut cursor = skip_whitespace(bytes, 0);
    if bytes.get(cursor) != Some(&b'{') {
        return Err(StructuralError::RootType);
    }
    let mut method = None;
    let mut params = None;
    loop {
        let key_start = skip_whitespace(bytes, cursor + 1);
        if bytes.get(key_start) == Some(&b'}') {
            return Ok((method, params));
        }
        let key_end = quoted_end(bytes, key_start)?;
        let key: String = serde_json::from_slice(&bytes[key_start..key_end])
            .map_err(|_| StructuralError::Syntax)?;
        cursor = skip_whitespace(bytes, key_end);
        if bytes.get(cursor) != Some(&b':') {
            return Err(StructuralError::Syntax);
        }
        let value_start = skip_whitespace(bytes, cursor + 1);
        let value_end = value_end(bytes, value_start)?;
        let value = &bytes[value_start..value_end];
        match key.as_str() {
            "method" => {
                method =
                    Some(serde_json::from_slice(value).map_err(|_| StructuralError::MethodType)?);
            }
            "params" => params = Some(value),
            _ => {}
        }
        cursor = skip_whitespace(bytes, value_end);
        match bytes.get(cursor) {
            Some(b',') => {}
            Some(b'}') => return Ok((method, params)),
            _ => return Err(StructuralError::Syntax),
        }
    }
}

fn value_end(bytes: &[u8], start: usize) -> Result<usize, StructuralError> {
    match bytes.get(start) {
        Some(b'"') => quoted_end(bytes, start),
        Some(b'{' | b'[') => composite_end(bytes, start),
        Some(b',' | b'}' | b']') | None => Err(StructuralError::Syntax),
        Some(_) => Ok(scalar_end(bytes, start)),
    }
}

fn quoted_end(bytes: &[u8], start: usize) -> Result<usize, StructuralError> {
    if bytes.get(start) != Some(&b'"') {
        return Err(StructuralError::Syntax);
    }
    string_end(bytes, start).ok_or(StructuralError::Syntax)
}

fn composite_end(bytes: &[u8], start: usize) -> Result<usize, StructuralError> {
    let mut cursor = start;
    let mut closers = Vec::with_capacity(32);
    while let Some(&byte) = bytes.get(cursor) {
        cursor += 1;
        match byte {
            b'"' => cursor = quoted_end(bytes, cursor - 1)?,
            b'{' => closers.push(b'}'),
            b'[' => closers.push(b']'),
            b'}' | b']' => {
                if closers.pop() != Some(byte) {
                    return Err(StructuralError::Syntax);
                }
                if closers.is_empty() {
                    return Ok(cursor);
                }
            }
            _ => {}
        }
    }
    Err(StructuralError::Syntax)
}

fn skip_whitespace(bytes: &[u8], start: usize) -> usize {
    let blank = |byte: &&u8| matches!(byte, b' ' | b'\t' | b'\r' | b'\n');
    start + bytes.iter().skip(start).take_while(blank).count()
}
