//! `SelectableMarkdown` GPUI `RenderOnce` element backed by a retained `TextViewState`
//! scoped to `ActiveSelectionScope` and `RenderedFindRegistry`, with optional persistent
//! annotation marks (`annotations::marks`).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, Entity, IntoElement, ParentElement as _, RenderOnce, ScrollHandle,
    SharedString, Styled as _, Window, prelude::FluentBuilder as _,
};
use gpui_component::text::TextView;

use super::annotations::marks::{
    AnnotationMark, AnnotationMarks, clear_annotation_mark_highlights_if_set,
    link_annotation_marks_with_spans, mark_index_from_url, mark_tooltip,
    occurrence_index_for_range, sync_annotation_mark_highlights, transcript_block_key,
};
use super::find_registry::RenderedFindRegistry;
use super::md_links::{MarkdownLinkTarget, handle_markdown_link_click, resolve_cached_link};
use super::md_style::{
    FindSyncSpec, chat_text_view, scroll_handle_reveal_bounds, sync_retained_markdown,
    text_drawing_view,
};
use super::selection_scope::{
    ActiveSelectionScope, SelectionCaptureCallback, SelectionScope, scope_container,
};
use super::text_drawing::render_text_drawing;
use crate::state::WorkbenchState;

/// Scope-isolated rich Markdown element backed by a retained `Entity<TextViewState>`.
#[derive(IntoElement)]
pub struct SelectableMarkdown {
    id: ElementId,
    text: SharedString,
    scope: SelectionScope,
    preserve_soft_breaks: bool,
    keeps_lines: bool,
    state: Option<Entity<WorkbenchState>>,
    find_query: Option<SharedString>,
    active_find_occurrence: Option<usize>,
    find_jump_nonce: u64,
    find_item: Option<(SharedString, usize)>,
    reveal_scroll: Option<ScrollHandle>,
    on_selection_change: Option<SelectionCaptureCallback>,
    marks: Option<AnnotationMarks>,
}

impl SelectableMarkdown {
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        scope: SelectionScope,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            scope,
            preserve_soft_breaks: !matches!(scope, SelectionScope::ArtifactPane),
            keeps_lines: false,
            state: None,
            find_query: None,
            active_find_occurrence: None,
            find_jump_nonce: 0,
            find_item: None,
            reveal_scroll: None,
            on_selection_change: None,
            marks: None,
        }
    }

    /// Shows a single fenced text drawing unwrapped, with a scrollbar below it.
    pub fn keep_lines(mut self, keep: bool) -> Self {
        self.keeps_lines = keep;
        self
    }

    pub fn state(mut self, state: Entity<WorkbenchState>) -> Self {
        self.state = Some(state);
        self
    }

    pub fn find_highlight(
        mut self,
        query: Option<SharedString>,
        active_occurrence: Option<usize>,
    ) -> Self {
        self.find_query = query.filter(|q| !q.is_empty());
        self.active_find_occurrence = active_occurrence;
        self
    }

    pub fn find_jump_nonce(mut self, nonce: u64) -> Self {
        self.find_jump_nonce = nonce;
        self
    }

    pub fn find_item(mut self, item_id: impl Into<SharedString>, seg_idx: usize) -> Self {
        self.find_item = Some((item_id.into(), seg_idx));
        self
    }

    pub fn reveal_in(mut self, scroll_handle: ScrollHandle) -> Self {
        self.reveal_scroll = Some(scroll_handle);
        self
    }

    pub fn on_selection_change(mut self, callback: SelectionCaptureCallback) -> Self {
        self.on_selection_change = Some(callback);
        self
    }

    /// Paints persistent highlight marks over each annotation quote; hovering a mark shows its
    /// comment and clicking it calls `marks.on_click` with the annotation id.
    pub fn annotation_marks(mut self, marks: AnnotationMarks) -> Self {
        self.marks = Some(marks);
        self
    }
}

impl RenderOnce for SelectableMarkdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let _ = ActiveSelectionScope::ensure(cx);
        let has_find_query = self.find_query.is_some();
        let (text, linked_spans): (SharedString, Vec<Option<std::ops::Range<usize>>>) =
            match &self.marks {
                Some(m) if !m.marks.is_empty() => {
                    let (linked, spans) = link_annotation_marks_with_spans(&self.text, &m.marks);
                    (linked.into(), spans)
                }
                _ => (self.text, Vec::new()),
            };
        let on_selection = self.on_selection_change.map(|cb| {
            let src = text.clone();
            Rc::new(
                move |mut cap: Option<super::selection_scope::SelectionCapture>,
                      w: &mut Window,
                      cx: &mut App| {
                    if let Some(c) = cap.as_mut()
                        && c.occurrence.is_none()
                        && let Some(r) = &c.source_range
                    {
                        c.occurrence = Some(occurrence_index_for_range(
                            src.as_str(),
                            &c.selected_text,
                            r.start,
                        ));
                    }
                    cb(cap, w, cx);
                },
            ) as SelectionCaptureCallback
        });
        let scope_src = text.clone();
        let known_view = self.find_item.as_ref().and_then(|(item_id, segment)| {
            RenderedFindRegistry::views_for_item(self.scope, item_id, cx)
                .into_iter()
                .find_map(|(index, view)| (index == *segment).then_some(view))
        });
        let (tv_state, columns) = sync_retained_markdown(
            &self.id,
            text,
            self.scope,
            self.preserve_soft_breaks,
            FindSyncSpec {
                query: self.find_query,
                active_occurrence: self.active_find_occurrence,
                jump_nonce: self.find_jump_nonce,
                known_view,
            },
            window,
            cx,
        );
        let item_key = self
            .find_item
            .as_ref()
            .map(|(item_id, seg_idx)| transcript_block_key(item_id.as_str(), *seg_idx));
        if let Some((item_id, seg_idx)) = self.find_item {
            RenderedFindRegistry::register_view(
                self.scope,
                item_id.as_str(),
                seg_idx,
                tv_state.downgrade(),
                has_find_query,
                cx,
            );
        }
        let live_marks = self.marks.as_ref().map(|m| {
            let slot = window.use_keyed_state(
                SharedString::from(format!("smd-mark-live/{}", self.id)),
                cx,
                |_, _| Arc::<Vec<AnnotationMark>>::default(),
            );
            if *slot.read(cx) != m.marks {
                slot.update(cx, |cur, _| *cur = Arc::clone(&m.marks));
            }
            slot
        });
        if let Some(m) = &self.marks {
            sync_annotation_mark_highlights(
                &self.id,
                &tv_state,
                &m.marks,
                &linked_spans,
                window,
                cx,
            );
        } else {
            clear_annotation_mark_highlights_if_set(&self.id, &tv_state, window, cx);
        }
        ActiveSelectionScope::register_view_with_source(
            self.scope,
            tv_state.downgrade(),
            item_key,
            Some(scope_src.clone()),
            cx,
        );
        let selectable = ActiveSelectionScope::is_scope_selectable(self.scope, cx);
        let text_view = TextView::new(&tv_state).selectable(selectable);
        let pane_width = (self.reveal_scroll.as_ref()).map(|pane| pane.bounds().size.width);
        let text_view = connect_text_view(
            if self.keeps_lines {
                text_drawing_view(text_view)
            } else {
                chat_text_view(text_view, columns, pane_width)
            },
            self.scope,
            self.reveal_scroll,
            self.state,
            self.marks,
            live_marks,
        );
        let content = if self.keeps_lines {
            render_text_drawing(&self.id.to_string(), &scope_src, text_view, cx)
        } else {
            text_view
        };
        scope_container(self.id, self.scope, on_selection)
            .w_full()
            .child(content)
    }
}

/// Connects a styled `TextView` to safe link resolution/routing (`S-117`), optional
/// line-accurate reveal scrolling into an enclosing `ScrollHandle`, and annotation mark links
/// (hover card + click-to-focus) when `marks` is set.
fn connect_text_view(
    text_view: TextView,
    scope: SelectionScope,
    reveal_scroll: Option<ScrollHandle>,
    state: Option<Entity<WorkbenchState>>,
    marks: Option<AnnotationMarks>,
    live_marks: Option<Entity<Arc<Vec<AnnotationMark>>>>,
) -> AnyElement {
    let link_state = state.clone();
    let routes_clicks = state.is_some() || marks.is_some();
    text_view
        .when_some(link_state, |tv, st| {
            tv.link(move |link, cx| {
                let dead = mark_index_from_url(&link.url).is_none()
                    && resolve_cached_link(link.url.as_str(), &st, cx) == MarkdownLinkTarget::Dead;
                (!dead).then(|| link.clone())
            })
        })
        .when(routes_clicks, |tv| {
            tv.on_link_click(move |url, _, window, cx| {
                let mark = marks.as_ref().and_then(|m| {
                    let idx = mark_index_from_url(url)?;
                    Some((m.marks.get(idx)?.id.clone(), m.on_click.clone()))
                });
                match (mark, &state) {
                    (Some((id, on_click)), _) => on_click(&id, window, cx),
                    (None, Some(st)) => handle_markdown_link_click(url.as_str(), st, cx),
                    (None, None) => cx.open_url(url),
                }
            })
        })
        .when_some(live_marks, |tv, marks| {
            tv.link_tooltip(move |url, window, cx| mark_tooltip(url, &marks, window, cx))
        })
        .when_some(reveal_scroll, |tv, handle| {
            tv.on_reveal(move |line_bounds, window, cx| {
                if !super::scroll_owner::TranscriptScrollOwner::handle_markdown_reveal(
                    scope,
                    &handle,
                    line_bounds,
                    window,
                    cx,
                ) {
                    scroll_handle_reveal_bounds(scope, &handle, line_bounds, window, cx);
                }
            })
        })
        .into_any_element()
}
