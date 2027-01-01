//! Where the keyboard goes: to the message box of the chat in use, and back to it after a dialog.

use gpui::{
    AppContext as _, ClipboardItem, Entity, FocusHandle, Modifiers, TestAppContext,
    VisualTestContext, WindowHandle, point, px, size,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{ActiveOverlay, PendingSendSnapshot, WorkbenchState};
use sage_gpui_shell::shell::{WorkbenchView, register_keybindings};
use sage_test_support::TestTempDir;

const TERMINAL: &str = if cfg!(target_os = "macos") {
    "cmd-j"
} else {
    "ctrl-j"
};

const PASTE: &str = if cfg!(target_os = "macos") {
    "cmd-v"
} else {
    "ctrl-v"
};

struct Shown {
    folder: TestTempDir,
    state: Entity<WorkbenchState>,
    window: WindowHandle<WorkbenchView>,
}

impl Shown {
    fn open(cx: &mut TestAppContext) -> (Self, VisualTestContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            register_keybindings(cx);
        });
        let folder = TestTempDir::new("sage-chat-typing");
        let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
        let state = cx.new(|_| WorkbenchState::new(runtime));
        state.update(cx, |s, _| s.window_mode = WorkbenchWindowMode::Agent);
        let window = cx.add_window(|window, cx| WorkbenchView::new(state.clone(), window, cx));
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.simulate_resize(size(px(1280.0), px(800.0)));
        settle(&mut vcx);
        (
            Self {
                folder,
                state,
                window,
            },
            vcx,
        )
    }

    fn message_box(
        &self,
        is_second: bool,
        vcx: &mut VisualTestContext,
    ) -> (FocusHandle, String, bool, bool) {
        let shown = self
            .window
            .update(vcx, |view, _, cx| view.composer_snapshot(is_second, cx));
        shown.unwrap()
    }

    fn text(&self, is_second: bool, vcx: &mut VisualTestContext) -> String {
        self.message_box(is_second, vcx).1
    }

    fn change(
        &self,
        vcx: &mut VisualTestContext,
        change: impl FnOnce(&mut WorkbenchState, &mut gpui::Context<WorkbenchState>),
    ) {
        self.state.update(vcx, |s, cx| {
            change(s, cx);
            cx.notify();
        });
        settle(vcx);
    }

    fn show_two_chats(&self, vcx: &mut VisualTestContext) -> [String; 2] {
        let repo = self.folder.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let runtime = self.state.read_with(vcx, |s, _| s.runtime.clone());
        let project = runtime.create_project(&repo).unwrap().project.unwrap().id;
        let chats = [(); 2].map(|()| runtime.create_chat(&project).unwrap());
        self.change(vcx, |s, cx| {
            s.reload_bootstrap();
            s.select_chat_in_project(&project, chats[0].clone(), cx);
            s.open_chat_to_side(chats[1].clone(), cx);
        });
        chats
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    vcx.run_until_parked();
}

fn click(selector: &'static str, vcx: &mut VisualTestContext) {
    let target = vcx.debug_bounds(selector).expect(selector).center();
    vcx.simulate_click(target, Modifiers::default());
    settle(vcx);
}

fn focus(target: &FocusHandle, vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.focus(target, cx));
    settle(vcx);
}

fn press(keys: &str, vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes(keys);
    settle(vcx);
}

#[gpui::test]
fn escape_gives_the_keyboard_back_to_what_had_it(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    let control = vcx.update(|window, cx| {
        window.focus_next(cx);
        window.focused(cx).unwrap()
    });
    let message_box = shown.message_box(false, vcx).0;
    let focused = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.focused(cx));

    focus(&control, vcx);
    shown.change(vcx, |s, _| s.overlay = Some(ActiveOverlay::QuickOpen));
    press("escape", vcx);
    assert_eq!(shown.state.read_with(vcx, |s, _| s.overlay), None);
    assert_eq!(focused(vcx).as_ref(), Some(&control));

    shown.change(vcx, |s, cx| s.open_terminal_surface(cx));
    let terminal = shown
        .window
        .read_with(vcx, |view, cx| view.terminal_focus_handle(cx));
    let terminal = terminal.unwrap();
    focus(&terminal, vcx);
    shown.change(vcx, |s, cx| s.open_settings(cx));
    assert_ne!(focused(vcx).as_ref(), Some(&terminal));
    press("escape", vcx);
    assert!(!shown.state.read_with(vcx, |s, _| s.settings_page_open()));
    assert_eq!(focused(vcx).as_ref(), Some(&terminal));

    shown.change(vcx, |s, _| s.overlay = Some(ActiveOverlay::CommandPalette));
    shown.change(vcx, |s, cx| s.toggle_terminal(cx));
    press("escape", vcx);
    assert_eq!(
        focused(vcx).as_ref(),
        Some(&message_box),
        "the terminal has closed"
    );
}

#[gpui::test]
fn enter_on_a_command_runs_it_and_sends_nothing(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    shown.change(vcx, |s, _| {
        s.selected_harness_id = Some("claude-code".into())
    });
    let message_box = shown.message_box(false, vcx).0;
    focus(&message_box, vcx);
    press("/ p down up tab", vcx);
    assert!(!shown.message_box(false, vcx).2, "Tab only completes /plan");
    press("enter", vcx);
    assert!(shown.message_box(false, vcx).2);

    press("/ m o d e l enter", vcx);
    assert!(
        shown.message_box(false, vcx).3,
        "the list of models is open"
    );
    press("escape", vcx);
    focus(&message_box, vcx);
    shown.change(vcx, |s, cx| {
        s.set_overview_open(false, cx);
        s.toasts.clear();
    });
    press("/ o v e r v i e w enter", vcx);
    shown.state.read_with(vcx, |s, _| {
        assert!(s.overview_open);
        assert!(s.toasts.is_empty() && s.queued_prompts.is_empty());
    });
}

#[gpui::test]
fn a_draft_and_plan_mode_stay_with_their_chat(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    let [_, second] = shown.show_two_chats(vcx);
    for (is_second, keys) in [(false, "/ p l a n enter f o o"), (true, "b a r")] {
        let message_box = shown.message_box(is_second, vcx).0;
        focus(&message_box, vcx);
        press(keys, vcx);
    }
    let holds = |is_second, vcx: &mut VisualTestContext| {
        let (_, text, is_plan, _) = shown.message_box(is_second, vcx);
        (text, is_plan)
    };
    shown.change(vcx, |s, cx| s.swap_split_chats(cx));
    assert_eq!(holds(false, vcx), ("bar".into(), false));
    assert_eq!(holds(true, vcx), ("foo".into(), true));
    shown.change(vcx, |s, cx| s.close_split_slot(&second, cx));
    assert_eq!(holds(false, vcx), ("foo".into(), true));

    let set = |view: &mut WorkbenchView, window: &mut gpui::Window, cx: &mut gpui::Context<_>| {
        let area = view.primary_composer_textarea(cx);
        area.update(cx, |area, cx| area.set_value("foo漢", window, cx));
    };
    shown.window.update(vcx, set).unwrap();
    shown.change(vcx, |_, _| {});
    assert_eq!(
        shown.text(false, vcx),
        "foo漢",
        "half-typed characters stay"
    );
}

#[gpui::test]
fn typing_reaches_the_message_box_after_a_new_chat_and_after_a_list(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    vcx.update(|window, cx| window.blur(cx));
    shown.change(vcx, |s, cx| s.create_projectless_new_chat(cx));
    press("h i", vcx);
    assert_eq!(shown.text(false, vcx), "hi");
    click("comp-foot-proj-primary", vcx);
    press("x", vcx);
    press("escape", vcx);
    press("o k", vcx);
    assert_eq!(shown.text(false, vcx), "hiok");

    let is_open = |vcx: &VisualTestContext| shown.state.read_with(vcx, |s, _| s.right_pane_open);
    press(TERMINAL, vcx);
    assert!(is_open(vcx));
    vcx.update(|window, cx| window.blur(cx));
    settle(vcx);
    press(TERMINAL, vcx);
    assert!(!is_open(vcx));
}

#[gpui::test]
fn a_click_on_the_second_chat_sends_the_typing_there(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    let [first, second] = shown.show_two_chats(vcx);
    shown.change(vcx, |s, cx| {
        let agent = &mut s.harnesses[0];
        agent.install_state = "available".into();
        agent.version_checking = false;
        agent.binding_id.get_or_insert_with(|| "test".into());
        s.selected_harness_id = Some(agent.id.clone());
        s.chat_selections.clear();
        s.sidebar_collapsed = true;
        for chat in [&first, &second] {
            let sending = PendingSendSnapshot {
                raw_draft: "busy".into(),
                attachments: Vec::new(),
                chips: Vec::new(),
            };
            s.pending_sends.insert(chat.clone(), sending);
        }
        s.select_chat(first.clone(), cx);
    });
    click("comp-foot-proj-secondary", vcx);
    press("z z", vcx);
    assert_eq!(shown.text(true, vcx), "", "the search box has the keyboard");
    press("escape", vcx);
    shown.change(vcx, |s, cx| s.select_chat(first.clone(), cx));
    press("a", vcx);
    assert_eq!(shown.text(false, vcx), "a");

    let pane = vcx.debug_bounds("chat-pane-secondary").unwrap();
    let inside = point(pane.center().x, pane.top() + px(60.0));
    vcx.simulate_click(inside, Modifiers::default());
    settle(vcx);
    press("f o r b", vcx);
    assert_eq!(shown.text(true, vcx), "forb");
    press("enter", vcx);
    shown.state.read_with(vcx, |s, _| {
        assert_eq!(s.active_chat_id.as_ref(), Some(&second));
        assert!(s.queued_prompts_for(&first).is_empty());
        let waiting = s.queued_prompts_for(&second).iter();
        assert_eq!(waiting.map(|sent| &sent.text).collect::<Vec<_>>(), ["forb"]);
    });
    assert_eq!(shown.text(false, vcx), "a");
}

#[gpui::test]
fn a_long_paste_shows_its_end(cx: &mut TestAppContext) {
    let (shown, vcx) = &mut Shown::open(cx);
    shown.show_two_chats(vcx);
    let message_box = shown.message_box(false, vcx).0;
    focus(&message_box, vcx);
    let lines: Vec<_> = (1..=400).map(|line| format!("line {line}")).collect();
    let pasted = lines.join("\n");
    vcx.write_to_clipboard(ClipboardItem::new_string(pasted.clone()));
    press(PASTE, vcx);
    assert_eq!(shown.text(false, vcx), pasted);

    let tools = vcx.debug_bounds("comp-model-primary").unwrap();
    let last_line = point(tools.left() + px(30.0), tools.top() - px(18.0));
    vcx.simulate_click(last_line, Modifiers::default());
    settle(vcx);
    press("x", vcx);
    let text = shown.text(false, vcx);
    let changed = text.lines().position(|line| line.contains('x')).unwrap();
    assert!(changed >= 398, "line {} was shown", changed + 1);
}
