//! `SelectableMarkdown` GPUI `RenderOnce` element backed by a retained `TextViewState`
//! scoped to `ActiveSelectionScope` and `RenderedFindRegistry`.

use gpui::{
    App, ElementId, Entity, IntoElement, ParentElement as _, RenderOnce, ScrollHandle,
    SharedString, Styled as _, Window,
};

use super::find_registry::RenderedFindRegistry;
use super::md_style::{FindSyncSpec, build_markdown_text_view, sync_retained_markdown};
use super::selection_scope::{
    ActiveSelectionScope, SelectionCaptureCallback, SelectionScope, scope_container,
};
use crate::state::WorkbenchState;

/// Scope-isolated rich Markdown element backed by a retained `Entity<TextViewState>`.
#[derive(IntoElement)]
pub struct SelectableMarkdown {
    id: ElementId,
    text: SharedString,
    scope: SelectionScope,
    preserve_soft_breaks: bool,
    state: Option<Entity<WorkbenchState>>,
    find_query: Option<SharedString>,
    active_find_occurrence: Option<usize>,
    find_jump_nonce: u64,
    find_item: Option<(SharedString, usize)>,
    reveal_scroll: Option<ScrollHandle>,
    on_selection_change: Option<SelectionCaptureCallback>,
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
            state: None,
            find_query: None,
            active_find_occurrence: None,
            find_jump_nonce: 0,
            find_item: None,
            reveal_scroll: None,
            on_selection_change: None,
        }
    }

    pub fn preserve_soft_breaks(mut self, preserve: bool) -> Self {
        self.preserve_soft_breaks = preserve;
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
}

impl RenderOnce for SelectableMarkdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let _ = ActiveSelectionScope::ensure(cx);
        let has_find_query = self.find_query.is_some();
        let tv_state = sync_retained_markdown(
            &self.id,
            self.text,
            self.scope,
            self.preserve_soft_breaks,
            FindSyncSpec {
                query: self.find_query,
                active_occurrence: self.active_find_occurrence,
                jump_nonce: self.find_jump_nonce,
            },
            window,
            cx,
        );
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
        ActiveSelectionScope::register_view(self.scope, tv_state.downgrade(), cx);
        let selectable = ActiveSelectionScope::is_scope_selectable(self.scope, cx);
        scope_container(self.id, self.scope, self.on_selection_change)
            .w_full()
            .child(build_markdown_text_view(
                &tv_state,
                self.scope,
                selectable,
                self.reveal_scroll,
                self.state,
            ))
    }
}
