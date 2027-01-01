//! Release feed resolution for GitHub Releases (`akaza21/Sage`) and local staged update folders.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{
    CurrentBuild, OfferLocation, PlatformAsset, ReleaseOffer, UpdateError, UpdateSource,
    is_hex_sha256, is_newer_version, sha256_file, short_hash,
};

const MAX_REDIRECTS: usize = 5;
const MAX_GITHUB_API_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const TEXT_OVERALL_TIMEOUT: Duration = Duration::from_secs(30);
const ALLOWED_GITHUB_HOSTS: [&str; 5] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitHubRelease {
    pub tag_name: String,
    pub html_url: Option<String>,
    pub asset_url: String,
    pub expected_bytes: Option<u64>,
    pub digest_sha256: Option<String>,
    pub checksum_urls: Vec<String>,
}

pub fn is_loopback_feed_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    parsed.scheme() == "http" && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
}

pub fn validate_update_url(raw: &str, allow_loopback_http: bool) -> Result<url::Url, UpdateError> {
    let parsed = url::Url::parse(raw)
        .map_err(|e| UpdateError::DisallowedUrl(format!("invalid URL: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UpdateError::DisallowedUrl(
            "embedded credentials are not allowed".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| UpdateError::DisallowedUrl("URL missing host".to_owned()))?;
    if allow_loopback_http && parsed.scheme() == "http" && matches!(host, "127.0.0.1" | "localhost")
    {
        return Ok(parsed);
    }
    if parsed.scheme() != "https" {
        return Err(UpdateError::DisallowedUrl(format!(
            "non-HTTPS scheme '{}' rejected",
            parsed.scheme()
        )));
    }
    if !ALLOWED_GITHUB_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
    {
        return Err(UpdateError::DisallowedUrl(format!(
            "host '{host}' is not in the Sage release allowlist"
        )));
    }
    Ok(parsed)
}

pub fn parse_sha256_for_asset(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if is_hex_sha256(trimmed) {
            return Some(trimmed.to_ascii_lowercase());
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(hash), Some(file)) = (parts.next(), parts.next())
            && is_hex_sha256(hash)
        {
            let clean = file
                .trim_start_matches('*')
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(file);
            if clean == asset_name {
                return Some(hash.to_ascii_lowercase());
            }
        }
    }
    None
}

pub fn parse_github_release_json(
    json_str: &str,
    asset: PlatformAsset,
) -> Result<ParsedGitHubRelease, UpdateError> {
    fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    let asset_name = asset.archive_name();
    let root: Value = serde_json::from_str(json_str)
        .map_err(|e| UpdateError::Network(format!("invalid release JSON: {e}")))?;
    let tag_name = str_field(&root, "tag_name")
        .ok_or_else(|| UpdateError::NoMatchingAsset("Release is missing tag_name.".to_owned()))?
        .to_owned();
    let html_url = str_field(&root, "html_url").map(str::to_owned);
    let assets = root
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| UpdateError::NoMatchingAsset("Release contains no assets.".to_owned()))?;
    let matched = assets
        .iter()
        .find(|a| {
            str_field(a, "name") == Some(asset_name)
                || str_field(a, "browser_download_url").is_some_and(|u| {
                    u.split(['?', '#']).next().unwrap_or(u).rsplit('/').next() == Some(asset_name)
                })
        })
        .ok_or_else(|| {
            UpdateError::NoMatchingAsset(format!("No {asset_name} package in {tag_name}."))
        })?;
    let asset_url = str_field(matched, "browser_download_url")
        .ok_or_else(|| UpdateError::NoMatchingAsset(format!("Asset {asset_name} missing URL.")))?
        .to_owned();
    let expected_bytes = matched
        .get("size")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let digest_sha256 = str_field(matched, "digest").and_then(parse_sha256_digest);
    let exact_sha = format!("{asset_name}.sha256");
    let (mut checksum_urls, mut sum_urls) = (Vec::new(), Vec::new());
    for entry in assets {
        let Some(url) = str_field(entry, "browser_download_url") else {
            continue;
        };
        let name = str_field(entry, "name").unwrap_or_else(|| url.rsplit('/').next().unwrap_or(""));
        if name == exact_sha {
            checksum_urls.push(url.to_owned());
        } else if matches!(
            name,
            "SHA256SUMS.txt" | "SHA256SUMS" | "sha256sums.txt" | "sha256sums"
        ) {
            sum_urls.push(url.to_owned());
        }
    }
    checksum_urls.extend(sum_urls);
    Ok(ParsedGitHubRelease {
        tag_name,
        html_url,
        asset_url,
        expected_bytes,
        digest_sha256,
        checksum_urls,
    })
}

pub(crate) fn open_validated_stream(
    initial_url: &str,
    allow_loopback_http: bool,
    cancel: &AtomicBool,
    overall_timeout: Duration,
) -> Result<(ureq::http::Response<ureq::Body>, String), UpdateError> {
    if cancel.load(Ordering::Acquire) {
        return Err(UpdateError::Cancelled);
    }
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .timeout_global(Some(overall_timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut current = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        let base = validate_update_url(&current, allow_loopback_http)?;
        let resp = agent
            .get(&current)
            .header("User-Agent", concat!("Sage/", env!("CARGO_PKG_VERSION")))
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| UpdateError::Network("redirect missing Location header".into()))?;
            current = base
                .join(loc)
                .map_err(|e| UpdateError::Network(format!("invalid redirect URL: {e}")))?
                .to_string();
            continue;
        }
        return Ok((resp, current));
    }
    Err(UpdateError::Network("too many redirects".to_owned()))
}

fn read_text_bounded(
    url: &str,
    allow_loopback_http: bool,
    cancel: &AtomicBool,
    max_bytes: usize,
) -> Result<String, UpdateError> {
    let started = Instant::now();
    let (resp, _) = open_validated_stream(url, allow_loopback_http, cancel, TEXT_OVERALL_TIMEOUT)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(UpdateError::Network(format!(
            "HTTP {status} fetching {url}"
        )));
    }
    let mut reader = resp.into_body().into_reader();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    while buf.len() < max_bytes {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        if started.elapsed() > TEXT_OVERALL_TIMEOUT {
            return Err(UpdateError::Network("request timed out".to_owned()));
        }
        let n = reader
            .read(&mut chunk)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        let keep = (max_bytes - buf.len()).min(n);
        buf.extend_from_slice(&chunk[..keep]);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn check_for_update(
    source: &UpdateSource,
    current: &CurrentBuild,
    asset: PlatformAsset,
    cancel: &AtomicBool,
) -> Result<Option<ReleaseOffer>, UpdateError> {
    match source {
        UpdateSource::GitHubRelease { api_url } => {
            check_github_release(api_url, current, asset, cancel)
        }
        UpdateSource::LocalFolder(dir) => check_local_folder(dir, current, asset),
    }
}

fn check_github_release(
    api_url: &str,
    current: &CurrentBuild,
    asset: PlatformAsset,
    cancel: &AtomicBool,
) -> Result<Option<ReleaseOffer>, UpdateError> {
    let allow_loopback = is_loopback_feed_url(api_url);
    let body = read_text_bounded(api_url, allow_loopback, cancel, MAX_GITHUB_API_BYTES)?;
    let parsed = parse_github_release_json(&body, asset)?;
    validate_update_url(&parsed.asset_url, allow_loopback)?;
    if !is_newer_version(&current.version, &parsed.tag_name) {
        return Ok(None);
    }
    let sha256 = match parsed.digest_sha256 {
        Some(digest) => digest,
        None => find_remote_sha256(
            &parsed.checksum_urls,
            asset.archive_name(),
            allow_loopback,
            cancel,
        )?
        .ok_or_else(|| {
            UpdateError::NoMatchingAsset(format!(
                "Release {} is missing SHA-256 for {}.",
                parsed.tag_name,
                asset.archive_name()
            ))
        })?,
    };
    let clean_ver = parsed
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    Ok(Some(ReleaseOffer {
        label: format!("Sage v{clean_ver}"),
        version: clean_ver,
        location: OfferLocation::RemoteUrl(parsed.asset_url),
        expected_sha256: sha256,
        expected_bytes: parsed.expected_bytes,
        release_url: parsed.html_url,
    }))
}

fn find_remote_sha256(
    urls: &[String],
    asset_name: &str,
    allow_loopback: bool,
    cancel: &AtomicBool,
) -> Result<Option<String>, UpdateError> {
    for url in urls {
        match read_text_bounded(url, allow_loopback, cancel, MAX_CHECKSUM_BYTES) {
            Ok(text) if parse_sha256_for_asset(&text, asset_name).is_some() => {
                return Ok(parse_sha256_for_asset(&text, asset_name));
            }
            Err(UpdateError::Cancelled) => return Err(UpdateError::Cancelled),
            _ => {}
        }
    }
    Ok(None)
}

fn check_local_folder(
    dir: &Path,
    current: &CurrentBuild,
    asset: PlatformAsset,
) -> Result<Option<ReleaseOffer>, UpdateError> {
    if !dir.is_dir() {
        return Err(UpdateError::NoMatchingAsset(format!(
            "Update folder does not exist: {}",
            dir.display()
        )));
    }
    let source_tag = read_local_text_limited(&dir.join("source.txt"), 128)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let pick_ver = |sha: &str| {
        source_tag
            .as_deref()
            .map(short_hash)
            .unwrap_or_else(|| short_hash(sha))
            .to_owned()
    };
    let archive_path = dir.join(asset.archive_name());
    if archive_path.is_file() {
        let expected_sha =
            read_local_sha256(dir, asset.archive_name())?.unwrap_or(sha256_file(&archive_path)?);
        let version = pick_ver(&expected_sha);
        return Ok(Some(ReleaseOffer {
            label: format!("Staged package ({version})"),
            version,
            location: OfferLocation::LocalArchive(archive_path.clone()),
            expected_sha256: expected_sha,
            expected_bytes: Some(fs::metadata(&archive_path)?.len()),
            release_url: None,
        }));
    }
    let binary_path = dir.join(asset.binary_name());
    if binary_path.is_file() {
        let actual_sha = sha256_file(&binary_path)?;
        let expected_sha =
            read_local_sha256(dir, asset.binary_name())?.unwrap_or_else(|| actual_sha.clone());
        if current.exe_sha256.as_deref() == Some(actual_sha.as_str()) && expected_sha == actual_sha
        {
            return Ok(None);
        }
        let version = pick_ver(&expected_sha);
        return Ok(Some(ReleaseOffer {
            label: format!("Local build ({version})"),
            version,
            location: OfferLocation::LocalBinary(binary_path.clone()),
            expected_sha256: expected_sha,
            expected_bytes: Some(fs::metadata(&binary_path)?.len()),
            release_url: None,
        }));
    }
    Err(UpdateError::NoMatchingAsset(format!(
        "No {} or {} found in {}.",
        asset.archive_name(),
        asset.binary_name(),
        dir.display()
    )))
}

fn read_local_sha256(dir: &Path, target_name: &str) -> Result<Option<String>, UpdateError> {
    let names = [
        format!("{target_name}.sha256"),
        "SHA256SUMS.txt".to_owned(),
        "SHA256SUMS".to_owned(),
        "sha256sums.txt".to_owned(),
    ];
    for name in names {
        if let Some(text) = read_local_text_limited(&dir.join(name), MAX_CHECKSUM_BYTES)
            && let Some(sha) = parse_sha256_for_asset(&text, target_name)
        {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

fn read_local_text_limited(path: &Path, max_bytes: usize) -> Option<String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(max_bytes as u64).read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn parse_sha256_digest(digest: &str) -> Option<String> {
    let (prefix, hex) = digest.trim().split_once(':')?;
    (prefix.eq_ignore_ascii_case("sha256") && is_hex_sha256(hex)).then(|| hex.to_ascii_lowercase())
}
