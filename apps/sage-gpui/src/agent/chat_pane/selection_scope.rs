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
    App, Div, ElementId, Entity, Global, InteractiveElement as _, MouseButton, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement as _, WeakEntity, Window, div,
};
use gpui_component::text::TextViewState;

use super::annotations::marks::occurrence_index_for_range;

/// Identifies which split pane owns text selection in the Agent workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatScopeSlot {
    Primary,
    Secondary,
    Editor,
    Subagent,
}

impl ChatScopeSlot {
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "secondary" => Self::Secondary,
            "editor" => Self::Editor,
            "subagent" => Self::Subagent,
            _ => Self::Primary,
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
    /// Zero-based occurrence index of `selected_text` in the rendered Markdown source.
    pub occurrence: Option<usize>,
    /// Scoped transcript item/segment key (`item_id` or `item_id#sN`) when captured from one block.
    pub source_item_id: Option<String>,
}

struct RegisteredScopeView {
    view: WeakEntity<TextViewState>,
    item_key: Option<String>,
    source_text: Option<SharedString>,
}

/// Callback invoked when a selection gesture finishes or clears in a scope.
pub type SelectionCaptureCallback = Rc<dyn Fn(Option<SelectionCapture>, &mut Window, &mut App)>;

/// Single-authority selection ownership registry across Agent panes.
pub struct ActiveSelectionScope {
    active_scope: SelectionScope,
    dragging_scope: Option<SelectionScope>,
    views: HashMap<SelectionScope, Vec<RegisteredScopeView>>,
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

    pub(super) fn has_text(scope: SelectionScope, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|state| {
            state
                .last_capture
                .as_ref()
                .is_some_and(|capture| capture.scope == scope)
                || state.dragging_scope == Some(scope)
                    && !Self::selected_text_in_scope(scope, cx).0.is_empty()
        })
    }

    pub fn set_listener(scope: SelectionScope, callback: SelectionCaptureCallback, cx: &mut App) {
        Self::ensure(cx).listeners.insert(scope, callback);
    }

    pub fn clear_listener(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().listeners.remove(&scope);
        }
    }

    pub(crate) fn register_view_with_source(
        scope: SelectionScope,
        view: WeakEntity<TextViewState>,
        item_key: Option<String>,
        source_text: Option<SharedString>,
        cx: &mut App,
    ) {
        let target_id = view.entity_id();
        let entry = Self::ensure(cx).views.entry(scope).or_default();
        entry.retain(|reg| reg.view.upgrade().is_some());
        if let Some(existing) = entry
            .iter_mut()
            .find(|reg| reg.view.entity_id() == target_id)
        {
            existing.item_key = item_key;
            existing.source_text = source_text;
        } else {
            entry.push(RegisteredScopeView {
                view,
                item_key,
                source_text,
            });
        }
    }

    pub fn selected_text_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> (String, Option<Range<usize>>) {
        let (text, range, _, _) = Self::selected_details_in_scope(scope, cx);
        (text, range)
    }

    fn selected_details_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> (String, Option<Range<usize>>, Option<String>, Option<usize>) {
        let Some(views) = cx.try_global::<Self>().and_then(|s| s.views.get(&scope)) else {
            return (String::new(), None, None, None);
        };
        let mut parts: Vec<String> = Vec::new();
        let mut single_range: Option<Range<usize>> = None;
        let mut single_item: Option<String> = None;
        let mut single_occ: Option<usize> = None;
        for reg in views {
            let Some(entity) = reg.view.upgrade() else {
                continue;
            };
            let tv = entity.read(cx);
            let text = tv.selected_text();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                if parts.is_empty() {
                    single_range = tv.selected_source_range();
                    single_item = reg.item_key.clone();
                    single_occ = single_range
                        .as_ref()
                        .zip(reg.source_text.as_ref())
                        .map(|(r, src)| occurrence_index_for_range(src.as_str(), trimmed, r.start));
                } else {
                    single_range = None;
                    single_item = None;
                    single_occ = None;
                }
                parts.push(trimmed.to_owned());
            }
        }
        (parts.join("\n"), single_range, single_item, single_occ)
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

    pub fn hover_scope(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let current = Self::current(cx);
        if current == scope
            || cx
                .try_global::<Self>()
                .is_some_and(|s| s.dragging_scope.is_some())
            || !Self::selected_text_in_scope(current, cx).0.is_empty()
        {
            return;
        }
        Self::activate_scope(scope, window, cx);
    }

    pub fn begin_press(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let prev = Self::current(cx);
        let to_clear = Self::collect_other_scope_views(scope, cx);
        let clear_cb = {
            let state = Self::ensure(cx);
            state.dragging_scope = Some(scope);
            state.active_scope = scope;
            state
                .last_capture
                .take()
                .and_then(|_| state.listeners.get(&prev).cloned())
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

    pub fn finish_press(
        scope: SelectionScope,
        position: Point<Pixels>,
        on_selection: Option<SelectionCaptureCallback>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let should_capture = {
            let state = Self::ensure(cx);
            let matched = state.dragging_scope == Some(scope);
            if matched {
                state.dragging_scope = None;
            }
            matched
        };
        if !should_capture {
            return;
        }
        if !Self::emit_capture(scope, position, on_selection.clone(), window, cx) {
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
        let (selected_text, source_range, source_item_id, occurrence) =
            Self::selected_details_in_scope(scope, cx);
        let capture = (!selected_text.is_empty()).then_some(SelectionCapture {
            selected_text,
            anchor_position: position,
            scope,
            source_range,
            occurrence,
            source_item_id,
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

    pub fn clear_scope(scope: SelectionScope, cx: &mut App) {
        Self::clear_views(Some(scope), cx);
    }

    fn clear_views(target: Option<SelectionScope>, cx: &mut App) {
        let views: Vec<Entity<TextViewState>> = cx
            .try_global::<Self>()
            .map(|s| match target {
                Some(sc) => s
                    .views
                    .get(&sc)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.view.upgrade())
                    .collect(),
                None => s
                    .views
                    .values()
                    .flatten()
                    .filter_map(|r| r.view.upgrade())
                    .collect(),
            })
            .unwrap_or_default();
        if cx.has_global::<Self>() {
            let state = cx.global_mut::<Self>();
            if target.is_none()
                || state
                    .last_capture
                    .as_ref()
                    .is_some_and(|c| Some(c.scope) == target)
            {
                state.last_capture = None;
            }
            if target.is_none() || state.dragging_scope == target {
                state.dragging_scope = None;
            }
        }
        for view in views {
            view.update(cx, |tv, cx| tv.clear_selection(cx));
        }
    }

    fn collect_other_scope_views(keep: SelectionScope, cx: &mut App) -> Vec<Entity<TextViewState>> {
        let state = Self::ensure(cx);
        let mut out = Vec::new();
        for (&scope, list) in &mut state.views {
            list.retain(|reg| reg.view.upgrade().is_some());
            if scope != keep {
                out.extend(list.iter().filter_map(|reg| reg.view.upgrade()));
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

/// Returns the printable text carried by a plain (unmodified or Shift-only) key press
/// for transcript type-to-focus, ignoring shortcuts, control keys, and Space.
pub(super) fn printable_type_to_focus_text(ev: &gpui::KeyDownEvent) -> Option<&str> {
    let m = ev.keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    if ev.keystroke.key == "space" {
        return None;
    }
    if let Some(ch) = ev.keystroke.key_char.as_deref() {
        return (!ch.is_empty() && !ch.chars().any(char::is_control)).then_some(ch);
    }
    let key = ev.keystroke.key.as_str();
    (key.chars().count() == 1 && !key.chars().any(char::is_control)).then_some(key)
}
