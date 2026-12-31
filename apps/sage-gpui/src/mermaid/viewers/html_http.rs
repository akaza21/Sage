use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use super::html_media::{MediaBlob, MediaRangeResponse, parse_byte_range};
use super::html_runtime_assets::{RuntimeAsset, resolve_runtime_asset};

pub const ARTIFACT_TOKEN_HEADER: &str = "X-Sage-Artifact-Token";

pub(super) struct RevisionDoc {
    pub rev: u64,
    pub bytes: Vec<u8>,
}

pub(super) struct ServerState {
    pub origin: String,
    pub doc_prefix: String,
    pub token: String,
    pub media_route: Option<(String, MediaBlob)>,
    pub doc: RwLock<RevisionDoc>,
    pub served_this_rev: std::sync::atomic::AtomicUsize,
    pub stop: std::sync::atomic::AtomicBool,
}

enum RouteMatch {
    Document,
    RuntimeAsset(&'static RuntimeAsset),
    Media,
}

fn match_revision_path(doc_prefix: &str, target: &str, max_rev: u64) -> bool {
    let Some(rest) = target.strip_prefix(doc_prefix) else {
        return false;
    };
    let Some(digits) = rest.strip_prefix('r').and_then(|s| s.strip_suffix(".html")) else {
        return false;
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits
            .parse::<u64>()
            .is_ok_and(|rev| rev >= 1 && rev <= max_rev)
}

pub(super) fn answer(
    stream: &mut TcpStream,
    state: &Arc<ServerState>,
    csp_header: &str,
) -> std::io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = [0u8; 4096];
    let len = stream.read(&mut buf).unwrap_or(0);
    if len == 0 {
        return Ok(());
    }
    let request = String::from_utf8_lossy(&buf[..len]);
    let mut lines = request.lines();
    let mut words = lines.next().unwrap_or("").split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if !method.eq_ignore_ascii_case("GET") {
        return send_empty(stream, "405 Method Not Allowed");
    }
    let (mut has_token, mut bad_origin, mut cross_site, mut range_header) =
        (false, false, false, None);
    for (name, value) in lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
    {
        let (name, value) = (name.trim(), value.trim());
        has_token |= name.eq_ignore_ascii_case(ARTIFACT_TOKEN_HEADER) && value == state.token;
        if name.eq_ignore_ascii_case("Origin") {
            bad_origin |= value != "null" && value != state.origin;
        }
        cross_site |=
            name.eq_ignore_ascii_case("Sec-Fetch-Site") && value.eq_ignore_ascii_case("cross-site");
        if name.eq_ignore_ascii_case("Range") {
            range_header = Some(value);
        }
    }
    let route = if let Some(asset) = resolve_runtime_asset(target) {
        RouteMatch::RuntimeAsset(asset)
    } else if state
        .media_route
        .as_ref()
        .is_some_and(|(route, _)| target == route)
    {
        RouteMatch::Media
    } else {
        let max_rev = state
            .doc
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .rev;
        if match_revision_path(&state.doc_prefix, target, max_rev) {
            RouteMatch::Document
        } else {
            return send_empty(stream, "404 Not Found");
        }
    };
    let forbidden = match route {
        RouteMatch::Document => !has_token || bad_origin || cross_site,
        RouteMatch::RuntimeAsset(_) | RouteMatch::Media => !has_token || bad_origin,
    };
    if forbidden {
        return send_empty(stream, "403 Forbidden");
    }
    match route {
        RouteMatch::Document => write_document(stream, state, csp_header),
        RouteMatch::RuntimeAsset(asset) => write_asset(stream, asset),
        RouteMatch::Media => write_media(stream, state, range_header),
    }
}

fn write_document(
    stream: &mut TcpStream,
    state: &ServerState,
    csp_header: &str,
) -> std::io::Result<()> {
    let bytes = state
        .doc
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bytes
        .clone();
    let mut response = Vec::with_capacity(bytes.len() + 512);
    write!(
        response,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: {csp_header} frame-ancestors 'none'; sandbox allow-scripts;\r\nCross-Origin-Resource-Policy: same-origin\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        bytes.len()
    )?;
    response.extend_from_slice(&bytes);
    stream.write_all(&response)?;
    stream.flush()
}

fn write_asset(stream: &mut TcpStream, asset: &RuntimeAsset) -> std::io::Result<()> {
    let mut response = Vec::with_capacity(asset.body.len() + 256);
    write!(
        response,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        asset.body.len(),
        asset.content_type
    )?;
    response.extend_from_slice(asset.body);
    stream.write_all(&response)?;
    stream.flush()
}

fn write_media(
    stream: &mut TcpStream,
    state: &ServerState,
    range_header: Option<&str>,
) -> std::io::Result<()> {
    let Some((_, blob)) = &state.media_route else {
        return send_empty(stream, "404 Not Found");
    };
    let total = blob.bytes.len();
    match parse_byte_range(range_header, total) {
        MediaRangeResponse::Unsatisfiable => {
            let mut response = Vec::with_capacity(256);
            write!(
                response,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
            )?;
            stream.write_all(&response)?;
            stream.flush()
        }
        MediaRangeResponse::Full { start, end } => {
            let slice = &blob.bytes[start..=end];
            let mut response = Vec::with_capacity(256);
            write!(
                response,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                slice.len(),
                blob.mime
            )?;
            stream.write_all(&response)?;
            stream.write_all(slice)?;
            stream.flush()
        }
        MediaRangeResponse::Partial { start, end } => {
            let slice = &blob.bytes[start..=end];
            let mut response = Vec::with_capacity(256);
            write!(
                response,
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                slice.len(),
                blob.mime
            )?;
            stream.write_all(&response)?;
            stream.write_all(slice)?;
            stream.flush()
        }
    }
}

fn send_empty(stream: &mut TcpStream, status: &str) -> std::io::Result<()> {
    let mut response = Vec::with_capacity(192);
    write!(
        response,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
    )?;
    stream.write_all(&response)?;
    stream.flush()
}
