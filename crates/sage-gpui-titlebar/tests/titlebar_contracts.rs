use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
    size,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::popover::BoundsCell;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SurfacePage, WorkbenchState};
use sage_gpui_core::titlebar_slot::{TitlebarSlots, notch_room};
use sage_gpui_titlebar::render_titlebar;
use sage_test_support::TestTempDir;

struct TitlebarHarness {
    state: Entity<WorkbenchState>,
    buttons: (BoundsCell, BoundsCell),
    changed: Rc<Cell<usize>>,
}

impl Render for TitlebarHarness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.changed.clone();
        let snap = self.state.read(cx);
        let slots = TitlebarSlots {
            state: self.state.clone(),
            editor_menus: div()
                .debug_selector(|| "injected-editor-menus".into())
                .w(px(80.0))
                .h(px(24.0))
                .into_any_element(),
            buttons: self.buttons.clone(),
            room: notch_room(snap, &self.buttons, window),
            notch_count: 0,
            on_buttons_changed: Rc::new(move |_, _| {
                changed.set(changed.get() + 1);
            }),
        };
        div()
            .w_full()
            .h_full()
            .child(render_titlebar(slots, window, cx))
    }
}

struct HarnessHandle<'a> {
    state: Entity<WorkbenchState>,
    buttons: (BoundsCell, BoundsCell),
    changed: Rc<Cell<usize>>,
    vcx: &'a mut VisualTestContext,
    _folder: TestTempDir,
}

impl HarnessHandle<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.vcx.run_until_parked();
            self.vcx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
    }

    fn read<R>(&mut self, f: impl FnOnce(&WorkbenchState) -> R) -> R {
        self.state.read_with(self.vcx, |s, _| f(s))
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.vcx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self
            .vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("expected selector `{selector}` to be visible"));
        self.vcx.simulate_click(bounds.center(), Modifiers::none());
        self.settle();
    }
}

fn with_harness<F>(cx: &mut TestAppContext, f: F)
where
    F: FnOnce(&mut HarnessHandle<'_>, &str, &[String]),
{
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-titlebar-contract");
    let repo = folder.join("repo");
    std::fs::create_dir(&repo).expect("create repo");
    let runtime = BackendRuntime::open_in(folder.join("profile")).expect("open runtime");
    let project_id = runtime
        .create_project(&repo)
        .expect("create project")
        .project
        .expect("project")
        .id;
    let chat_1 = runtime.create_chat(&project_id).expect("chat 1");
    let chat_2 = runtime.create_chat(&project_id).expect("chat 2");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let buttons = (BoundsCell::default(), BoundsCell::default());
    let changed = Rc::new(Cell::new(0));
    let (h_state, h_buttons, h_changed) = (state.clone(), buttons.clone(), changed.clone());
    let (_, vcx) = cx.add_window_view(move |_, cx| {
        cx.observe(&h_state, |_, _, cx| cx.notify()).detach();
        TitlebarHarness {
            state: h_state,
            buttons: h_buttons,
            changed: h_changed,
        }
    });
    let mut handle = HarnessHandle {
        state,
        buttons,
        changed,
        vcx,
        _folder: folder,
    };
    handle.vcx.simulate_resize(size(px(1400.0), px(800.0)));
    handle.settle();
    f(&mut handle, &project_id, &[chat_1, chat_2]);
}

#[gpui::test]
fn mode_switch_and_viewport_gated_chrome(cx: &mut TestAppContext) {
    with_harness(cx, |h, project_id, chats| {
        // Select a chat so Agent & Editor modes are active/non-dimmed.
        h.state.update(h.vcx, |s, cx| {
            s.select_chat_in_project(project_id, chats[0].clone(), cx);
            s.set_window_mode(WorkbenchWindowMode::Surface, cx);
            s.open_surface_page(SurfacePage::Now, cx);
        });
        h.settle();
        assert_eq!(h.read(|s| s.window_mode), WorkbenchWindowMode::Surface);
        assert!(!h.shows("titlebar-new-thread"));

        h.state.update(h.vcx, |s, cx| {
            s.open_surface_page(SurfacePage::Threads, cx);
        });
        h.settle();
        assert!(h.shows("titlebar-new-thread"));

        // Switch to Agent mode via titlebar mode-toggle button.
        h.click("mode-toggle-agent");
        assert_eq!(h.read(|s| s.window_mode), WorkbenchWindowMode::Agent);
        assert!(h.shows("titlebar-thread"));
        assert!(h.shows("titlebar-right-pane"));
        assert!(!h.shows("titlebar-chat-search"));
        assert!(!h.shows("titlebar-new-chat"));

        // Collapsing sidebar reveals chat search & new chat buttons.
        h.state.update(h.vcx, |s, cx| s.toggle_sidebar(cx));
        h.settle();
        assert!(h.shows("titlebar-chat-search"));
        assert!(h.shows("titlebar-new-chat"));

        // Switch to Editor mode via titlebar mode-toggle button.
        h.click("mode-toggle-editor");
        assert_eq!(h.read(|s| s.window_mode), WorkbenchWindowMode::Editor);
        assert!(h.shows("injected-editor-menus"));
        assert!(h.shows("titlebar-layout"));
        assert!(h.shows("titlebar-toggle-bottom-panel"));

        // Below 1240px (>= 860px): layout button hides, bottom panel button stays.
        h.vcx.simulate_resize(size(px(1000.0), px(800.0)));
        h.settle();
        assert!(!h.shows("titlebar-layout"));
        assert!(h.shows("titlebar-toggle-bottom-panel"));

        // Below 860px: bottom panel button also hides.
        h.vcx.simulate_resize(size(px(800.0), px(800.0)));
        h.settle();
        assert!(!h.shows("titlebar-layout"));
        assert!(!h.shows("titlebar-toggle-bottom-panel"));

        // Switch back to Surface mode via toggle.
        h.click("mode-toggle-surface");
        assert_eq!(h.read(|s| s.window_mode), WorkbenchWindowMode::Surface);
    });
}

#[gpui::test]
fn narrow_split_chat_toggle_and_bounds_cell_notification(cx: &mut TestAppContext) {
    with_harness(cx, |h, project_id, chats| {
        assert!(h.buttons.0.get().is_some());
        assert!(h.buttons.1.get().is_some());
        let initial_changes = h.changed.get();
        assert!(initial_changes >= 1);

        h.state.update(h.vcx, |s, cx| {
            s.open_chat_in_agent(project_id, chats[0].clone(), cx);
            assert!(s.open_chat_to_side_in_project(project_id, chats[1].clone(), cx));
        });
        h.settle();
        assert_eq!(
            h.read(|s| s.active_chat_id.clone()).as_deref(),
            Some(chats[1].as_str())
        );
        assert!(!h.shows("titlebar-other-chat"));

        // Resizing narrow hides the split slot, reveals `titlebar-other-chat`, and updates `BoundsCell`.
        let before_resize_changes = h.changed.get();
        h.vcx.simulate_resize(size(px(960.0), px(800.0)));
        h.settle();
        assert!(h.changed.get() > before_resize_changes);
        assert!(h.buttons.0.get().is_some());
        assert!(h.buttons.1.get().is_some());
        assert!(h.shows("titlebar-other-chat"));

        h.click("titlebar-other-chat");
        assert_eq!(
            h.read(|s| s.active_chat_id.clone()).as_deref(),
            Some(chats[0].as_str())
        );
        h.click("titlebar-other-chat");
        assert_eq!(
            h.read(|s| s.active_chat_id.clone()).as_deref(),
            Some(chats[1].as_str())
        );
    });
}

#[gpui::test]
fn global_recording_banner_shows_across_all_modes_and_stops_dictation(cx: &mut TestAppContext) {
    with_harness(cx, |h, project_id, chats| {
        assert!(!h.shows("titlebar-recording"));

        h.state.update(h.vcx, |s, cx| {
            s.select_chat_in_project(project_id, chats[0].clone(), cx);
            s.voice_state.dictating_chat_id = Some(chats[0].clone());
            s.voice_state.session_id = "rec-1".into();
            cx.notify();
        });
        h.settle();

        for mode in [
            WorkbenchWindowMode::Surface,
            WorkbenchWindowMode::Agent,
            WorkbenchWindowMode::Editor,
        ] {
            h.state.update(h.vcx, |s, cx| s.set_window_mode(mode, cx));
            h.settle();
            assert!(h.shows("titlebar-recording"), "missing banner in {mode:?}");
            assert!(
                h.shows("titlebar-recording-stop"),
                "missing stop button in {mode:?}"
            );
        }

        h.click("titlebar-recording-stop");
        assert!(!h.read(|s| s.is_recording()));
        assert!(!h.shows("titlebar-recording"));
    });
}
