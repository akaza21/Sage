use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use sage_acp_core::UnsavedArtifact;
use sage_core::artifacts::ArtifactKind;

use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use crate::theme::SagePalette;
use crate::ui::words;

use super::AgentRightPane;
use super::artifact_catalog::kind_and_lang;
use super::artifact_model::{ArtifactOrigin, is_media, markdown_fence_for};
use super::artifacts::ChatArtifact;

const MAX_SHOWN_BYTES: usize = 64 * 1024;
const NEAR_END: Pixels = px(24.0);

#[derive(Default)]
pub(super) struct WritingView {
    artifact_id: Option<String>,
    scroll: ScrollHandle,
    end: Pixels,
}

impl WritingView {
    pub(super) fn follow(&mut self, artifact_id: Option<String>) -> Option<String> {
        if self.artifact_id == artifact_id {
            return None;
        }
        *self = Self {
            artifact_id,
            ..Self::default()
        };
        self.artifact_id.clone()
    }

    fn keep_end_in_view(&mut self) {
        let (top, end) = (self.scroll.offset().y, -self.scroll.max_offset().y);
        if top <= self.end.max(end) + NEAR_END {
            self.scroll.scroll_to_bottom();
        }
        self.end = end;
    }
}

pub(super) fn unsaved_id(unsaved: &UnsavedArtifact) -> String {
    let id = unsaved.artifact_id.clone();
    id.unwrap_or_else(|| format!("unsaved-{}", unsaved.tool_call_id))
}

pub(super) fn show_unsaved(
    catalog: &mut Vec<ChatArtifact>,
    unsaved: &[UnsavedArtifact],
    keeps_saved: impl Fn(&str) -> bool,
) {
    for artifact in unsaved {
        let id = unsaved_id(artifact);
        let origin = ArtifactOrigin::Writing {
            is_patch: artifact.is_patch,
        };
        let saved = catalog.iter_mut().find(|saved| saved.id == id);
        if let Some(saved) = saved {
            if !keeps_saved(&id) {
                if let Some(title) = &artifact.title {
                    saved.title.clone_from(title);
                }
                saved.markdown.clone_from(&artifact.content);
                saved.version_count = 1;
                saved.origin = origin.clone();
            }
            continue;
        }
        let kind = artifact.kind.unwrap_or(ArtifactKind::Markdown);
        let (kind, lang) = kind_and_lang(kind, artifact.language.as_deref());
        let title = artifact.title.clone();
        let new = ChatArtifact {
            id,
            title: title.unwrap_or_else(|| "New artifact".to_owned()),
            kind,
            lang: lang.to_owned(),
            markdown: artifact.content.clone(),
            version: 1,
            version_count: 1,
            summary: None,
            from_db: false,
            origin,
            origin_turn: None,
            origin_anchor: None,
        };
        catalog.insert(0, new);
    }
}

fn last_lines(text: &str) -> &str {
    let start = text.len().saturating_sub(MAX_SHOWN_BYTES);
    let line_end = text.as_bytes()[start..].iter().position(|b| *b == b'\n');
    match line_end {
        Some(at) if start > 0 => &text[start + at + 1..],
        _ => text,
    }
}

pub(super) fn render_writing_body(
    pane: &mut AgentRightPane,
    sel: &ChatArtifact,
    is_patch: bool,
    p: &SagePalette,
) -> AnyElement {
    let text = if is_patch {
        &sel.markdown
    } else {
        pane.writing.keep_end_in_view();
        last_lines(&sel.markdown)
    };
    let shown = if sel.kind == "Markdown" {
        text.to_owned()
    } else {
        let fence = markdown_fence_for(text);
        format!("{fence}{}\n{text}\n{fence}", sel.lang)
    };
    let body = if is_media(sel.kind) {
        words(13.0, p.text_muted, "It shows here when it is finished.").into_any_element()
    } else {
        SelectableMarkdown::new(
            format!("rp-art-writing-{}", sel.id),
            shown,
            SelectionScope::ArtifactPane,
        )
        .state(pane.state.clone())
        .into_any_element()
    };
    let scroller = div()
        .id("rp-artifact-writing")
        .debug_selector(|| "rp-artifact-writing".into())
        .size_full()
        .p(px(14.0))
        .text_size(px(13.5))
        .line_height(px(22.0))
        .text_color(p.text_primary)
        .overflow_y_scroll()
        .track_scroll(&pane.writing.scroll)
        .child(body);
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(scroller)
        .vertical_scrollbar(&pane.writing.scroll)
        .into_any_element()
}
