//! Black-box contracts for `HTML-ARTIFACTS-FULL` (`ART-ROUNDTRIP-HTML` / `VQ1` + `HTML-SANDBOX-UX-1`).
//!
//! Contracts locked in:
//! 1. CSP + `--sage-*` Dark/Light token injection preserves all 6 sandbox invariants and
//!    bubble-phase `<form submit>` guard; hover throttle gates hidden/frozen/menu/rate-limited moves;
//!    mark JSON escaping blocks `<script>` injection and parses occurrence + clicked mark IDs.
//! 2. Live sandboxed HTML artifact in real Chromium: hover `mouseMoved` (`buttons === 0`) and JS
//!    `<form onsubmit>` work offline; repeated-quote persistent Blue `<mark>` roundtrip covers
//!    occurrence #2 anchoring, click-to-focus, SQLite edit persistence, send-once dedup, restart
//!    re-hydration, live resolve removal, and 0 server/Chromium orphans on leave.

use std::fs;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode as Mode;
use sage_domain::project::ProjectSummary;
use sage_gpui::browser::viewport_hygiene::{
    ARTIFACT_SANDBOX_GUARD_JS, HOVER_MOVE_INTERVAL_MS, should_forward_hover_move,
};
use sage_gpui::browser::{
    MAX_SANDBOX_MARKS, ParsedSandboxSelection, SandboxAnnotationMark, build_sandbox_marks_sync_js,
    encode_sandbox_marks_json, parse_sandbox_selection_payload,
};
use sage_gpui::mermaid::viewers::html::{
    EphemeralHtmlServer, inject_sandbox_csp_with_theme, sage_theme_tokens_css,
    validate_html_artifact,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};

#[test]
fn html_sandbox_tokens_csp_hover_gate_and_mark_escaping_contracts() {
    let dark = inject_sandbox_csp_with_theme(
        "<html><head></head><body><iframe src='x'></iframe><p>ok</p></body></html>",
        true,
    );
    let light = inject_sandbox_csp_with_theme("<p>ok</p>", false);
    let required = [
        "default-src 'none'",
        "connect-src 'none'",
        "form-action 'none'",
        "frame-src 'none'",
        "--sage-bg:",
        "--sage-surface:",
        "--sage-fg:",
        "--sage-muted:",
        "--sage-border:",
        "--sage-accent:",
        "--sage-success:",
        "--sage-warning:",
        "--sage-danger:",
        "--sage-chart-1:",
        "--sage-chart-6:",
        "--sage-radius:",
        "--sage-font-sans:",
        "--sage-font-mono:",
    ];
    for doc in [&dark, &light] {
        for req in required {
            assert!(doc.contains(req), "missing {req}");
        }
        assert!(!doc.to_ascii_lowercase().contains("<iframe"));
    }
    assert!(sage_theme_tokens_css(true).starts_with(":root{color-scheme:dark;--sage-bg:#121213;"));
    assert!(
        sage_theme_tokens_css(false).starts_with(":root{color-scheme:light;--sage-bg:#ffffff;")
    );
    assert!(validate_html_artifact("<a href='file:///etc/passwd'>x</a>").is_err());
    assert!(validate_html_artifact(r"<img src='\\server\share\a.png'>").is_err());
    assert!(
        ARTIFACT_SANDBOX_GUARD_JS.contains("window.addEventListener('submit'")
            && ARTIFACT_SANDBOX_GUARD_JS.contains("false);")
    );
    for (vis, frz, wrk, blk, ms, want) in [
        (true, false, true, false, None, true),
        (true, false, true, false, Some(HOVER_MOVE_INTERVAL_MS), true),
        (
            true,
            false,
            true,
            false,
            Some(HOVER_MOVE_INTERVAL_MS - 1),
            false,
        ),
        (false, false, true, false, None, false),
        (true, true, true, false, None, false),
        (true, false, false, false, None, false),
        (true, false, true, true, None, false),
    ] {
        assert_eq!(should_forward_hover_move(vis, frz, wrk, blk, ms), want);
    }
    let evil = SandboxAnnotationMark {
        id: "m1".into(),
        quote: "a</script><img onerror=1>".into(),
        comment: "x&y\u{2028}z".into(),
        meta: "You · Open · v1".into(),
        occurrence: 1,
    };
    let encoded = encode_sandbox_marks_json(&vec![evil.clone(); MAX_SANDBOX_MARKS + 4]);
    assert!(!encoded.contains("</script>") && encoded.contains("\\u003c"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        MAX_SANDBOX_MARKS
    );
    let js = build_sandbox_marks_sync_js(&[evil]);
    assert!(!js.contains("innerHTML") && js.contains("createElement('mark')"));
    assert_eq!(
        parse_sandbox_selection_payload(
            r#"{"text":"  hi  ","occurrence":2,"clicked_mark_id":"m1"}"#
        ),
        ParsedSandboxSelection {
            text: "hi".into(),
            occurrence: 2,
            clicked_mark_id: Some("m1".into())
        }
    );
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn wait_until(
    vcx: &mut VisualTestContext,
    secs: u64,
    label: &str,
    mut f: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f(vcx) {
        if Instant::now() >= deadline {
            let clip = vcx.read_from_clipboard().and_then(|c| c.text());
            panic!("timed out waiting for {label} (clipboard={clip:?})");
        }
        std::thread::sleep(Duration::from_millis(100));
        settle(vcx);
    }
}

fn click_sel(vcx: &mut VisualTestContext, sel: &'static str) {
    let at = vcx.debug_bounds(sel).expect(sel).center();
    vcx.simulate_click(at, Modifiers::default());
}

fn click_frame(vcx: &mut VisualTestContext, dx: f32, dy: f32) {
    let origin = vcx.debug_bounds("browser-live-frame").unwrap().origin;
    vcx.simulate_click(origin + point(px(dx), px(dy)), Modifiers::default());
}

fn open_dash<'a>(
    cx: &'a mut TestAppContext,
    rt: BackendRuntime,
    proj: &ProjectSummary,
    chat_id: &str,
) -> (Entity<WorkbenchState>, &'a mut VisualTestContext) {
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.to_owned());
        s.sidebar_collapsed = true;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts, RightPaneLens::Files];
        s
    });
    let st_win = state.clone();
    let (_v, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(px(1280.0), px(720.0)));
    settle(vcx);
    state.update(vcx, |s, cx| {
        s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id("dash".into())), cx)
    });
    wait_until(vcx, 20, "browser-live-frame", |v| {
        v.debug_bounds("browser-live-frame").is_some()
    });
    (state, vcx)
}

#[gpui::test]
fn html_artifact_marks_roundtrip_hover_form_submit_and_restart_contracts(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-html-rt-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    let html = concat!(
        "<!doctype html><html><body style='margin:0;font:20px sans-serif'>",
        "<p style='position:fixed;left:10px;top:10px;margin:0;user-select:all'>Target metric</p>",
        "<p style='position:fixed;left:10px;top:70px;margin:0;user-select:all'>Target metric</p>",
        "<form id='f' style='position:fixed;left:10px;top:130px;margin:0'><button type='submit' style='height:34px;width:90px'>Calc</button></form>",
        "<p id='out' style='position:fixed;left:120px;top:135px;margin:0;user-select:all'>idle</p>",
        "<div id='hv' style='position:fixed;left:10px;top:190px;width:90px;height:34px;background:#333'>Hover</div>",
        "<p id='hout' style='position:fixed;left:120px;top:195px;margin:0;user-select:all'>none</p>",
        "<script>document.getElementById('f').addEventListener('submit',e=>{e.preventDefault();document.getElementById('out').textContent='form-ok';});",
        "document.getElementById('hv').addEventListener('mousemove',e=>{if(e.buttons===0)document.getElementById('hout').textContent='hover-ok';});</script>",
        "</body></html>"
    );
    rt.upsert_chat_artifact(&CreateArtifactInput {
        id: "dash".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        turn_id: None,
        title: "Metrics Dashboard".into(),
        kind: ArtifactKind::Html,
        language: None,
        summary: String::new(),
        content: html.into(),
        actionable: false,
        now_ms: 1000,
    })
    .unwrap();

    let (focus_sel, edit_sel): (&'static str, &'static str);
    {
        let (state, vcx) = open_dash(cx, rt.clone(), &proj, &chat_id);
        wait_until(vcx, 12, "form-ok", |v| {
            click_frame(v, 45.0, 147.0);
            std::thread::sleep(Duration::from_millis(80));
            click_frame(v, 145.0, 145.0);
            settle(v);
            v.simulate_keystrokes("ctrl-c");
            settle(v);
            v.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("form-ok")
        });
        wait_until(vcx, 12, "hover-ok", |v| {
            let origin = v.debug_bounds("browser-live-frame").unwrap().origin;
            v.simulate_mouse_move(
                origin + point(px(45.0), px(207.0)),
                None,
                Modifiers::default(),
            );
            std::thread::sleep(Duration::from_millis(80));
            click_frame(v, 145.0, 205.0);
            settle(v);
            v.simulate_keystrokes("ctrl-c");
            settle(v);
            v.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("hover-ok")
        });
        wait_until(vcx, 15, "sel-comment-occ2", |v| {
            click_frame(v, 45.0, 80.0);
            settle(v);
            v.debug_bounds("rp-art-sel-comment").is_some()
        });
        click_sel(vcx, "rp-art-sel-comment");
        settle(vcx);
        vcx.simulate_input("Second occ note");
        vcx.simulate_keystrokes("enter");
        let mut id_out = String::new();
        wait_until(vcx, 15, "sqlite-save", |_| {
            let anns = rt
                .read_artifact_with_versions(&proj.id, &chat_id, "dash", None)
                .unwrap()
                .annotations;
            if let [note] = anns.as_slice() {
                assert_eq!(
                    (note.quote.as_str(), note.anchor.as_str()),
                    ("Target metric", "Selection · v1 · #2")
                );
                id_out = note.id.clone();
                return true;
            }
            false
        });
        focus_sel = Box::leak(format!("ann-focused-card-{id_out}").into_boxed_str());
        edit_sel = Box::leak(format!("rp-art-ann-edit-{id_out}").into_boxed_str());
        wait_until(vcx, 15, "click-mark-focus", |v| {
            click_frame(v, 45.0, 80.0);
            settle(v);
            v.debug_bounds(focus_sel).is_some()
        });
        state.update(vcx, |s, cx| {
            s.toasts.clear();
            cx.notify();
        });
        settle(vcx);
        click_sel(vcx, edit_sel);
        settle(vcx);
        vcx.simulate_keystrokes("space v 2");
        settle(vcx);
        click_sel(vcx, "ann-edit-save");
        wait_until(vcx, 15, "sqlite-edit", |_| {
            rt.read_artifact_with_versions(&proj.id, &chat_id, "dash", None)
                .unwrap()
                .annotations[0]
                .comment
                == "Second occ note v2"
        });
        for _ in 0..2 {
            click_sel(vcx, "rp-art-ann-send");
            settle(vcx);
            state.update(vcx, |s, cx| {
                s.toasts.clear();
                cx.notify();
            });
            settle(vcx);
        }
        let draft = state.read_with(vcx, |s, _| {
            s.composer_drafts.get(&chat_id).cloned().unwrap_or_default()
        });
        assert_eq!(
            draft
                .matches("Review feedback on \"Metrics Dashboard\"")
                .count(),
            1
        );
        state.update(vcx, |s, cx| s.set_window_mode(Mode::Editor, cx));
        settle(vcx);
        assert_eq!(EphemeralHtmlServer::live_count(), 0);
    }

    // Restart simulation: reopen fresh runtime + view, verify re-hydrated mark #2 click-to-focus,
    // live resolve removal, and 0 servers + 0 orphan Chromium on leave.
    let rt2 = BackendRuntime::open_in(profile).unwrap();
    let (state2, vcx2) = open_dash(cx, rt2.clone(), &proj, &chat_id);
    wait_until(vcx2, 20, "restart-mark-focus", |v| {
        click_frame(v, 45.0, 80.0);
        settle(v);
        v.debug_bounds(focus_sel).is_some()
    });
    let edit_b = vcx2.debug_bounds(edit_sel).unwrap();
    vcx2.simulate_click(
        point(edit_b.origin.x - px(30.0), edit_b.center().y),
        Modifiers::default(),
    );
    wait_until(vcx2, 15, "sqlite-resolve", |_| {
        rt2.read_artifact_with_versions(&proj.id, &chat_id, "dash", None)
            .unwrap()
            .annotations[0]
            .resolved
    });
    wait_until(vcx2, 15, "resolved-mark-unwrapped", |v| {
        click_frame(v, 45.0, 80.0);
        settle(v);
        v.debug_bounds("rp-art-sel-comment").is_some()
    });
    state2.update(vcx2, |s, cx| s.set_window_mode(Mode::Editor, cx));
    settle(vcx2);
    assert_eq!(EphemeralHtmlServer::live_count(), 0);
    let monitor = sage_resource_monitor::ResourceMonitor::new();
    wait_until(vcx2, 15, "zero-chromium", |_| {
        monitor
            .sample()
            .processes
            .into_iter()
            .filter(|p| p.command.contains("--remote-debugging-pipe"))
            .count()
            == 0
    });
    let _ = fs::remove_dir_all(&base);
}
