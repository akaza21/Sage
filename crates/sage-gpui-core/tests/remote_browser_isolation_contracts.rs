use std::path::Path;

use gpui::AppContext as _;
use sage_gpui_core::browser::{
    BrowserPane, build_chromium_launch_args_for_mode, host_browser_profile_dir,
    prepare_host_browser_profile,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;

#[gpui::test]
fn remote_browser_proxy_profile_isolation_and_autofill_disabled_contracts(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let dir = std::env::temp_dir().join(format!("sage-rbrowser-gpui-{}", uuid::Uuid::new_v4()));
    let profile_dir = dir.join("profile");
    std::fs::create_dir_all(&profile_dir).unwrap();

    // 1. Per-host profile dir & lock isolation + traversal rejection.
    assert!(host_browser_profile_dir(&profile_dir, Some("../escape")).is_err());
    assert!(host_browser_profile_dir(&profile_dir, Some("")).is_err());
    let (h1, warn1) = prepare_host_browser_profile(&profile_dir, Some("host-alpha")).unwrap();
    let (h2, warn2) = prepare_host_browser_profile(&profile_dir, Some("host-beta")).unwrap();
    assert!(!warn1 && !warn2);
    assert_eq!(
        h1.dir,
        profile_dir.join("browser-profiles").join("host-alpha")
    );
    assert_eq!(
        h2.dir,
        profile_dir.join("browser-profiles").join("host-beta")
    );
    drop((h1, h2));

    // 2. Remote preview uses --proxy-server=socks5 with --proxy-bypass-list=<-loopback>
    // so Chromium sends localhost/127.0.0.1/::1 through the per-host SOCKS5 proxy.
    let proxied = build_chromium_launch_args_for_mode(
        Path::new("p"),
        1024,
        720,
        None,
        Some(1.0),
        Some(10808),
    );
    assert!(
        proxied
            .iter()
            .any(|a| a == "--proxy-server=socks5://127.0.0.1:10808")
    );
    assert!(
        proxied
            .iter()
            .any(|a| a == "--proxy-bypass-list=<-loopback>")
    );
    assert!(!proxied.iter().any(|a| a.starts_with("--proxy-pac-url=")));
    let local = build_chromium_launch_args_for_mode(Path::new("p"), 1024, 720, None, None, None);
    assert!(
        !local
            .iter()
            .any(|a| a.starts_with("--proxy-server=") || a.starts_with("--proxy-pac-url="))
    );

    // 3. Autofill hard-disabled when tab is agent-controlled or bound to remote proxied session.
    let rt = BackendRuntime::open_in(profile_dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt));
    let tab_id = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let (pane, win) = {
        let mut holder = None;
        let w = cx.add_window(|window, cx| {
            let p = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab_id, window, cx));
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), w)
    };
    let mut vcx = gpui::VisualTestContext::from_window(win.into(), cx);
    for case in ["agent", "remote_proxy"] {
        pane.update_in(&mut vcx, |bp, window, cx| {
            if case == "agent" {
                bp.set_agent_controlled(true, cx);
            } else {
                bp.set_agent_controlled(false, cx);
                bp.set_remote_proxy_session(Some("host-alpha".into()), Some(10808), cx);
            }
            assert!(bp.is_autofill_blocked(cx), "{case}: must block autofill");
            assert!(!bp.can_autofill(), "{case}: can_autofill must be false");
            bp.probe_autofill_for_current_origin(cx);
            bp.toggle_autofill_popover(window, cx);
            assert!(!bp.autofill_has_saved());
            assert!(!bp.autofill_is_open());
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
}
