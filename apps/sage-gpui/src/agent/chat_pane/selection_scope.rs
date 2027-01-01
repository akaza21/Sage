//! `gpui_component::Root` keeps one selection for the whole window, and a drag that ends beside the
//! text of one pane selects text in every pane at that height. So text can be selected only in the
//! pane with the selection and in the one under the pointer.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Div, ElementId, Entity, Global, InteractiveElement as _, MouseButton, Pixels, Point,
    Stateful, StatefulInteractiveElement as _, WeakEntity, Window, div,
};
use gpui_base::GlobalState;
use gpui_component::text::TextViewState;

use super::annotations::marks::{block_span, occurrence_index_for_range};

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

impl SelectionScope {
    pub fn chat(slot_tag: &str) -> Self {
        Self::ChatPane(ChatScopeSlot::from_tag(slot_tag))
    }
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
    /// Scoped transcript item/segment key (`item_id` or `item_id#sN`) when captured from one block,
    /// or the first and the last one (`item_id..item_id#sN`) from several parts of an item.
    pub source_item_id: Option<String>,
}

struct RegisteredScopeView {
    view: WeakEntity<TextViewState>,
    item_key: Option<String>,
}

pub type SelectionCaptureCallback = Rc<dyn Fn(Option<SelectionCapture>, &mut Window, &mut App)>;

/// The pane whose text can be selected, and what is selected there.
pub struct ActiveSelectionScope {
    active_scope: SelectionScope,
    hovered_scope: Option<SelectionScope>,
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
            hovered_scope: None,
            dragging_scope: None,
            views: HashMap::new(),
            last_capture: None,
            listeners: HashMap::new(),
        }
    }
}

impl ActiveSelectionScope {
    fn current(cx: &App) -> SelectionScope {
        cx.try_global::<Self>()
            .map_or_else(|| Self::default().active_scope, |state| state.active_scope)
    }

    pub(crate) fn is_scope_selectable(scope: SelectionScope, cx: &App) -> bool {
        let hovered = cx.try_global::<Self>().and_then(|it| it.hovered_scope);
        Self::current(cx) == scope || hovered == Some(scope)
    }

    pub(super) fn is_dragging(scope: SelectionScope, cx: &App) -> bool {
        (cx.try_global::<Self>()).is_some_and(|it| it.dragging_scope == Some(scope))
    }

    pub fn last_capture(cx: &App) -> Option<SelectionCapture> {
        cx.try_global::<Self>()?.last_capture.clone()
    }

    pub(super) fn set_listener(
        scope: SelectionScope,
        callback: SelectionCaptureCallback,
        cx: &mut App,
    ) {
        let state = cx.default_global::<Self>();
        state.listeners.insert(scope, callback);
    }

    pub(super) fn clear_listener(scope: SelectionScope, cx: &mut App) {
        cx.default_global::<Self>().listeners.remove(&scope);
    }

    pub(super) fn register_view(
        scope: SelectionScope,
        view: WeakEntity<TextViewState>,
        item_key: Option<String>,
        cx: &mut App,
    ) {
        let id = view.entity_id();
        let views = cx.default_global::<Self>().views.entry(scope).or_default();
        views.retain(|known| known.view.upgrade().is_some());
        let registered = RegisteredScopeView { view, item_key };
        match views.iter_mut().find(|known| known.view.entity_id() == id) {
            Some(known) => *known = registered,
            None => views.push(registered),
        }
    }

    pub fn selected_text_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> (String, Option<Range<usize>>) {
        Self::selected_in(scope, Point::default(), cx)
            .map(|capture| (capture.selected_text, capture.source_range))
            .unwrap_or_default()
    }

    fn selected_in(
        scope: SelectionScope,
        anchor_position: Point<Pixels>,
        cx: &App,
    ) -> Option<SelectionCapture> {
        let views = cx.try_global::<Self>()?.views.get(&scope)?;
        let selected: Vec<_> = (views.iter())
            .filter_map(|known| {
                let view = known.view.upgrade()?;
                let text = view.read(cx).selected_text().trim().to_owned();
                (!text.is_empty()).then_some((text, view, known))
            })
            .collect();
        let mut capture = SelectionCapture {
            selected_text: (selected.iter().map(|(text, ..)| text.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            anchor_position,
            scope,
            source_range: None,
            occurrence: None,
            source_item_id: None,
        };
        if let [(text, view, _)] = selected.as_slice() {
            let view = view.read(cx);
            let range = view.selected_source_range();
            capture.occurrence = range.as_ref().map(|range| {
                occurrence_index_for_range(view.rendered_text().source(), text, range.start)
            });
            capture.source_range = range;
        }
        let mut keys = selected.iter().map(|(.., known)| known.item_key.as_deref());
        if let Some(first) = keys.next().flatten() {
            let last = keys.next_back().unwrap_or(Some(first));
            capture.source_item_id = last.and_then(|last| block_span(first, last));
        }
        (!selected.is_empty()).then_some(capture)
    }

    /// Makes `scope` the one with the selection and clears what is selected elsewhere.
    fn press(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let state = cx.default_global::<Self>();
        let last = std::mem::replace(&mut state.active_scope, scope);
        (state.dragging_scope, state.hovered_scope) = (Some(scope), Some(scope));
        let capture = state.last_capture.take();
        let listener = capture.and_then(|capture| state.listeners.get(&capture.scope).cloned());
        let others = state.views.iter().filter(|(of, _)| **of != scope);
        let others: Vec<_> = others.flat_map(|(_, views)| live(views)).collect();
        clear_selections(others, cx);
        if let Some(listener) = listener {
            listener(None, window, cx);
        }
        if last != scope {
            window.refresh();
        }
    }

    /// Text under the pointer can be selected at once, also while another pane keeps its selection.
    fn hover(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let state = cx.default_global::<Self>();
        if state.dragging_scope.is_some() || state.hovered_scope.replace(scope) == Some(scope) {
            return;
        }
        let active = state.active_scope;
        if Self::selected_in(active, Point::default(), cx).is_none() {
            cx.default_global::<Self>().active_scope = scope;
        }
        window.refresh();
    }

    /// A drag that starts outside both panes would select text in both.
    fn press_outside(scope: SelectionScope, window: &mut Window, cx: &mut App) {
        let state = cx.default_global::<Self>();
        if state.hovered_scope == Some(scope) && state.active_scope != scope {
            state.active_scope = scope;
            GlobalState::suppress_text_selection(cx);
            window.refresh();
        }
    }

    fn finish_press(
        scope: SelectionScope,
        position: Point<Pixels>,
        on_selection: Option<SelectionCaptureCallback>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let dragging = &mut cx.default_global::<Self>().dragging_scope;
        if dragging.take_if(|dragging| *dragging == scope).is_none() {
            return;
        }
        window.refresh();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                Self::emit_capture(scope, position, on_selection.as_ref(), window, cx);
            });
        });
    }

    fn emit_capture(
        scope: SelectionScope,
        position: Point<Pixels>,
        on_selection: Option<&SelectionCaptureCallback>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if Self::current(cx) != scope {
            return;
        }
        let capture = Self::selected_in(scope, position, cx);
        let state = cx.default_global::<Self>();
        let has_changed = state.last_capture != capture;
        state.last_capture.clone_from(&capture);
        let listener = state.listeners.get(&scope).cloned();
        if has_changed {
            for callback in on_selection.into_iter().chain(&listener) {
                callback(capture.clone(), window, cx);
            }
        }
    }

    pub(crate) fn clear_scope(scope: SelectionScope, cx: &mut App) {
        let state = cx.default_global::<Self>();
        state.last_capture.take_if(|capture| capture.scope == scope);
        state.dragging_scope.take_if(|dragging| *dragging == scope);
        let views = state.views.get(&scope);
        let views = views.map(|views| live(views).collect()).unwrap_or_default();
        clear_selections(views, cx);
    }

    /// Removes all listeners, registered views, and transient capture/hover state for `scope`
    /// when its owning `ChatPane` releases (`#1421`).
    pub fn release_scope(scope: SelectionScope, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let state = cx.global_mut::<Self>();
        state.listeners.remove(&scope);
        state.views.remove(&scope);
        state.last_capture.take_if(|capture| capture.scope == scope);
        state.dragging_scope.take_if(|dragging| *dragging == scope);
        state.hovered_scope.take_if(|hovered| *hovered == scope);
    }

    /// Returns `(listener_count, registered_view_count)` for `scope` (contract test / leak probe).
    pub fn scope_entry_counts(scope: SelectionScope, cx: &App) -> (usize, usize) {
        let Some(state) = cx.try_global::<Self>() else {
            return (0, 0);
        };
        let listeners = usize::from(state.listeners.contains_key(&scope));
        let views = state.views.get(&scope).map_or(0, Vec::len);
        (listeners, views)
    }
}

fn live(views: &[RegisteredScopeView]) -> impl Iterator<Item = Entity<TextViewState>> {
    views.iter().filter_map(|known| known.view.upgrade())
}

fn clear_selections(views: Vec<Entity<TextViewState>>, cx: &mut App) {
    for view in views {
        view.update(cx, |view, cx| view.clear_selection(cx));
    }
}

/// Wraps any pane container so hover, press, and release inside padding/margins enforce `scope`.
pub fn scope_container(
    id: impl Into<ElementId>,
    scope: SelectionScope,
    on_selection: Option<SelectionCaptureCallback>,
) -> Stateful<Div> {
    let on_up = on_selection.clone();
    div()
        .id(id)
        .on_hover(move |hovered, window, cx| {
            if *hovered {
                ActiveSelectionScope::hover(scope, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            ActiveSelectionScope::press(scope, window, cx);
        })
        .on_mouse_up(MouseButton::Left, move |ev, window, cx| {
            ActiveSelectionScope::finish_press(scope, ev.position, on_up.clone(), window, cx);
        })
        .on_mouse_up_out(MouseButton::Left, move |ev, window, cx| {
            ActiveSelectionScope::finish_press(
                scope,
                ev.position,
                on_selection.clone(),
                window,
                cx,
            );
        })
}

/// The [`scope_container`] around everything a pane shows, which also notices a press beside it.
pub fn pane_scope_container(
    id: impl Into<ElementId>,
    scope: SelectionScope,
    on_selection: Option<SelectionCaptureCallback>,
) -> Stateful<Div> {
    scope_container(id, scope, on_selection).on_mouse_down_out(move |ev, window, cx| {
        if ev.button == MouseButton::Left {
            ActiveSelectionScope::press_outside(scope, window, cx);
        }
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
