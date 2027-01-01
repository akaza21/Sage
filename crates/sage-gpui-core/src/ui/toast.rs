//! The one workbench toast helper; replaces per-surface `*_toast` wrappers.

use gpui::{App, ClipboardItem, Entity};

use crate::state::WorkbenchState;

/// Pushes a bounded workbench toast and re-renders the workbench.
pub fn toast(state: &Entity<WorkbenchState>, msg: impl Into<String>, is_error: bool, cx: &mut App) {
    let msg = msg.into();
    state.update(cx, |s, cx| {
        s.push_toast(msg, is_error);
        cx.notify();
    });
}

/// Copies `text` to the system clipboard and confirms it with a success toast.
pub fn copy_and_toast(
    state: &Entity<WorkbenchState>,
    text: impl Into<String>,
    msg: impl Into<String>,
    cx: &mut App,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    toast(state, msg, false, cx);
}
