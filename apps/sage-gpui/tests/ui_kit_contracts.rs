//! Contracts for the shared `crate::ui` parts:
//! 1. `toast` pushes exactly one toast with the given message/error flag and notifies observers.
//! 2. `copy_and_toast` writes the text to the clipboard and pushes a non-error toast.
//! 3. The saved "Reduce Motion" setting drives GPUI's reduced motion from launch.
//! 4. A switch turned back mid-slide continues from where it is, and never slides under
//!    reduced motion.
//! 5. The quit question takes and keeps focus, an abandoned press on a button does not arm Enter,
//!    and Escape or Cancel closes it without quitting.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext as _, Context, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::platform::label;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, WorkbenchState};
use sage_gpui::theme::SagePalette;
use sage_gpui::ui::{copy_and_toast, switch_control, toast};

fn open_runtime() -> BackendRuntime {
    let profile = std::env::temp_dir().join(format!("sage-ui-kit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile).expect("profile dir");
    BackendRuntime::open_in(profile).expect("open runtime")
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

#[gpui::test]
fn toast_and_copy_and_toast_contract(cx: &mut TestAppContext) {
    let state = cx.new(|_| WorkbenchState::new(open_runtime()));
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

#[gpui::test]
fn saved_reduce_motion_setting_applies_at_launch(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let runtime = open_runtime();
    for reduced in [true, false] {
        let mut appearance = runtime.settings().ui_appearance().unwrap();
        appearance.reduced_motion = reduced;
        runtime.settings().set_ui_appearance(appearance).unwrap();
        let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
        cx.add_window_view(|w, cx| WorkbenchView::new(state, w, cx));
        assert_eq!(cx.update(|cx| cx.reduce_motion()), reduced);
    }
}

struct SwitchHost(bool);

impl Render for SwitchHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(switch_control(
            "probe",
            self.0,
            SagePalette::dark(),
            |_, _, _| {},
        ))
    }
}

#[gpui::test]
fn switch_turned_back_mid_slide_continues_without_a_jump(cx: &mut TestAppContext) {
    let (host, vcx) = cx.add_window_view(|_, _| SwitchHost(false));
    let set = |vcx: &mut VisualTestContext, on| {
        host.update(vcx, |h, cx| {
            h.0 = on;
            cx.notify();
        });
        draw(vcx);
    };
    let wait = |vcx: &mut VisualTestContext, ms| {
        vcx.executor().advance_clock(Duration::from_millis(ms));
        draw(vcx);
    };
    let knob = |vcx: &mut VisualTestContext| {
        f32::from(vcx.debug_bounds("probe-knob").expect("knob").origin.x)
    };

    draw(vcx);
    let off = knob(vcx);
    set(vcx, true);
    wait(vcx, 60);
    let midway = knob(vcx);
    assert!(midway > off + 1.0 && midway < off + 13.0, "{midway}");
    set(vcx, false);
    assert!((knob(vcx) - midway).abs() < 1.0, "reversing must not jump");
    wait(vcx, 2_000);
    assert_eq!(knob(vcx), off);

    vcx.update(|_, cx| cx.set_reduce_motion(true));
    set(vcx, true);
    assert_eq!(knob(vcx), off + 14.0);
}

#[gpui::test]
fn quit_question_takes_focus_and_closes_without_quitting(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let state = cx.new(|_| WorkbenchState::new(open_runtime()));
    let view_state = state.clone();
    let (_view, vcx) = cx.add_window_view(|w, cx| WorkbenchView::new(view_state, w, cx));
    draw(vcx);
    let focused = |vcx: &mut VisualTestContext| vcx.update(|w, cx| w.focused(cx));
    let before = focused(vcx);

    for escape in [true, false] {
        state.update(vcx, |s, cx| {
            s.overlay = Some(ActiveOverlay::ConfirmQuit);
            cx.notify();
        });
        draw(vcx);
        let dialog = focused(vcx);
        assert!(dialog.is_some() && dialog != before);

        let stop = vcx.debug_bounds("confirm-quit-stop").expect("Stop & quit");
        let modal = vcx.debug_bounds("confirm-quit-modal").expect("dialog");
        let aside = modal.origin + point(px(6.0), px(6.0));
        vcx.simulate_mouse_down(stop.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(aside, MouseButton::Left, Modifiers::default());
        draw(vcx);
        assert_eq!(
            focused(vcx),
            dialog,
            "an abandoned press must not arm Enter"
        );

        for (chord, level) in [
            (label("cmd-1", "ctrl-1"), WorkbenchWindowMode::Surface),
            (label("cmd-3", "ctrl-3"), WorkbenchWindowMode::Editor),
            (label("cmd-2", "ctrl-2"), WorkbenchWindowMode::Agent),
        ] {
            vcx.simulate_keystrokes(chord);
            draw(vcx);
            draw(vcx);
            assert_eq!(state.read_with(vcx, |s, _| s.window_mode), level);
            assert_eq!(focused(vcx), dialog, "{chord} must not take focus");
        }

        if escape {
            vcx.simulate_keystrokes("escape");
        } else {
            let cancel = vcx.debug_bounds("confirm-quit-cancel").expect("Cancel");
            vcx.simulate_click(cancel.center(), Modifiers::default());
        }
        draw(vcx);
        assert!(state.read_with(vcx, |s, _| s.overlay.is_none()));
        assert!(vcx.debug_bounds("confirm-quit-modal").is_none());
        assert_ne!(focused(vcx), dialog);
    }
}
