use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::TurnProjection;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::platform::label;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, SurfacePage, WorkbenchState};

struct Bench<'a> {
    rt: BackendRuntime,
    state: gpui::Entity<WorkbenchState>,
    project_id: String,
    chat_a: String,
    chat_b: String,
    vcx: &'a mut VisualTestContext,
    base: std::path::PathBuf,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        self.rt.shutdown_background_workers();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Bench<'_> {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.vcx.update(|w, cx| w.draw(cx).clear(cx));
            self.vcx.run_until_parked();
        }
    }

    fn press(&mut self, chord: &str) {
        self.vcx.simulate_keystrokes(chord);
        self.settle();
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.vcx.debug_bounds(selector).expect(selector);
        self.vcx
            .simulate_click(bounds.center(), Modifiers::default());
        self.settle();
    }

    fn read<T>(&mut self, read: impl FnOnce(&WorkbenchState) -> T) -> T {
        self.state.read_with(self.vcx, |s, _| read(s))
    }

    fn read_through(&self) -> i64 {
        let marks = self.rt.settings().chat_read_marks().unwrap().marks;
        marks
            .iter()
            .find(|mark| mark.chat_id == self.chat_a)
            .map_or(0, |mark| mark.read_through)
    }

    fn project_turn(&mut self, turn: &SageTurnId, session: &SageAgentSessionId, state: TurnState) {
        let (project_id, chat_id) = (self.project_id.clone(), self.chat_a.clone());
        let mut page = self.rt.load_chat_page(&project_id, &chat_id).unwrap();
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: turn.clone(),
            session_id: session.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 10,
            updated_at: 20,
            terminal_at: (state == TurnState::Completed).then_some(20),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::default(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        };
        page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
        self.state.update(self.vcx, |s, cx| {
            s.apply_chat_page_update(&project_id, &chat_id, page, true, cx);
        });
    }

    fn place(&mut self) -> (WorkbenchWindowMode, SurfacePage) {
        self.read(|s| (s.window_mode, s.surface_page))
    }
}

fn open_bench(cx: &mut TestAppContext) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-surface-{}", uuid::Uuid::new_v4()));
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = project.id.clone();
    let chat_a = rt.create_chat(&project_id).unwrap();
    let chat_b = rt.create_chat(&project_id).unwrap();
    let (state_rt, state_chat) = (rt.clone(), chat_a.clone());
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(state_rt);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Surface, "new profile");
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(project);
        s.select_chat(state_chat, cx);
        s
    });
    let view_state = state.clone();
    let (_view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(view_state, w, cx));
    vcx.simulate_resize(size(px(1440.0), px(900.0)));
    let mut bench = Bench {
        rt,
        state,
        project_id,
        chat_a,
        chat_b,
        vcx,
        base,
    };
    bench.settle();
    bench
}

#[gpui::test]
fn one_back_returns_to_the_surface_page_left_for_agent(cx: &mut TestAppContext) {
    use WorkbenchWindowMode::{Agent, Editor, Surface};
    let mut bench = open_bench(cx);
    let back = label("cmd-[", "alt-left");
    let forward = label("cmd-]", "alt-right");

    bench.press(label("cmd-1", "ctrl-1"));
    assert_eq!(bench.place(), (Surface, SurfacePage::Now));
    assert!(bench.vcx.debug_bounds("surface-page-now").is_some());
    bench.click("surface-rail-projects");
    bench.click("surface-rail-recents");
    assert!(bench.vcx.debug_bounds("surface-page-recents").is_some());
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-2", "ctrl-2"));
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-3", "ctrl-3"));
    assert_eq!(bench.place().0, Editor);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    let (state, project_id, chat_b) = (
        bench.state.clone(),
        bench.project_id.clone(),
        bench.chat_b.clone(),
    );
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_b.clone(), cx));
    });
    bench.settle();
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));
    bench.press(forward);
    assert_eq!(bench.place().0, Agent);
    assert_eq!(bench.read(|s| s.active_chat_id.clone()), Some(chat_b));
    bench.press(back);

    bench.press(label("cmd-n", "ctrl-n"));
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.click("surface-open-in-agent");
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));
}

#[gpui::test]
fn a_new_thread_from_now_stays_there_unless_asked_to_open(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let state = bench.state.clone();
    state.update(bench.vcx, |s, cx| {
        s.harnesses = serde_json::from_value(serde_json::json!([{
            "id": "test-harness", "name": "Test", "description": "", "installState": "available",
            "source": "builtin", "transport": "acp", "bindingId": "test-binding"
        }]))
        .unwrap();
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
    });
    bench.settle();
    assert!(bench.vcx.debug_bounds("now-welcome").is_some());

    bench.vcx.simulate_input("Fix the login test");
    bench.press("enter");
    assert_eq!(
        bench.place(),
        (WorkbenchWindowMode::Surface, SurfacePage::Now)
    );
    assert!(bench.vcx.debug_bounds("now-welcome").is_none());
    let sent = bench.read(|s| {
        let mut sends = s.pending_send_turns.values();
        sends.next().map(|send| send.display_text.clone())
    });
    assert_eq!(sent.as_deref(), Some("Fix the login test"));
    let chat_a = bench.chat_a.clone();
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()),
        Some(chat_a.clone())
    );

    bench.vcx.simulate_input("Rename the settings page");
    bench.press("ctrl-enter");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let opened = bench.read(|s| s.active_chat_id.clone()).unwrap();
    assert!(opened != chat_a && bench.read(|s| s.pending_send_turns.contains_key(&opened)));
}

#[gpui::test]
fn surface_keeps_its_own_rail_opens_settings_and_survives_a_restart(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.click("mode-toggle-surface");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Surface);

    let agent_sidebar_collapsed = bench.read(|s| s.sidebar_collapsed);
    let closed = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    bench.press(label("cmd-b", "ctrl-b"));
    let open = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    assert!(open.size.width > closed.size.width * 4.0);
    assert_eq!(open.origin, closed.origin);
    assert_eq!(bench.read(|s| s.sidebar_collapsed), agent_sidebar_collapsed);

    bench.click("surface-rail-settings");
    assert_eq!(
        bench.read(|s| s.overlay),
        Some(ActiveOverlay::SettingsModal)
    );
    bench.press("escape");
    assert_eq!(bench.read(|s| s.overlay), None);
    assert_eq!(bench.place().0, WorkbenchWindowMode::Surface);

    bench.read(|s| s.flush_layout_persistence());
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert_eq!(reopened.window_mode, WorkbenchWindowMode::Surface);
}

#[gpui::test]
fn chat_finished_behind_surface_stays_unread_until_agent_shows_it(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let turn = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let session = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    bench.press(label("cmd-1", "ctrl-1"));
    let read_before = bench.read_through();

    bench.project_turn(&turn, &session, TurnState::Running);
    bench.project_turn(&turn, &session, TurnState::Completed);
    assert_eq!(bench.read_through(), read_before);

    bench.press(label("cmd-n", "ctrl-n"));
    assert_eq!(bench.read_through(), read_before);
    bench.press(label("cmd-1", "ctrl-1"));

    let (state, project_id, chat_b) = (
        bench.state.clone(),
        bench.project_id.clone(),
        bench.chat_b.clone(),
    );
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_b, cx));
    });
    assert_eq!(bench.read_through(), read_before);

    let (project_id, chat_a) = (bench.project_id.clone(), bench.chat_a.clone());
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_a, cx));
    });
    assert!(bench.read_through() > read_before);
}

#[gpui::test]
fn returning_to_agent_marks_the_chat_it_shows_read(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-1", "ctrl-1"));
    let read_before = bench.read_through();
    bench.press(label("cmd-2", "ctrl-2"));
    assert!(bench.read_through() > read_before);
}
