//! Keyboard commands and viewport scroll helpers of an open file in the Editor.

use std::collections::HashMap;

use gpui::{App, EntityId, Global, WeakEntity, actions};
use gpui_component::input::EditorState;
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::WorkbenchState;

use super::sides::SideTab;

pub(crate) const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [
        FindInFile,
        ReplaceInFile,
        FindNext,
        FindPrevious,
        ReplaceAllInFile,
        GoToLine,
        GoToSymbol,
        SaveFile,
        CloseFindBar
    ]
);

#[derive(Default)]
struct ActiveCodeEditors(HashMap<EntityId, Vec<(SideTab, WeakEntity<EditorState>)>>);

impl Global for ActiveCodeEditors {}

pub(super) fn sync_code_editors(
    state_id: EntityId,
    entries: Vec<(SideTab, WeakEntity<EditorState>)>,
    cx: &mut App,
) {
    let editors = cx.default_global::<ActiveCodeEditors>();
    if editors.0.len() >= 64 && !editors.0.contains_key(&state_id) {
        editors.0.clear();
    }
    let unchanged = editors.0.get(&state_id).is_some_and(|prev| {
        prev.len() == entries.len()
            && prev.iter().all(|(k, v)| {
                entries
                    .iter()
                    .any(|(ek, ev)| ek == k && ev.entity_id() == v.entity_id())
            })
    });
    if !unchanged {
        editors.0.insert(state_id, entries);
    }
}

pub(super) fn scroll_active_code_editor(
    state: &WorkbenchState,
    state_id: EntityId,
    lines_delta: i32,
    cx: &mut App,
) -> bool {
    if state.window_mode != WorkbenchWindowMode::Editor {
        return false;
    }
    let Some(tab_id) = state.active_editor_tab_id.as_ref() else {
        return false;
    };
    let target = (state.active_editor_side(), tab_id.clone());
    let editor = cx
        .try_global::<ActiveCodeEditors>()
        .and_then(|editors| editors.0.get(&state_id))
        .and_then(|list| list.iter().find(|(tab, _)| *tab == target))
        .and_then(|(_, weak)| weak.upgrade());
    let Some(editor) = editor else {
        return false;
    };
    editor.update(cx, |ed, cx| {
        let Some(height) = ed.line_height() else {
            return false;
        };
        let step = f64::from(f32::from(height)) * f64::from(lines_delta);
        ed.scroll_by_y_f64(step, cx);
        true
    })
}
