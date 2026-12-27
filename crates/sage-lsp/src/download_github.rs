use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::catalog::{ServerId, archive_format_for_url, curated_release_asset, spec_for};
use crate::download_http::{
    LspDownloadSpec, MAX_CHECKSUM_BYTES, TEXT_OVERALL_TIMEOUT, dl_err, open_allowlisted_stream,
    read_allowlisted_text_bounded, validate_download_url,
};
use crate::error::{LspError, Result};

const MAX_GITHUB_API_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubReleaseApiMatch {
    pub tag_name: Option<String>,
    pub asset_url: String,
    pub expected_bytes: Option<u64>,
    pub digest_sha256: Option<String>,
    pub checksum_urls: Vec<String>,
}

pub fn parse_sha256_for_asset(text: &str, asset_name: &str) -> Option<String> {
    let is_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    for line in text.lines() {
        let trimmed = line.trim();
        if is_hex64(trimmed) {
            return Some(trimmed.to_ascii_lowercase());
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(hash), Some(file)) = (parts.next(), parts.next())
            && is_hex64(hash)
            && file.trim_start_matches('*').ends_with(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    if let Some(pos) = text.find(asset_name)
        && let Some(idx) = text[pos..text.len().min(pos + 2048)].find("sha256:")
        && let Some(cand) = text[pos + idx + 7..].get(..64)
        && is_hex64(cand)
    {
        return Some(cand.to_ascii_lowercase());
    }
    None
}

pub fn parse_github_release_api_json(
    json_str: &str,
    asset_name: &str,
) -> Option<GitHubReleaseApiMatch> {
    fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    let root: Value = serde_json::from_str(json_str).ok()?;
    let tag_name = str_field(&root, "tag_name").map(str::to_owned);
    let assets = root.get("assets").and_then(Value::as_array)?;
    let matched = assets.iter().find(|a| {
        str_field(a, "name") == Some(asset_name)
            || str_field(a, "browser_download_url").is_some_and(|u| {
                u.split(['?', '#']).next().unwrap_or(u).rsplit('/').next() == Some(asset_name)
            })
    })?;
    let asset_url = str_field(matched, "browser_download_url")?.to_owned();
    let expected_bytes = matched
        .get("size")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let digest_sha256 = str_field(matched, "digest").and_then(parse_sha256_digest);

    let exact_sha = format!("{asset_name}.sha256");
    let (mut checksum_urls, mut sum_urls) = (Vec::new(), Vec::new());
    for asset in assets {
        let Some(url) = str_field(asset, "browser_download_url") else {
            continue;
        };
        let name = str_field(asset, "name").unwrap_or_else(|| url.rsplit('/').next().unwrap_or(""));
        if name == exact_sha {
            checksum_urls.push(url.to_owned());
        } else if matches!(
            name,
            "sha256sums.txt" | "SHA256SUMS" | "SHA256SUMS.txt" | "sha256sums"
        ) || (name.ends_with(".sha256")
            && asset_name.starts_with(name.trim_end_matches(".sha256")))
        {
            sum_urls.push(url.to_owned());
        }
    }
    checksum_urls.extend(sum_urls);

    Some(GitHubReleaseApiMatch {
        tag_name,
        asset_url,
        expected_bytes,
        digest_sha256,
        checksum_urls,
    })
}

pub fn resolve_latest_github_release(
    server_id: ServerId,
    cancel: &Arc<AtomicBool>,
) -> Result<LspDownloadSpec> {
    let (repo, asset_name, _) = curated_release_asset(server_id)
        .ok_or_else(|| dl_err(format!("{} has no GitHub archive", server_id.id())))?;
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    let first_error = match resolve_via_github_api(server_id, repo, &asset_name, cancel) {
        Err(err) if !matches!(err, LspError::DownloadCancelled) => err,
        resolved => return resolved,
    };
    resolve_via_github_web(server_id, repo, &asset_name, cancel).map_err(|err| match err {
        LspError::DownloadCancelled => err,
        _ => first_error,
    })
}

fn resolve_via_github_api(
    server_id: ServerId,
    repo: &str,
    asset_name: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<LspDownloadSpec> {
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = read_allowlisted_text_bounded(&api_url, cancel, MAX_GITHUB_API_BYTES)?;
    let parsed = parse_github_release_api_json(&body, asset_name)
        .ok_or_else(|| dl_err(format!("GitHub API missing asset {asset_name}")))?;
    validate_download_url(&parsed.asset_url)?;
    if let Some(sha) = parsed.digest_sha256 {
        return Ok(build_spec(
            server_id,
            parsed.asset_url,
            sha,
            parsed.expected_bytes,
        ));
    }
    let mut candidates = parsed.checksum_urls;
    if let Some(tag) = parsed.tag_name.as_deref() {
        push_tag_checksum_candidates(&mut candidates, repo, tag, asset_name);
    }
    if let Some(sha) = find_sha256_in_candidates(&candidates, asset_name, cancel)? {
        return Ok(build_spec(
            server_id,
            parsed.asset_url,
            sha,
            parsed.expected_bytes,
        ));
    }
    Err(dl_err(format!(
        "No SHA-256 found in GitHub API response for {asset_name}"
    )))
}

fn resolve_via_github_web(
    server_id: ServerId,
    repo: &str,
    asset_name: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<LspDownloadSpec> {
    if cancel.load(Ordering::Acquire) {
        return Err(LspError::DownloadCancelled);
    }
    let (_, final_url) = open_allowlisted_stream(
        &format!("https://github.com/{repo}/releases/latest"),
        cancel,
        TEXT_OVERALL_TIMEOUT,
    )?;
    let tag = final_url
        .split("/releases/tag/")
        .nth(1)
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty());
    let asset_url = match tag {
        Some(t) => format!("https://github.com/{repo}/releases/download/{t}/{asset_name}"),
        None => format!("https://github.com/{repo}/releases/latest/download/{asset_name}"),
    };
    let mut candidates = vec![format!("{asset_url}.sha256")];
    if let Some(t) = tag {
        push_tag_checksum_candidates(&mut candidates, repo, t, asset_name);
    }
    if let Some(sha) = find_sha256_in_candidates(&candidates, asset_name, cancel)? {
        return Ok(build_spec(server_id, asset_url, sha, None));
    }
    Err(dl_err(format!(
        "No SHA-256 found for {asset_name}; enter URL and SHA-256 manually."
    )))
}

fn push_tag_checksum_candidates(
    candidates: &mut Vec<String>,
    repo: &str,
    tag: &str,
    asset_name: &str,
) {
    let base = format!("https://github.com/{repo}/releases/download/{tag}");
    for url in [
        format!("{base}/{asset_name}.sha256"),
        format!("https://github.com/{repo}/releases/expanded_assets/{tag}"),
        format!("{base}/sha256sums.txt"),
        format!("{base}/SHA256SUMS"),
    ] {
        if !candidates.contains(&url) {
            candidates.push(url);
        }
    }
}

fn find_sha256_in_candidates(
    candidates: &[String],
    asset_name: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<String>> {
    for cand in candidates {
        match read_allowlisted_text_bounded(cand, cancel, MAX_CHECKSUM_BYTES) {
            Ok(body) => {
                if let Some(sha) = parse_sha256_for_asset(&body, asset_name) {
                    return Ok(Some(sha));
                }
            }
            Err(LspError::DownloadCancelled) => return Err(LspError::DownloadCancelled),
            Err(_) => {}
        }
    }
    Ok(None)
}

fn build_spec(
    server_id: ServerId,
    asset_url: String,
    expected_sha256: String,
    expected_bytes: Option<u64>,
) -> LspDownloadSpec {
    LspDownloadSpec {
        server_id,
        binary_name: spec_for(server_id).binary_name.to_owned(),
        expected_sha256,
        expected_bytes,
        archive: archive_format_for_url(&asset_url),
        url: asset_url,
    }
}

fn parse_sha256_digest(digest: &str) -> Option<String> {
    let (prefix, hex) = digest.trim().split_once(':')?;
    if !prefix.eq_ignore_ascii_case("sha256") {
        return None;
    }
    let hex = hex.trim();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}
