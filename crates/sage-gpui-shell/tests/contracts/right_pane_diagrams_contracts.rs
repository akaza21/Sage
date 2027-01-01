use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px};
use gpui_component::Root;
use sage_browser::BROWSING_HISTORY_FILE_NAME;
use sage_gpui_chat::agent::AgentView;
use sage_gpui_chat::agent::artifact_surface::{lens_after_artifact, shown_tabs};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{BrowserSettingsTarget, RightPaneLens, WorkbenchState};
use sage_gpui_core::terminal::TerminalDock;
use sage_gpui_shell::settings::SettingsView;
use sage_test_support::TestTempDir;
use sage_workbench_store::{HistoryDb, HistoryWrite, HistoryWriter};

#[test]
fn a_new_artifact_never_takes_over_the_tab_in_use() {
    let artifacts = RightPaneLens::Artifacts;
    let browser = RightPaneLens::Browser(1);
    for (case, was_open, active, clicked, next) in [
        ("browser", true, browser, false, browser),
        (
            "changes",
            true,
            RightPaneLens::Changes,
            false,
            RightPaneLens::Changes,
        ),
        ("closed pane", false, browser, false, artifacts),
        ("empty tab", true, RightPaneLens::NewTab, false, artifacts),
        ("clicked", true, browser, true, artifacts),
    ] {
        let shown = lens_after_artifact(was_open, active, artifacts, clicked);
        assert_eq!(shown, next, "{case}");
    }
    let (changes, empty) = (RightPaneLens::Changes, RightPaneLens::NewTab);
    assert_eq!(shown_tabs(&[changes], empty), [changes, empty]);
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn the_preview_of_a_browser_tab_leaves_and_does_not_come_back(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-tab-preview");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let hovered = state.update(cx, |state, cx| {
        state.right_pane_open = true;
        let hovered = state.open_new_browser_tab(None, cx).unwrap();
        state.open_new_browser_tab(None, cx);
        hovered
    });
    let window = cx.add_window(|window, cx| {
        let terminal = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), terminal, window, cx));
        Root::new(agent, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    draw(vcx);
    let tab = vcx.debug_bounds(format!("rp-tab-browser-{hovered}").leak());
    let tab = tab.unwrap().center();
    let outside = point(px(80.), px(260.));
    let shown =
        |vcx: &mut VisualTestContext| vcx.debug_bounds("rp-browser-tab-hover-preview").is_some();
    let hover = |vcx: &mut VisualTestContext| {
        vcx.simulate_mouse_move(tab, None, Modifiers::none());
        draw(vcx);
        assert!(shown(vcx));
    };
    hover(vcx);
    let took_escape = vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx));
    assert!(!took_escape, "Escape belongs to the page");
    vcx.simulate_click(outside, Modifiers::none());
    draw(vcx);
    assert!(!shown(vcx));
    hover(vcx);
    state.update(vcx, |state, cx| {
        state.open_browser_settings(BrowserSettingsTarget::History, cx);
    });
    draw(vcx);
    vcx.simulate_mouse_move(outside, None, Modifiers::none());
    state.update(vcx, |state, cx| {
        state.overlay = None;
        cx.notify();
    });
    draw(vcx);
    assert!(!shown(vcx), "closing Settings brought it back");
}

#[gpui::test]
fn the_history_shows_a_page_once_a_day(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-history-page");
    let now = sage_core::time::now_millis();
    let visits = [
        ("https://twice.example/", 5_000),
        ("https://twice.example/", 1_000),
        ("https://once.example/", 1_000),
        ("https://twice.example/", 90_000_000),
    ];
    let visits = visits.map(|(url, ago)| HistoryWrite::Visit {
        tab: format!("tab-{ago}"),
        url: url.into(),
        title: None,
        visited_at: now - ago,
        same_document: false,
    });
    let file = folder.join(BROWSING_HISTORY_FILE_NAME);
    let mut history = HistoryDb::open(file.to_str().unwrap()).unwrap();
    let mut writer = HistoryWriter::default();
    history.apply(&mut writer, &visits, now).unwrap();
    drop(history);

    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let history = state.read_with(cx, |state, _| state.runtime.browsing_history());
    state.update(cx, |state, cx| {
        state.open_browser_settings(BrowserSettingsTarget::History, cx);
    });
    let shown_state = state.clone();
    let window = cx.add_window(|window, cx| {
        let settings = cx.new(|cx| SettingsView::new(shown_state, window, cx));
        Root::new(settings, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    draw(vcx);
    draw(vcx);
    let mut shown = |row| {
        let row = format!("browser-history-row-{row}").leak();
        vcx.debug_bounds(row).is_some()
    };
    assert_eq!([1, 2, 3, 4].map(&mut shown), [false, true, true, true]);

    state.update(vcx, |state, cx| {
        state.overlay = None;
        cx.notify();
    });
    draw(vcx);
    assert!(history.record_visit("later", "https://later.example/", None));
    state.update(vcx, |state, cx| {
        state.open_browser_settings(BrowserSettingsTarget::History, cx);
    });
    draw(vcx);
    draw(vcx);
    assert!(vcx.debug_bounds("browser-history-row-5").is_some());
}
