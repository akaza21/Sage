use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::normalize_artifact_title;
use sage_core::artifacts::{ArtifactKind, ArtifactRecord, ArtifactSummary};
use sage_core::text::clip_utf8;
use sage_domain::repository::FileChange;
use sage_workbench_store::content_sha256_hex;

use crate::state::{ChatTurnFilter, LoadedChat, chat_edited_files_for_filter};

use super::artifact_model::ArtifactOrigin;
pub use crate::artifact_types::ChatArtifact;
use crate::artifact_types::collect_artifacts_from_turns;

pub const ARTIFACT_PAGE_SIZE: usize = 25;

const CONTENT_SEARCH_PREFIX_BYTES: usize = 2048;

pub(crate) fn kind_and_lang(kind: ArtifactKind, language: Option<&str>) -> (&'static str, &str) {
    use ArtifactKind as K;
    let name = match kind {
        K::Markdown => "Markdown",
        K::Mermaid => "Mermaid",
        K::Svg => "SVG",
        K::Html => "HTML",
        K::Csv => "CSV",
        K::Code => "Code",
        K::Image => "Image",
        K::Audio => "Audio",
        K::Video => "Video",
        K::Widget => "Widget",
    };
    let lang = if kind == K::Code {
        language
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("text")
    } else {
        kind.as_str()
    };
    (name, lang)
}

/// Converts a zero-body `ArtifactSummary` into a `ChatArtifact` without reading bodies (`#1386`).
pub fn summary_to_chat_artifact(
    summary: &ArtifactSummary,
    content_sha256: Option<String>,
) -> ChatArtifact {
    let (kind, lang) = kind_and_lang(summary.kind, summary.language.as_deref());
    let latest = u32::try_from(summary.version.max(1)).unwrap_or(1);
    ChatArtifact {
        id: summary.id.clone(),
        title: summary.title.clone(),
        kind,
        lang: lang.to_owned(),
        markdown: String::new(),
        version: latest,
        version_count: latest,
        summary: Some(summary.summary.clone()).filter(|s| !s.trim().is_empty()),
        from_db: true,
        origin: ArtifactOrigin::DbSummary {
            unresolved_annotations: summary.unresolved_annotation_count,
            content_sha256,
        },
        origin_turn: summary.turn_id.as_ref().map(|turn_id| (turn_id.clone(), 0)),
        origin_anchor: None,
        has_explicit_title: true,
        history: Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtifactGroup {
    Documents,
    Diagrams,
    Plans,
    PagesHtml,
    Data,
    Images,
}

impl ArtifactGroup {
    pub const ALL: [Self; 6] = [
        Self::Documents,
        Self::Diagrams,
        Self::Plans,
        Self::PagesHtml,
        Self::Data,
        Self::Images,
    ];

    pub const fn look(self) -> (&'static str, &'static str, AssetIcon) {
        match self {
            Self::Documents => ("documents", "Docs", AssetIcon::FileText),
            Self::Diagrams => ("diagrams", "Diagrams", AssetIcon::Layers),
            Self::Plans => ("plans", "Plans", AssetIcon::ListChecks),
            Self::PagesHtml => ("pages", "Pages & Widgets", AssetIcon::Globe),
            Self::Data => ("data", "Data & CSV", AssetIcon::LayoutGrid),
            Self::Images => ("images", "Media", AssetIcon::Images),
        }
    }
}

pub(crate) fn record_to_chat_artifact(record: &ArtifactRecord) -> ChatArtifact {
    let summary = &record.summary;
    let (kind, lang) = kind_and_lang(summary.kind, summary.language.as_deref());
    let latest = u32::try_from(summary.version.max(1)).unwrap_or(1);
    let version_count = u32::try_from(record.versions.len())
        .unwrap_or(latest)
        .max(latest);
    let version = u32::try_from(record.requested_version.max(1))
        .unwrap_or(latest)
        .clamp(1, version_count);
    ChatArtifact {
        id: summary.id.clone(),
        title: summary.title.clone(),
        kind,
        lang: lang.to_owned(),
        markdown: record.content.clone(),
        version,
        version_count,
        summary: Some(summary.summary.clone()).filter(|s| !s.trim().is_empty()),
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: summary.turn_id.as_ref().map(|turn_id| (turn_id.clone(), 0)),
        origin_anchor: None,
        has_explicit_title: true,
        history: Vec::new(),
    }
}
pub fn artifact_group_for_path(path: &str) -> Option<ArtifactGroup> {
    kind_and_lang_of_file(path).map(|(kind, lang)| artifact_group_for_kind(kind, &lang))
}

fn artifact_group_for_kind(kind: &str, lang: &str) -> ArtifactGroup {
    let l = lang.to_ascii_lowercase();
    match (kind, l.as_str()) {
        ("Plan", _) => ArtifactGroup::Plans,
        ("Diagram" | "Mermaid" | "SVG", _) | (_, "mermaid" | "mmd" | "svg") => {
            ArtifactGroup::Diagrams
        }
        ("HTML" | "Widget", _) | (_, "html" | "htm" | "widget") => ArtifactGroup::PagesHtml,
        ("CSV", _) | (_, "csv" | "tsv") => ArtifactGroup::Data,
        ("Image" | "Audio" | "Video", _)
        | (
            _,
            "image" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "audio" | "mp3" | "wav" | "ogg"
            | "flac" | "video" | "mp4" | "webm" | "mov",
        ) => ArtifactGroup::Images,
        _ => ArtifactGroup::Documents,
    }
}

fn group_of(art: &ChatArtifact) -> ArtifactGroup {
    artifact_group_for_kind(art.kind, &art.lang)
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn kind_and_lang_of_file(path: &str) -> Option<(&'static str, String)> {
    let (_, ext) = file_name(path).trim().rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let (kind, lang) = match ext.as_str() {
        "md" | "mdx" | "markdown" => ("Markdown", "markdown"),
        "pdf" => ("PDF", "pdf"),
        "mmd" | "mermaid" => ("Mermaid", "mermaid"),
        "svg" => ("SVG", "svg"),
        "html" | "htm" => ("HTML", "html"),
        "csv" | "tsv" => ("CSV", ext.as_str()),
        "png" | "jpg" | "jpeg" | "gif" | "webp" => ("Image", ext.as_str()),
        "mp4" | "webm" | "mov" => ("Video", ext.as_str()),
        "mp3" | "wav" | "ogg" | "flac" => ("Audio", ext.as_str()),
        _ => return None,
    };
    Some((kind, lang.to_owned()))
}

pub(crate) fn push_edited_file_artifacts(
    turns: &[sage_acp_store::TurnProjection],
    repo_changes: &[FileChange],
    seen_ids: &mut HashSet<String>,
    out: &mut Vec<ChatArtifact>,
    cap: usize,
) {
    for edited in
        chat_edited_files_for_filter(turns, ChatTurnFilter::AllTurns, repo_changes, None).1
    {
        if out.len() >= cap {
            break;
        }
        if edited
            .change
            .worktree_status
            .eq_ignore_ascii_case("deleted")
        {
            continue;
        }
        let rel = edited.change.resource.relative_path.as_str();
        let Some((kind, lang)) = kind_and_lang_of_file(rel) else {
            continue;
        };
        let id = format!("ws-file-{}:{rel}", edited.change.resource.root_id);
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        out.push(ChatArtifact {
            id,
            title: file_name(rel).to_owned(),
            kind,
            lang,
            markdown: String::new(),
            version: 1,
            version_count: 1,
            summary: Some(rel.to_owned()),
            from_db: false,
            origin: ArtifactOrigin::WorkspaceFile {
                resource: edited.change.resource,
                turn_id: edited.turn_id.clone(),
                turn_num: edited.turn_num,
            },
            origin_turn: Some((edited.turn_id, edited.turn_num)),
            origin_anchor: None,
            has_explicit_title: true,
            history: Vec::new(),
        });
    }
}

/// Checks whether a diagram in `out` matches `body`, using zero-body SHA-256 digests when the
/// DB artifact body has not been hydrated yet (`#1386`).
fn diagram_matches_body(
    existing: &ChatArtifact,
    body: &str,
    body_sha: &mut Option<String>,
) -> bool {
    if group_of(existing) != ArtifactGroup::Diagrams {
        return false;
    }
    if !existing.markdown.is_empty() {
        return existing.markdown.trim() == body;
    }
    if let Some(sha) = existing.content_sha256() {
        let computed = body_sha.get_or_insert_with(|| content_sha256_hex(body.as_bytes()));
        return sha == computed.as_str();
    }
    false
}

pub fn merge_chat_artifacts(
    db: &[ChatArtifact],
    loaded: Option<&LoadedChat>,
    repo_changes: &[FileChange],
    older_artifacts: &[ChatArtifact],
) -> Vec<ChatArtifact> {
    let mut transcript = loaded.map_or_else(Vec::new, |l| {
        collect_artifacts_from_turns(l.page.turns.as_slice())
    });
    let (older_files, older_drawings): (Vec<_>, Vec<_>) = older_artifacts
        .iter()
        .cloned()
        .partition(|art| matches!(art.origin, ArtifactOrigin::WorkspaceFile { .. }));
    transcript.extend(older_drawings);
    let mut out = db.to_vec();
    for art in &mut out {
        if let Some((tid, num @ 0)) = &mut art.origin_turn
            && let Some(t) = loaded
                .into_iter()
                .flat_map(|l| l.page.turns.as_slice())
                .find(|t| t.id.as_str() == tid)
        {
            *num = t.ordinal as usize + 1;
        }
    }
    let mut seen_ids: HashSet<String> = out.iter().map(|a| a.id.clone()).collect();
    for mut art in transcript {
        let (body, group, turn) = (
            art.markdown.trim(),
            group_of(&art),
            art.origin_turn.as_ref().map(|(id, _)| id),
        );
        if group == ArtifactGroup::Diagrams && !body.is_empty() {
            let mut body_sha = None;
            if let Some(at) = out
                .iter()
                .position(|k| diagram_matches_body(k, body, &mut body_sha))
            {
                out[at].origin_turn = out[at].origin_turn.take().or(art.origin_turn);
                out[at].origin_anchor = out[at].origin_anchor.take().or(art.origin_anchor);
                continue;
            }
        }
        let key = normalize_artifact_title(&art.title);
        let hit = (art.has_explicit_title && !key.is_empty()).then(|| {
            out.iter().position(|k| {
                !k.from_db
                    && k.has_explicit_title
                    && group_of(k) == group
                    && k.lang == art.lang
                    && !matches!(k.origin, ArtifactOrigin::WorkspaceFile { .. })
                    && normalize_artifact_title(&k.title) == key
                    && k.origin_turn.as_ref().map(|(id, _)| id) != turn
            })
        });
        if let Some(Some(at)) = hit {
            let kept = &mut out[at];
            if kept.history.is_empty() {
                kept.history.push(kept.markdown.clone());
            }
            kept.history.insert(0, art.markdown);
            let n = u32::try_from(kept.history.len()).unwrap_or(u32::MAX);
            (kept.version, kept.version_count) = (n, n);
        } else if seen_ids.insert(art.id.clone()) {
            if art.kind == "Plan" && out.iter().any(|k| k.kind == "Plan" && k.title == art.title) {
                art.title.push_str(" (earlier)");
            }
            out.push(art);
        }
    }

    if let Some(loaded) = loaded {
        push_edited_file_artifacts(
            loaded.page.turns.as_slice(),
            repo_changes,
            &mut seen_ids,
            &mut out,
            usize::MAX,
        );
    }
    for art in older_files {
        if seen_ids.insert(art.id.clone()) {
            out.push(art);
        }
    }
    out
}

/// Shared `Arc`-wrapped merge producing `Arc<[Arc<ChatArtifact>]>` for `SharedArtifactCatalog` (`#1388`).
pub fn merge_chat_artifacts_shared(
    db: &[Arc<ChatArtifact>],
    loaded: Option<&LoadedChat>,
    repo_changes: &[FileChange],
    older_artifacts: &[Arc<ChatArtifact>],
) -> Arc<[Arc<ChatArtifact>]> {
    let db_owned: Vec<ChatArtifact> = db.iter().map(|a| (**a).clone()).collect();
    let older_owned: Vec<ChatArtifact> = older_artifacts.iter().map(|a| (**a).clone()).collect();
    let merged = merge_chat_artifacts(&db_owned, loaded, repo_changes, &older_owned);
    merged.into_iter().map(Arc::new).collect()
}

pub struct CatalogSection<'a> {
    pub group: ArtifactGroup,
    pub total: usize,
    pub items: Vec<&'a ChatArtifact>,
}

pub struct ArtifactCatalogPage<'a> {
    pub group_counts: [(ArtifactGroup, usize); 6],
    pub sections: Vec<CatalogSection<'a>>,
    pub remaining: usize,
}

fn matches_query(
    art: &ChatArtifact,
    query: &str,
    db_search_hits: Option<&HashSet<String>>,
) -> bool {
    if query.is_empty() {
        return true;
    }
    if db_search_hits.is_some_and(|hits| hits.contains(&art.id)) {
        return true;
    }
    let content = clip_utf8(&art.markdown, CONTENT_SEARCH_PREFIX_BYTES);
    [&art.title, art.summary.as_deref().unwrap_or(""), content]
        .iter()
        .any(|text| text.to_ascii_lowercase().contains(query))
}

pub fn build_artifact_catalog_page<'a, T: std::borrow::Borrow<ChatArtifact>>(
    items: &'a [T],
    group_filter: Option<ArtifactGroup>,
    query: &str,
    page_limit: usize,
    db_search_hits: Option<&HashSet<String>>,
) -> ArtifactCatalogPage<'a> {
    let query = query.trim().to_ascii_lowercase();
    let mut groups = ArtifactGroup::ALL.map(|group| (group, Vec::new()));
    for art in items
        .iter()
        .map(std::borrow::Borrow::borrow)
        .filter(|art| matches_query(art, &query, db_search_hits))
    {
        groups[group_of(art) as usize].1.push(art);
    }
    let group_counts = groups
        .each_ref()
        .map(|(group, items)| (*group, items.len()));
    let mut room = page_limit.max(ARTIFACT_PAGE_SIZE);
    let mut remaining = 0;
    let mut sections = Vec::new();
    for (group, mut items) in groups {
        if group_filter.is_some_and(|only| only != group) {
            continue;
        }
        let total = items.len();
        items.truncate(room);
        room -= items.len();
        remaining += total - items.len();
        if !items.is_empty() {
            sections.push(CatalogSection {
                group,
                total,
                items,
            });
        }
    }
    ArtifactCatalogPage {
        group_counts,
        sections,
        remaining,
    }
}
