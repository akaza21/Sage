//! Contracts for the shared `crate::ui` toast helpers:
//! 1. `toast` pushes exactly one toast with the given message/error flag and notifies observers.
//! 2. `copy_and_toast` writes the text to the clipboard and pushes a non-error toast.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AppContext as _, TestAppContext};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;
use sage_gpui::ui::{copy_and_toast, toast};

#[gpui::test]
fn toast_and_copy_and_toast_contract(cx: &mut TestAppContext) {
    let profile = std::env::temp_dir().join(format!("sage-ui-kit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile).expect("profile dir");
    let runtime = BackendRuntime::open_in(profile).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let notifies = Rc::new(Cell::new(0));
    let seen = notifies.clone();
    let _sub = cx.update(|cx| cx.observe(&state, move |_, _| seen.set(seen.get() + 1)));

    let last = |cx: &mut TestAppContext| {
        state.read_with(cx, |s, _| {
            let t = s.toasts.last().expect("toast pushed");
            (s.toasts.len(), t.message.clone(), t.is_error)
        })
    };

    cx.update(|cx| toast(&state, "Export failed", true, cx));
    assert_eq!(last(cx), (1, "Export failed".into(), true));
    assert_eq!(notifies.get(), 1, "toast must notify observers");

    cx.update(|cx| copy_and_toast(&state, "/tmp/a.rs", "Path copied", cx));
    assert_eq!(last(cx), (2, "Path copied".into(), false));
    assert_eq!(notifies.get(), 2, "copy_and_toast must notify observers");
    let clip = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(clip.as_deref(), Some("/tmp/a.rs"));
}
