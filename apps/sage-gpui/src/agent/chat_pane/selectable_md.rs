//! Pane-isolated selectable Markdown seam shared by `chat_pane` and `right_pane`.
//!
//! Root cause of cross-pane text selection bleed in `gpui-base 0.11.0`:
//! `gpui_component::Root` mounts a single window-wide `WindowSelectionState` with
//! `active_scope = TextSelectionScopeId(0)`. Every `TextView::markdown(...).selectable(true)`
//! registers into that shared scope during `paint()`. When a drag starts or ends near pane
//! padding, margins, or inter-block gaps, `WindowSelectionState::endpoint()` falls back to
//! `predecessor` (largest `bounds.top() <= position.y`) across ALL participants in scope `0`,
//! ignoring X coordinates — causing both Left Chat and Right Artifact panes to highlight together.
//!
//! Root-cause fix:
//! Track a single window-wide `ActiveSelectionScope` (`ChatPane(Primary | Secondary)` vs
//! `ArtifactPane`) and render only the active scope's `TextView`s with `.selectable(true)`.
//! Non-owning panes render `.selectable(false)`, so `gpui-base` sweeps them out of
//! `WindowSelectionState.participants` and clears their selection state. Hovering an idle pane
//! pre-arms it before `mouse_down` so the very first drag in any pane selects immediately without
//! bleeding into other panes.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Div, ElementId, Entity, Global, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, RenderOnce, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
};
use gpui_component::text::TextViewState;

pub use super::md_plain::{
    count_rendered_markdown_find_matches, find_case_insensitive_ranges,
    markdown_to_rendered_plain_text,
};
pub use super::md_preprocess::{
    ParsedPlanChecklist, PlanStepKind, format_plan_checklist_markdown,
    parse_plan_checklist_markdown, preprocess_chat_markdown,
};
use super::md_style::{build_markdown_text_view, sync_retained_markdown};

/// Identifies which split pane owns text selection in the Agent workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatScopeSlot {
    Primary,
    Secondary,
}

impl ChatScopeSlot {
    pub fn from_tag(tag: &str) -> Self {
        if tag == "secondary" {
            Self::Secondary
        } else {
            Self::Primary
        }
    }
}

/// Exclusive pane ownership scope for rich Markdown text selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionScope {
    ChatPane(ChatScopeSlot),
    ArtifactPane,
}

/// Captured non-empty text highlight emitted when the user finishes selecting text.
///
/// Consumed by the Artifact Preview / Chat Transcript floating Highlight-to-Annotate popover.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionCapture {
    pub selected_text: String,
    pub anchor_position: Point<Pixels>,
    pub scope: SelectionScope,
    pub source_range: Option<Range<usize>>,
}

/// Callback invoked when a selection gesture finishes or clears in a scope.
pub type SelectionCaptureCallback = Rc<dyn Fn(Option<SelectionCapture>, &mut Window, &mut App)>;

/// Single-authority selection ownership registry across Agent panes.
pub struct ActiveSelectionScope {
    active_scope: SelectionScope,
    dragging_scope: Option<SelectionScope>,
    views: HashMap<SelectionScope, Vec<WeakEntity<TextViewState>>>,
    last_capture: Option<SelectionCapture>,
    listeners: HashMap<SelectionScope, SelectionCaptureCallback>,
}

impl Global for ActiveSelectionScope {}

impl Default for ActiveSelectionScope {
    fn default() -> Self {
        Self {
            active_scope: SelectionScope::ChatPane(ChatScopeSlot::Primary),
            dragging_scope: None,
            views: HashMap::new(),
            last_capture: None,
            listeners: HashMap::new(),
        }
    }
}

impl ActiveSelectionScope {
    pub fn ensure(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    pub fn current(cx: &App) -> SelectionScope {
        cx.try_global::<Self>()
            .map_or(SelectionScope::ChatPane(ChatScopeSlot::Primary), |s| {
                s.active_scope
            })
    }

    pub fn is_scope_selectable(scope: SelectionScope, cx: &App) -> bool {
        Self::current(cx) == scope
    }

    pub fn last_capture(cx: &App) -> Option<SelectionCapture> {
        cx.try_global::<Self>().and_then(|s| s.last_capture.clone())
    }

    pub fn set_listener(scope: SelectionScope, callback: SelectionCaptureCallback, cx: &mut App) {
        Self::ensure(cx).listeners.insert(scope, callback);
    }

    pub fn clear_listener(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().listeners.remove(&scope);
        }
    }

    pub fn register_view(scope: SelectionScope, view: WeakEntity<TextViewState>, cx: &mut App) {
        let target_id = view.entity_id();
        let entry = Self::ensure(cx).views.entry(scope).or_default();
        entry.retain(|weak| weak.upgrade().is_some());
        if !entry.iter().any(|weak| weak.entity_id() == target_id) {
            entry.push(view);
        }
    }

    /// Collects the selected text (and single-view source range if available) within `scope`.
    pub fn selected_text_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> (String, Option<Range<usize>>) {
        let Some(state) = cx.try_global::<Self>() else {
            return (String::new(), None);
        };
        let Some(views) = state.views.get(&scope) else {
            return (String::new(), None);
        };
        let mut parts: Vec<String> = Vec::new();
        let mut single_range: Option<Range<usize>> = None;
        for weak in views {
            if let Some(entity) = weak.upgrade() {
                let tv = entity.read(cx);
                let text = tv.selected_text();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    if parts.is_empty() {
                        single_range = tv.selected_source_range();
                    } else {
                        single_range = None;
                    }
                    parts.push(trimmed.to_owned());
                }
            }
        }
        (parts.join("\n"), single_range)
    }

    /// Switches ownership to `scope`, clearing any selection in all other scopes.
    pub fn activate_scope(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let prev = Self::current(cx);
        let to_clear = Self::collect_other_scope_views(scope, cx);
        let old_listener = {
            let state = Self::ensure(cx);
            state.active_scope = scope;
            if prev != scope {
                let had_capture = state.last_capture.take().is_some();
                had_capture
                    .then(|| state.listeners.get(&prev).cloned())
                    .flatten()
            } else {
                None
            }
        };
        for view in to_clear {
            view.update(cx, |tv, cx| tv.clear_selection(cx));
        }
        if let Some(cb) = old_listener {
            cb(None, window, cx);
        }
        if prev != scope {
            window.refresh();
        }
    }

    /// Pre-arms `scope` on pointer hover when no drag or active selection exists in another pane.
    pub fn hover_scope(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let current = Self::current(cx);
        if current == scope {
            return;
        }
        if cx
            .try_global::<Self>()
            .is_some_and(|s| s.dragging_scope.is_some())
        {
            return;
        }
        let (active_text, _) = Self::selected_text_in_scope(current, cx);
        if !active_text.is_empty() {
            return;
        }
        Self::activate_scope(scope, window, cx);
    }

    /// Claims selection ownership when a primary mouse press begins in `scope`.
    pub fn begin_press(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let prev = Self::current(cx);
        let to_clear = Self::collect_other_scope_views(scope, cx);
        let clear_cb = {
            let state = Self::ensure(cx);
            state.dragging_scope = Some(scope);
            let cleared_capture = state.last_capture.take().is_some();
            state.active_scope = scope;
            cleared_capture
                .then(|| state.listeners.get(&prev).cloned())
                .flatten()
        };
        for view in to_clear {
            view.update(cx, |tv, cx| tv.clear_selection(cx));
        }
        if let Some(cb) = clear_cb {
            cb(None, window, cx);
        }
        if prev != scope {
            window.refresh();
        }
    }

    /// Finalizes a selection gesture in `scope` and captures any non-empty highlight.
    pub fn finish_press(
        scope: SelectionScope,
        position: Point<Pixels>,
        on_selection: Option<SelectionCaptureCallback>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let should_capture = {
            let state = Self::ensure(cx);
            if state.dragging_scope == Some(scope) {
                state.dragging_scope = None;
                true
            } else {
                false
            }
        };
        if !should_capture {
            return;
        }
        let captured_now = Self::emit_capture(scope, position, on_selection.clone(), window, cx);
        if !captured_now {
            window.refresh();
            window.on_next_frame(move |window, cx| {
                let _ = Self::emit_capture(scope, position, on_selection, window, cx);
            });
        }
    }

    fn emit_capture(
        scope: SelectionScope,
        position: Point<Pixels>,
        on_selection: Option<SelectionCaptureCallback>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if Self::current(cx) != scope {
            return false;
        }
        let (selected_text, source_range) = Self::selected_text_in_scope(scope, cx);
        let capture = (!selected_text.is_empty()).then_some(SelectionCapture {
            selected_text,
            anchor_position: position,
            scope,
            source_range,
        });
        let (changed, listener) = {
            let state = Self::ensure(cx);
            let changed = state.last_capture != capture;
            state.last_capture = capture.clone();
            (changed, state.listeners.get(&scope).cloned())
        };
        if changed {
            if let Some(cb) = on_selection {
                cb(capture.clone(), window, cx);
            }
            if let Some(cb) = listener {
                cb(capture.clone(), window, cx);
            }
        }
        capture.is_some()
    }

    /// Clears selection state within a single `scope`.
    pub fn clear_scope(scope: SelectionScope, cx: &mut App) {
        let views: Vec<Entity<TextViewState>> = cx
            .try_global::<Self>()
            .and_then(|s| s.views.get(&scope))
            .map(|list| list.iter().filter_map(WeakEntity::upgrade).collect())
            .unwrap_or_default();
        if cx.has_global::<Self>() {
            let state = cx.global_mut::<Self>();
            if state
                .last_capture
                .as_ref()
                .is_some_and(|c| c.scope == scope)
            {
                state.last_capture = None;
            }
            if state.dragging_scope == Some(scope) {
                state.dragging_scope = None;
            }
        }
        for view in views {
            view.update(cx, |tv, cx| tv.clear_selection(cx));
        }
    }

    /// Clears all tracked selections and cached capture across every scope.
    pub fn clear_all(cx: &mut App) {
        let views: Vec<Entity<TextViewState>> = cx
            .try_global::<Self>()
            .map(|s| {
                s.views
                    .values()
                    .flat_map(|list| list.iter().filter_map(WeakEntity::upgrade))
                    .collect()
            })
            .unwrap_or_default();
        if cx.has_global::<Self>() {
            let state = cx.global_mut::<Self>();
            state.last_capture = None;
            state.dragging_scope = None;
        }
        for view in views {
            view.update(cx, |tv, cx| tv.clear_selection(cx));
        }
    }

    fn collect_other_scope_views(keep: SelectionScope, cx: &mut App) -> Vec<Entity<TextViewState>> {
        let state = Self::ensure(cx);
        let mut out = Vec::new();
        for (&scope, list) in &mut state.views {
            list.retain(|weak| weak.upgrade().is_some());
            if scope != keep {
                for weak in list.iter() {
                    if let Some(entity) = weak.upgrade() {
                        out.push(entity);
                    }
                }
            }
        }
        out
    }
}

/// Wraps any pane container so hover, press, and release inside padding/margins enforce `scope`.
pub fn scope_container(
    id: impl Into<ElementId>,
    scope: SelectionScope,
    on_selection: Option<SelectionCaptureCallback>,
) -> Stateful<Div> {
    let on_up = on_selection.clone();
    let on_up_out = on_selection;
    div()
        .id(id)
        .on_hover(move |hovered, window, cx| {
            if *hovered {
                ActiveSelectionScope::hover_scope(scope, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            ActiveSelectionScope::begin_press(scope, window, cx);
        })
        .on_mouse_up(MouseButton::Left, move |ev, window, cx| {
            ActiveSelectionScope::finish_press(scope, ev.position, on_up.clone(), window, cx);
        })
        .on_mouse_up_out(MouseButton::Left, move |ev, window, cx| {
            ActiveSelectionScope::finish_press(scope, ev.position, on_up_out.clone(), window, cx);
        })
}

/// Scope-isolated rich Markdown element backed by a retained `Entity<TextViewState>`.
#[derive(IntoElement)]
pub struct SelectableMarkdown {
    id: ElementId,
    text: SharedString,
    scope: SelectionScope,
    find_query: Option<SharedString>,
    active_find_occurrence: Option<usize>,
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
            find_query: None,
            active_find_occurrence: None,
            reveal_scroll: None,
            on_selection_change: None,
        }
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
        let tv_state = sync_retained_markdown(
            &self.id,
            self.text,
            self.find_query,
            self.active_find_occurrence,
            window,
            cx,
        );
        ActiveSelectionScope::register_view(self.scope, tv_state.downgrade(), cx);
        let selectable = ActiveSelectionScope::is_scope_selectable(self.scope, cx);
        scope_container(self.id, self.scope, self.on_selection_change)
            .w_full()
            .child(build_markdown_text_view(
                &tv_state,
                selectable,
                self.reveal_scroll,
            ))
    }
}
