use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{MAX_WEB_SOURCES, ToolDetail, WebSource},
};

use super::tool_input::{extract_raw_output_text, web_search_query};
use super::tool_snapshots::content_block_text;

pub(super) fn build_web_search_detail(
    update: &Map<String, Value>,
    input_summary: Option<&str>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let prev = match previous {
        Some(ToolDetail::WebSearch { query, sources }) => Some((query, sources)),
        _ => None,
    };
    let query = web_search_query(update)
        .or(input_summary)
        .and_then(|q| bounded_text::<512>("webQuery", q))
        .or_else(|| prev.map(|(q, _)| q.clone()))
        .or_else(|| SafeText::new("webQuery", "").ok())?;
    let mut parsed_sources = parse_web_sources_from_update(update);
    if parsed_sources.is_empty()
        && let Some((_, prev_sources)) = prev
    {
        parsed_sources = prev_sources.as_slice().to_vec();
    }
    if query.as_str().is_empty() && parsed_sources.is_empty() {
        return None;
    }
    Some(ToolDetail::WebSearch {
        query,
        sources: BoundedVec::new("webSources", parsed_sources).ok()?,
    })
}

pub(super) fn build_web_fetch_detail(
    update: &Map<String, Value>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let prev = match previous {
        Some(ToolDetail::WebFetch {
            url,
            title,
            content_type,
        }) => Some((url, title, content_type)),
        _ => None,
    };
    let raw_input = update.get("rawInput").and_then(Value::as_object);
    let raw_title = update
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title_url = raw_title
        .filter(|t| t.starts_with("http://") || t.starts_with("https://"))
        .and_then(|t| t.split_whitespace().next());
    let url = raw_input
        .and_then(|m| {
            ["url", "Url", "uri", "href"]
                .iter()
                .find_map(|k| m.get(*k).and_then(Value::as_str))
        })
        .or(title_url)
        .and_then(|u| bounded_required::<2048>("fetchUrl", u))
        .or_else(|| prev.map(|(u, _, _)| u.clone()))?;
    let content_type = raw_title
        .and_then(parse_parenthesized_mime)
        .and_then(|ct| bounded_text::<128>("contentType", ct))
        .or_else(|| prev.and_then(|(_, _, ct)| ct.clone()));
    let title = raw_title
        .filter(|t| {
            !t.eq_ignore_ascii_case("webfetch")
                && !t.eq_ignore_ascii_case("fetch_url")
                && !t.eq_ignore_ascii_case("read_url_content")
                && !t.starts_with("http://")
                && !t.starts_with("https://")
        })
        .and_then(|t| bounded_text::<256>("fetchTitle", t))
        .or_else(|| prev.and_then(|(_, t, _)| t.clone()));
    Some(ToolDetail::WebFetch {
        url,
        title,
        content_type,
    })
}

fn parse_parenthesized_mime(title: &str) -> Option<&str> {
    let open = title.rfind(" (")?;
    let rest = title.get(open + 2..)?.strip_suffix(')')?.trim();
    (rest.contains('/') && !rest.is_empty()).then_some(rest)
}

fn parse_web_sources_from_update(update: &Map<String, Value>) -> Vec<WebSource> {
    let mut sources = Vec::new();
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        for block in arr {
            if let Some(text) = content_block_text(block) {
                parse_title_url_pairs(text, &mut sources);
            }
        }
    }
    if sources.is_empty()
        && let Some(raw) = update.get("rawOutput").and_then(extract_raw_output_text)
    {
        parse_title_url_pairs(&raw, &mut sources);
    }
    sources
}

fn parse_title_url_pairs(text: &str, out: &mut Vec<WebSource>) {
    let mut pending_title: Option<&str> = None;
    for line in text.lines() {
        if out.len() >= MAX_WEB_SOURCES {
            break;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Title:") {
            let t = rest.trim();
            if !t.is_empty() {
                pending_title = Some(t);
            }
        } else if let Some(rest) = trimmed.strip_prefix("URL:") {
            let url_str = rest.trim();
            if !(url_str.starts_with("http://") || url_str.starts_with("https://"))
                || out.iter().any(|s| s.url.as_str() == url_str)
            {
                pending_title = None;
                continue;
            }
            let domain = extract_url_domain(url_str).unwrap_or(url_str);
            let title_raw = pending_title.take().unwrap_or(domain);
            if let (Some(title), Some(url), Some(domain)) = (
                bounded_text::<256>("webTitle", title_raw),
                bounded_required::<2048>("webUrl", url_str),
                bounded_text::<128>("webDomain", domain),
            ) {
                out.push(WebSource { title, url, domain });
            }
        }
    }
}

fn extract_url_domain(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.split('@').next_back()?;
    let host = host.split(':').next()?;
    let clean = host.strip_prefix("www.").unwrap_or(host);
    (!clean.is_empty()).then_some(clean)
}

pub(super) fn clip_clean(raw: &str, limit: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed.replace('\0', "");
    let mut end = clean.len().min(limit);
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    (!clean[..end].is_empty()).then(|| clean[..end].to_owned())
}

pub(super) fn bounded_text<const N: usize>(field: &'static str, raw: &str) -> Option<SafeText<N>> {
    SafeText::new(field, clip_clean(raw, N)?).ok()
}

pub(super) fn bounded_required<const N: usize>(
    field: &'static str,
    raw: &str,
) -> Option<RequiredText<N>> {
    RequiredText::new(field, clip_clean(raw, N)?).ok()
}
