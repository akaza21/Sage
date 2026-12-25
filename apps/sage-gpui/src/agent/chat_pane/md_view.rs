//! `SelectableMarkdown` GPUI `RenderOnce` element backed by a retained `TextViewState`
//! scoped to `ActiveSelectionScope` and `RenderedFindRegistry`, with optional persistent
//! annotation marks (`annotations::marks`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ElementId, Entity, IntoElement, ParentElement as _, RenderOnce,
    ScrollHandle, SharedString, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::text::TextView;

use super::annotations::marks::{
    AnnotationMarks, LinkedSpans, PaintedMarks, link_annotation_marks, mark_index_from_url,
    mark_tooltip, occurrence_index_for_range, paint_marks, transcript_block_key,
};
use super::find_registry::RenderedFindRegistry;
use super::md_links::{MarkdownLinkTarget, handle_markdown_link_click, resolve_cached_link};
use super::md_style::{
    ShownFind, chat_text_view, scroll_handle_reveal_bounds, sync_retained_markdown,
    text_drawing_view,
};
use super::selection_scope::{
    ActiveSelectionScope, SelectionCaptureCallback, SelectionScope, scope_container,
};
use super::text_drawing::render_text_drawing;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// What Find in chat marks in one item: its words, and the part and place of the current match.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FindHighlight<'a> {
    pub(super) query: Option<&'a str>,
    pub(super) active: Option<(usize, usize)>,
    pub(super) jump_nonce: u64,
}

impl FindHighlight<'_> {
    pub(super) fn is_match(&self) -> bool {
        self.query.is_some()
    }

    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn frame(&self, body: Div, palette: &SagePalette) -> Div {
        if !self.is_match() {
            return body;
        }
        let body = body.px(px(10.0)).py(px(8.0)).rounded(px(10.0));
        let body = body.border_color(palette.accent);
        if self.is_active() {
            body.border_2()
        } else {
            body.border_1()
        }
    }
}

/// Scope-isolated rich Markdown element backed by a retained `Entity<TextViewState>`.
#[derive(IntoElement)]
pub struct SelectableMarkdown {
    id: ElementId,
    text: SharedString,
    scope: SelectionScope,
    preserve_soft_breaks: bool,
    keeps_lines: bool,
    state: Option<Entity<WorkbenchState>>,
    item: Option<(SharedString, usize)>,
    find: Option<ShownFind>,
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
            item: None,
            find: None,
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

    /// Makes this text part `segment` of `item_id`, which Find in chat can search and mark.
    pub(crate) fn find_in(
        mut self,
        item_id: &str,
        segment: usize,
        find: FindHighlight<'_>,
        scroll_handle: ScrollHandle,
    ) -> Self {
        self.item = Some((item_id.to_owned().into(), segment));
        self.find = find.query.map(|query| ShownFind {
            query: query.to_owned().into(),
            occurrence: (find.active).and_then(|(at, nth)| (at == segment).then_some(nth)),
            jump_nonce: find.jump_nonce,
        });
        self.reveal_in(scroll_handle)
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
        let has_find_query = self.find.is_some();
        let (text, linked_spans): (SharedString, LinkedSpans) = match &self.marks {
            Some(m) if !m.marks.is_empty() => {
                let (linked, spans) = link_annotation_marks(&self.text, &m.marks);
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
        let item = self.item.as_ref();
        let known_view = item.and_then(|(item_id, segment)| {
            RenderedFindRegistry::view_of(self.scope, item_id, *segment, cx)
        });
        let item_key = item.map(|(item_id, segment)| transcript_block_key(item_id, *segment));
        let (tv_state, columns) = sync_retained_markdown(
            &self.id,
            text,
            self.scope,
            self.preserve_soft_breaks,
            (self.find, known_view),
            window,
            cx,
        );
        if let Some((item_id, segment)) = self.item {
            RenderedFindRegistry::register_view(
                self.scope,
                &item_id,
                segment,
                tv_state.downgrade(),
                has_find_query,
                cx,
            );
        }
        let marks = self.marks.as_ref();
        let painted = paint_marks(&self.id, &tv_state, marks, &linked_spans, window, cx);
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
            self.marks.map(|marks| (marks, painted)),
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
    marks: Option<(AnnotationMarks, Entity<Option<PaintedMarks>>)>,
) -> AnyElement {
    let link_state = state.clone();
    let (marks, painted) = marks.unzip();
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
        .when_some(painted, |tv, painted| {
            tv.link_tooltip(move |url, window, cx| mark_tooltip(url, &painted, window, cx))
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
