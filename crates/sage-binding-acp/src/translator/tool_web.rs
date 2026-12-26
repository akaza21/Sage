use sage_acp_core::MessageFields;
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{MAX_WEB_SOURCES, ToolDetail, WebSource},
};
use sage_core::text::clip_utf8;

use super::Fields;
use super::decode::{filled, first_string};
use super::tool_input::web_search_query;
use super::tool_snapshots::{content_block_text, extract_raw_output_text};

pub(super) fn build_web_search_detail(
    update: &Fields,
    input_summary: Option<&str>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let earlier = match previous {
        Some(ToolDetail::WebSearch { query, sources }) => Some((query, sources)),
        _ => None,
    };
    let query = web_search_query(update)
        .or(input_summary)
        .and_then(|query| bounded_text("webQuery", query))
        .or_else(|| earlier.map(|(query, _)| query.clone()));
    let mut sources = parse_web_sources(update);
    if let Some((_, known)) = earlier
        && sources.is_empty()
    {
        sources = known.as_slice().to_vec();
    }
    if query.as_ref().is_none_or(|query| query.as_str().is_empty()) && sources.is_empty() {
        return None;
    }
    Some(ToolDetail::WebSearch {
        query: query.or_else(|| SafeText::new("webQuery", "").ok())?,
        sources: BoundedVec::new("webSources", sources).ok()?,
    })
}

fn is_web_address(text: &str) -> bool {
    text.starts_with("http://") || text.starts_with("https://")
}

pub(super) fn build_web_fetch_detail(
    update: &Fields,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let (earlier_url, earlier_title, earlier_type) = match previous {
        Some(ToolDetail::WebFetch {
            url,
            title,
            content_type,
        }) => (Some(url), title.clone(), content_type.clone()),
        _ => (None, None, None),
    };
    let stated_title = update.text("title").and_then(filled);
    let (address, name) = match stated_title {
        Some(title) if is_web_address(title) => (title.split_whitespace().next(), None),
        title => (None, title),
    };
    let url = update
        .object("rawInput")
        .and_then(|input| first_string(input, &["url", "Url", "uri", "href"]))
        .or(address)
        .and_then(|url| RequiredText::new("fetchUrl", clip_clean(url, 2048)?).ok())
        .or_else(|| earlier_url.cloned())?;
    let is_tool_name = |title: &&str| {
        ["webfetch", "fetch_url", "read_url_content"]
            .iter()
            .any(|name| title.eq_ignore_ascii_case(name))
    };
    Some(ToolDetail::WebFetch {
        url,
        title: name
            .filter(|title| !is_tool_name(title))
            .and_then(|title| bounded_text("fetchTitle", title))
            .or(earlier_title),
        content_type: stated_title
            .and_then(parse_parenthesized_mime)
            .and_then(|kind| bounded_text("contentType", kind))
            .or(earlier_type),
    })
}

fn parse_parenthesized_mime(title: &str) -> Option<&str> {
    let open = title.rfind(" (")?;
    let rest = title.get(open + 2..)?.strip_suffix(')')?.trim();
    (rest.contains('/') && !rest.is_empty()).then_some(rest)
}

fn parse_web_sources(update: &Fields) -> Vec<WebSource> {
    let mut sources = Vec::new();
    let content = update.list("content").into_iter().flatten();
    for text in content.filter_map(content_block_text) {
        parse_title_url_pairs(text, &mut sources);
    }
    if sources.is_empty()
        && let Some(raw) = update.get("rawOutput").and_then(extract_raw_output_text)
    {
        parse_title_url_pairs(&raw, &mut sources);
    }
    sources
}

fn parse_title_url_pairs(text: &str, out: &mut Vec<WebSource>) {
    let mut pending_title = None;
    for line in text.lines() {
        if out.len() >= MAX_WEB_SOURCES {
            break;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Title:") {
            pending_title = filled(rest).or(pending_title);
        } else if let Some(rest) = trimmed.strip_prefix("URL:") {
            WebSource::push_unique(out, pending_title.take(), rest);
        }
    }
}

fn clip_clean(raw: &str, limit: usize) -> Option<String> {
    let clean = filled(raw)?.replace('\0', "");
    let clean = clip_utf8(&clean, limit);
    (!clean.is_empty()).then(|| clean.to_owned())
}

pub(super) fn bounded_text<const N: usize>(field: &'static str, raw: &str) -> Option<SafeText<N>> {
    SafeText::new(field, clip_clean(raw, N)?).ok()
}
