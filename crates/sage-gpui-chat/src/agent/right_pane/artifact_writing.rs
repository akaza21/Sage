use gpui::{AnyElement, IntoElement as _, Pixels, ScrollHandle, px};

use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use sage_gpui_core::artifact_types::{ChatArtifact, UNSAVED_ARTIFACT_PREFIX};
pub(super) use sage_gpui_core::artifacts::unsaved_id;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::words;

use super::AgentRightPane;
use super::artifact_model::{is_media, markdown_fence_for};

const MAX_CODE_BYTES: usize = 64 * 1024;
const NEAR_END: Pixels = px(24.0);

#[derive(Default)]
pub(super) struct ArtifactReading {
    newest_unsaved: Option<String>,
    artifact_id: String,
    pub(super) text_id: String,
    pub(super) scroll: ScrollHandle,
    pub(super) toc_jump: Option<(usize, u64)>,
    toc_jump_nonce: u64,
    end: Pixels,
    shows_unsaved: bool,
    is_patch: bool,
}

impl ArtifactReading {
    pub(super) fn jump_to_heading(&mut self, line: usize) {
        self.toc_jump_nonce = self.toc_jump_nonce.wrapping_add(1).max(1);
        self.toc_jump = Some((line, self.toc_jump_nonce));
    }
    pub(super) fn follow(&mut self, newest_unsaved: Option<String>) -> Option<String> {
        if self.newest_unsaved == newest_unsaved {
            return None;
        }
        self.newest_unsaved = newest_unsaved;
        self.newest_unsaved.clone()
    }

    pub(super) fn saved_as(&mut self, artifact_id: &str) {
        if self.artifact_id.starts_with(UNSAVED_ARTIFACT_PREFIX) {
            artifact_id.clone_into(&mut self.artifact_id);
        }
    }

    pub(super) fn open(&mut self, artifact_id: &str) {
        if self.artifact_id != artifact_id {
            *self = Self {
                newest_unsaved: self.newest_unsaved.take(),
                artifact_id: artifact_id.to_owned(),
                text_id: format!("rp-art-text-{artifact_id}"),
                ..Self::default()
            };
        }
    }

    pub(super) fn show_unsaved(&mut self, is_patch: bool) {
        (self.shows_unsaved, self.is_patch) = (true, is_patch);
        let (top, end) = (self.scroll.offset().y, -self.scroll.max_offset().y);
        if !is_patch && top <= self.end.max(end) + NEAR_END {
            self.scroll.scroll_to_bottom();
        }
        self.end = end;
    }

    pub(super) fn keeps_code_until(&mut self, page_is_drawn: bool) -> bool {
        self.shows_unsaved &= !page_is_drawn;
        self.shows_unsaved
    }
}

fn last_lines(text: &str) -> &str {
    let start = text.len().saturating_sub(MAX_CODE_BYTES);
    let line_end = text.as_bytes()[start..].iter().position(|b| *b == b'\n');
    match line_end {
        Some(at) if start > 0 => &text[start + at + 1..],
        _ => text,
    }
}

pub(super) fn render_unsaved_text(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    p: &SagePalette,
) -> AnyElement {
    if is_media(sel.kind) {
        return words(13.0, p.text_muted, "It shows here when it is finished.").into_any_element();
    }
    let text = if pane.reading.is_patch {
        &sel.markdown
    } else {
        last_lines(&sel.markdown)
    };
    let code = format!("{}{}\n{text}", markdown_fence_for(text), sel.lang);
    SelectableMarkdown::new(
        pane.reading.text_id.clone(),
        code,
        SelectionScope::ArtifactPane,
    )
    .state(pane.state.clone())
    .into_any_element()
}
