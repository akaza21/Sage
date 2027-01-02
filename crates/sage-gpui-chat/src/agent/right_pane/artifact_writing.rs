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
    pub(super) last_unsaved_markdown: Option<String>,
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

    pub(super) fn show_unsaved(&mut self, is_patch: bool, markdown: &str) {
        (self.shows_unsaved, self.is_patch) = (true, is_patch);
        self.last_unsaved_markdown = Some(markdown.to_owned());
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

pub(super) fn render_code_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    current: &str,
    is_dirty: bool,
    p: &SagePalette,
    cx: &gpui::Context<AgentRightPane>,
) -> AnyElement {
    use gpui::{
        InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div, px,
        relative,
    };
    use gpui_component::button::{Button, ButtonVariants as _};
    use gpui_component::input::Textarea;
    use gpui_component::{Sizable as _, h_flex, v_flex};
    use gpui_kit_assets::IconName as AssetIcon;

    let (lines, chars) = (current.lines().count().max(1), current.chars().count());
    let gutter_open = pane.artifact_editor.code_gutter_open;
    let (source, color) = if is_dirty {
        ("Modified", p.accent_text)
    } else {
        ("Source", p.text_muted)
    };
    let toggle_btn = Button::new("rp-art-code-gutter-toggle")
        .debug_selector(|| "rp-art-code-gutter-toggle".into())
        .xsmall()
        .ghost()
        .icon(AssetIcon::MessageSquare)
        .label(if gutter_open {
            "Edit source"
        } else {
            "Line comments"
        })
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.code_gutter_open = !t.artifact_editor.code_gutter_open;
            cx.notify();
        }));
    let stats = words(11.0, p.text_dim, format!("{lines} lines · {chars} chars"))
        .font_family(sage_gpui_core::theme::MONO_FONT_FAMILY);
    let status = h_flex()
        .flex_shrink_0()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .gap(px(8.0))
                .child(words(11.0, color, source))
                .child(toggle_btn),
        )
        .child(stats);
    let body = if gutter_open {
        super::artifact_diff::render_code_comment_gutter(pane, sel, active_version, current, p, cx)
    } else {
        let ta = Textarea::new(&pane.artifact_editor.editor_input)
            .h(relative(1.0))
            .bordered(true)
            .font_family(sage_gpui_core::theme::MONO_FONT_FAMILY)
            .text_xs();
        div()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .child(ta)
            .into_any_element()
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .child(status)
        .child(body)
        .into_any_element()
}

pub(super) fn render_reading(
    pane: &AgentRightPane,
    body: AnyElement,
    on_selection: Option<crate::agent::chat_pane::selectable_md::SelectionCaptureCallback>,
    p: &SagePalette,
) -> AnyElement {
    use crate::agent::chat_pane::selectable_md::pane_scope_container;
    use gpui::{
        InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
        div,
    };
    use gpui_component::scroll::ScrollableElement as _;
    use sage_gpui_core::theme::ui_px;

    let scroller = div()
        .id("rp-artifact-preview")
        .debug_selector(|| "rp-artifact-preview".into())
        .size_full()
        .p(px(14.0))
        .text_size(ui_px(13.5))
        .line_height(ui_px(22.0))
        .text_color(p.text_primary)
        .overflow_y_scroll()
        .track_scroll(&pane.reading.scroll)
        .child(body);
    let scope = SelectionScope::ArtifactPane;
    pane_scope_container("rp-artifact-preview-scope", scope, on_selection)
        .size_full()
        .relative()
        .child(scroller)
        .vertical_scrollbar(&pane.reading.scroll)
        .into_any_element()
}
