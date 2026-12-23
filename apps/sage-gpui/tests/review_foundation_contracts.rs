//! PR-10b Review Foundation 3-bug contracts (`R1`, `R2`, `R5`, `R7`, `R9`):
//! 1. Bug 1 + R5 + R7 + R9: `ThisTurn` isolates turns, preserves pinned older turns on `TurnSettled`,
//!    advances latest turn through `apply_chat_page_update`, and reports `"- / N"` when out-of-scope.
//! 2. Bug 2 + R2: Row click stays in Agent mode right-pane (`open_diff_in_right_pane_for_chat`);
//!    Review/Editor entry opens per-file Diff tab scoped to `(chat_id, turn_id)` and focuses split chat.
//! 3. Bug 3 + R1 + R7: `review_bar_nav_state` + `step_to_review_file` + `select_editor_tab` step across
//!    colliding multi-root `src/lib.rs` cleanly; `agent_comment_path` keeps primary root relative.

use std::{fs, path::Path};

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::{contract::*, intent::*, lifecycle::*};
use sage_acp_store::{
    AcpChatPage, ItemContent, ItemOrigin, ItemProjection, ToolPresentation, TurnProjection,
};
use sage_domain::{chat::WorkbenchWindowMode, resource::ResourceRef};
use sage_gpui::agent::AgentRightPane;
use sage_gpui::editor::review_bar::{review_bar_nav_state, step_to_review_file};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{EditorTabKind, RightPaneLens, WorkbenchState};
use sage_gpui::terminal::TerminalDock;
use sage_ui_model::EditorReviewScope;
use uuid::Uuid;

fn turn(
    pid: &str,
    cid: &str,
    tid: &str,
    ord: u64,
    st: TurnState,
    files: &[(&str, &str)],
) -> TurnProjection {
    let (ep, rev, s1) = (
        RuntimeEpoch::new(1).unwrap(),
        EntityRevision::new(1).unwrap(),
        SageAgentSessionId::parse("s1").unwrap(),
    );
    let resources: Vec<_> = files
        .iter()
        .map(|(root, rel)| SafeResourceLocation::Resource {
            resource: SafeResourceRef {
                root_id: SageRootId::parse(*root).unwrap(),
                relative_path: SafeText::new("p", *rel).unwrap(),
            },
        })
        .collect();
    let items = (!resources.is_empty())
        .then(|| ItemProjection {
            id: SageItemId::parse(format!("i-{tid}")).unwrap(),
            project_id: SageProjectId::parse(pid).unwrap(),
            chat_id: SageChatId::parse(cid).unwrap(),
            session_id: s1.clone(),
            turn_id: SageTurnId::parse(tid).unwrap(),
            runtime_epoch: ep,
            ordinal: 1,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision: rev,
            created_at: 1,
            updated_at: 1,
            terminal_at: Some(2),
            tool_state: Some(ToolState::Completed),
            content: ItemContent::ToolCall {
                presentation: ToolPresentation::Edit {
                    label: SafeText::new("l", "Edit").unwrap(),
                    resources: BoundedVec::new("res", resources).unwrap(),
                    additions: Some(2),
                    deletions: Some(1),
                    preview_hunk: None,
                },
                input_summary: None,
                output_summary: None,
            },
        })
        .into_iter()
        .collect();
    TurnProjection {
        conversation_target: false,
        attached_context: vec![],
        session_action: None,
        command: None,
        id: SageTurnId::parse(tid).unwrap(),
        session_id: s1,
        runtime_epoch: ep,
        ordinal: ord,
        state: st,
        revision: rev,
        created_at: 1,
        updated_at: 1,
        terminal_at: (st == TurnState::Completed).then_some(2),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: vec![],
    }
}

fn page(rt: &BackendRuntime, pid: &str, cid: &str, turns: Vec<TurnProjection>) -> AcpChatPage {
    let mut p = rt.load_chat_page(pid, cid).unwrap();
    p.turns = BoundedVec::new("turns", turns).unwrap();
    p
}

#[gpui::test]
fn review_foundation_three_bug_contracts(cx: &mut TestAppContext) {
    let base = std::env::temp_dir().join(format!("sage-rev10b-{}", Uuid::new_v4()));
    let (profile, repo_a, repo_b) = (base.join("p"), base.join("a"), base.join("b"));
    for d in [&profile, &repo_a, &repo_b] {
        fs::create_dir_all(d).unwrap();
    }
    let rt = BackendRuntime::open_in(profile).unwrap();
    let pid = rt.create_project(&repo_a).unwrap().project.unwrap().id;
    let proj = rt.add_project_root(&pid, &repo_b).unwrap();
    let (ra, rb) = (proj.roots[0].id.clone(), proj.roots[1].id.clone());
    let (c1, c2) = (rt.create_chat(&pid).unwrap(), rt.create_chat(&pid).unwrap());
    let rt2 = rt.clone();
    let ent = cx.new(|_| WorkbenchState::new(rt));
    ent.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    let mk = |tid, ord, st, files: &[(&str, &str)]| turn(&pid, &c2, tid, ord, st, files);
    let t2 = || {
        mk(
            "t2",
            2,
            TurnState::Completed,
            &[(&ra, "src/lib.rs"), (&rb, "src/lib.rs")],
        )
    };
    let t1 = || mk("t1", 1, TurnState::Completed, &[(&ra, "src/a.rs")]);
    ent.update(cx, |s, cx| {
        s.select_chat(c1.clone(), cx);
        s.open_chat_to_side(c2.clone(), cx);
        s.focus_visible_chat(c1.clone(), cx);
        s.apply_chat_page_update(
            &pid,
            &c2,
            page(&rt2, &pid, &c2, vec![t2(), t1()]),
            false,
            cx,
        );
    });
    let r = |root: &str, path: &str| ResourceRef {
        root_id: root.into(),
        relative_path: path.into(),
    };
    let (res_a, lib_a, lib_b) = (
        r(&ra, "src/a.rs"),
        r(&ra, "src/lib.rs"),
        r(&rb, "src/lib.rs"),
    );

    // R2 + R12 + R13: Older turn `t1` pins right-pane `ThisTurn` and clears on chat switch;
    // latest turn `t2` stays unpinned so right-pane `ThisTurn` updates when follow-up `t3` settles.
    ent.update(cx, |s, cx| {
        s.open_diff_in_right_pane_for_chat(Some(c2.clone()), Some("t1".into()), res_a.clone(), cx);
        assert!(s.window_mode == WorkbenchWindowMode::Agent && s.active_chat_id.as_deref() == Some(c2.as_str()));
        assert!(s.right_pane_lens == RightPaneLens::Changes && s.active_right_pane_pinned_turn() == Some("t1") && s.right_pane_this_turn_files().len() == 1);
        s.focus_visible_chat(c1.clone(), cx);
        assert!(s.right_pane_diff_turn_id.is_none());

        s.open_diff_in_right_pane_for_chat(Some(c2.clone()), Some("t2".into()), lib_a.clone(), cx);
        assert!(s.right_pane_diff_turn_id.is_none() && s.pending_right_pane_prefer_turn && s.right_pane_this_turn_files().len() == 2);

        // Bug 1, 2 & R9: Opening older turn `t1` in Editor pins `t1`; settling `t3` via `apply_chat_page_update`
        // preserves Editor's pinned `t1` while unpinned right-pane `ThisTurn` advances to `t3`.
        s.enter_editor_review_for_file_in_chat(Some(c2.clone()), Some("t1".into()), res_a.clone(), cx);
        let sess = s.editor_review.session.as_ref().unwrap();
        assert!(sess.turn_pinned && sess.turn_id.as_deref() == Some("t1") && sess.scope == EditorReviewScope::ThisTurn);
        assert!(sess.files.len() == 1 && sess.chat_files.as_ref().map(Vec::len) == Some(3));
        assert!(matches!(s.editor_tabs.last().map(|t| &t.kind), Some(EditorTabKind::Diff { resource, .. }) if resource == &res_a));

        let running = page(&rt2, &pid, &c2, vec![mk("t3", 3, TurnState::Running, &[]), t2(), t1()]);
        s.apply_chat_page_update(&pid, &c2, running, true, cx);
        let settled = page(&rt2, &pid, &c2, vec![mk("t3", 3, TurnState::Completed, &[(&rb, "src/new.rs")]), t2(), t1()]);
        s.apply_chat_page_update(&pid, &c2, settled, true, cx);
        let sess = s.editor_review.session.as_ref().unwrap();
        assert!(sess.turn_id.as_deref() == Some("t1") && sess.files.len() == 1 && sess.chat_files.as_ref().map(Vec::len) == Some(4));
        assert_eq!(s.right_pane_this_turn_files().iter().map(|c| c.resource.relative_path.as_str()).collect::<Vec<_>>(), ["src/new.rs"]);

        // R5 + R7 + R14: Following latest turn (`t3`) then settling `t4` advances `ThisTurn` (`- / 1`) and drains a queued prompt without `cancellable_turn_id`.
        s.enter_editor_review_for_file_in_chat(Some(c2.clone()), None, r(&rb, "src/new.rs"), cx);
        assert!(!s.editor_review.session.as_ref().unwrap().turn_pinned);
        if let Some(h) = s.harnesses.first_mut() {
            h.install_state = "available".into();
            h.binding_id = Some("test-nocancel".into());
            s.selected_harness_id = Some(h.id.clone());
        }
        let run4 = page(&rt2, &pid, &c2, vec![mk("t4", 4, TurnState::Running, &[]), mk("t3", 3, TurnState::Completed, &[(&rb, "src/new.rs")])]);
        s.apply_chat_page_update(&pid, &c2, run4, true, cx);
        assert!(s.queue_prompt(&c2, "queued".into(), cx) && s.queued_prompts.get(&c2).map(Vec::len) == Some(1));
        let end4 = page(&rt2, &pid, &c2, vec![mk("t4", 4, TurnState::Completed, &[(&ra, "src/end.rs")]), mk("t3", 3, TurnState::Completed, &[(&rb, "src/new.rs")])]);
        s.apply_chat_page_update(&pid, &c2, end4, true, cx);
        assert!(s.queued_prompts.get(&c2).is_none_or(Vec::is_empty) && s.pending_sends.contains_key(&c2));
        let nav = review_bar_nav_state(s, s.editor_review.session.as_ref().unwrap());
        assert!(nav.counter == "- / 1" && nav.next == Some(r(&ra, "src/end.rs")));

        // Bug 3 + R1 + R7: Multi-root review-bar Next stepping & `select_editor_tab` sync across `a:src/lib.rs` & `b:src/lib.rs`.
        s.apply_chat_page_update(&pid, &c2, page(&rt2, &pid, &c2, vec![t2()]), false, cx);
        s.enter_editor_review_for_file_in_chat(Some(c2.clone()), Some("t2".into()), lib_a.clone(), cx);
        let nav1 = review_bar_nav_state(s, s.editor_review.session.as_ref().unwrap());
        assert!(nav1.counter == "1 / 2" && nav1.next == Some(lib_b.clone()));
        let sec_path = s.agent_comment_path(&pid, &lib_b);
        assert!(s.agent_comment_path(&pid, &lib_a) == "src/lib.rs" && Path::new(&sec_path).is_absolute() && sec_path.ends_with("/src/lib.rs"));
        assert!(s.disambiguated_resource_path(&lib_a) == "a/src/lib.rs" && s.disambiguated_resource_path(&lib_b) == "b/src/lib.rs");
    });

    // Step Next via the exact review-bar handler, then click `a`'s Diff tab via `select_editor_tab`.
    cx.update(|cx| step_to_review_file(&ent, lib_b.clone(), cx));
    ent.update(cx, |s, cx| {
        let nav2 = review_bar_nav_state(s, s.editor_review.session.as_ref().unwrap());
        assert!(nav2.counter == "2 / 2" && nav2.prev == Some(lib_a.clone()));
        let titles: Vec<&str> = s.editor_tabs.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"a/lib.rs (Diff)") && titles.contains(&"b/lib.rs (Diff)"));
        let a_tab = s
            .editor_tabs
            .iter()
            .find(|t| t.title == "a/lib.rs (Diff)")
            .unwrap()
            .id
            .clone();
        s.select_editor_tab(a_tab, cx);
        assert!(
            review_bar_nav_state(s, s.editor_review.session.as_ref().unwrap()).counter == "1 / 2"
        );
    });

    // R16: With `follow_latest = true`, first right-pane open for row 0 (`lib_a`) stays on `lib_a` (not `lib_b`).
    cx.update(gpui_component::init);
    let st_pane = ent.clone();
    let (pane, vcx) = cx.add_window_view(move |w, cx| {
        let td = cx.new(|cx| TerminalDock::new(st_pane.clone(), w, cx));
        AgentRightPane::new(st_pane, td, w, cx)
    });
    vcx.run_until_parked();
    ent.update(vcx, |s, cx| {
        s.apply_chat_page_update(&pid, &c2, page(&rt2, &pid, &c2, vec![t2()]), false, cx);
        s.right_pane_follow_latest = true;
        s.open_diff_in_right_pane_for_chat(Some(c2.clone()), Some("t2".into()), lib_a.clone(), cx);
    });
    pane.update(vcx, |_, cx| cx.notify());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(pane.read_with(vcx, |p, cx| p.selected_change_resource(cx)) == Some(lib_a));
    let _ = fs::remove_dir_all(base);
}
