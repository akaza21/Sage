//! PR-10b Review Foundation 3-bug contracts:
//! 1. Bug 1: `ThisTurn` isolates targeted/latest editing turn & refreshes on `TurnSettled`.
//! 2. Bug 2: Entering review from a turn opens per-file Diff scoped to `(chat_id, turn_id)` & focuses split chat.
//! 3. Bug 3: Multi-root colliding paths keep distinct `ResourceRef` selection, tab titles, and paths.

use std::fs;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::{contract::*, intent::*, lifecycle::*};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, ToolPresentation, TurnProjection};
use sage_domain::{chat::WorkbenchWindowMode, project::ProjectRootSummary, resource::ResourceRef};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{ChatTurnFilter, EditorTabKind, LoadedChat, WorkbenchState};
use sage_ui_model::{ChatViewModelCache, EditorReviewIntent, EditorReviewScope};
use uuid::Uuid;

fn turn(pid: &str, cid: &str, tid: &str, ord: u64, files: &[(&str, &str)]) -> TurnProjection {
    let (ep, rev) = (
        RuntimeEpoch::new(1).unwrap(),
        EntityRevision::new(1).unwrap(),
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
            session_id: SageAgentSessionId::parse("s1").unwrap(),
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
        session_id: SageAgentSessionId::parse("s1").unwrap(),
        runtime_epoch: ep,
        ordinal: ord,
        state: TurnState::Completed,
        revision: rev,
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(2),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: vec![],
    }
}

fn load(rt: &BackendRuntime, pid: &str, cid: &str, turns: Vec<TurnProjection>) -> LoadedChat {
    let mut page = rt.load_chat_page(pid, cid).unwrap();
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    LoadedChat { page, cache, view }
}

#[gpui::test]
fn review_foundation_three_bug_contracts(cx: &mut TestAppContext) {
    let base = std::env::temp_dir().join(format!("sage-rev10b-{}", Uuid::new_v4()));
    let (profile, repo_a) = (base.join("p"), base.join("a"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo_a).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let pid = rt.create_project(&repo_a).unwrap().project.unwrap().id;
    let (rb, c1, c2) = (
        "root-b".to_owned(),
        rt.create_chat(&pid).unwrap(),
        rt.create_chat(&pid).unwrap(),
    );
    let rt2 = rt.clone();
    let ent = cx.new(|_| WorkbenchState::new(rt));
    let mk = |tid, ord, files: &[(&str, &str)]| turn(&pid, &c2, tid, ord, files);
    let ra = ent.update(cx, |s, cx| {
        let p = s.active_project.as_mut().unwrap();
        p.roots[0].name = "alpha".into();
        let ra = p.roots[0].id.clone();
        p.roots.push(ProjectRootSummary {
            id: rb.clone(),
            name: "beta".into(),
            ordinal: 1,
            availability: "ready".into(),
            message: None,
        });
        s.select_chat(c1.clone(), cx);
        s.open_chat_to_side(c2.clone(), cx);
        s.focus_visible_chat(c1.clone(), cx);
        let turns = vec![
            mk("t2", 2, &[(&ra, "src/lib.rs"), (&rb, "src/lib.rs")]),
            mk("t1", 1, &[(&ra, "src/a.rs")]),
        ];
        s.chat_pages
            .insert(c2.clone(), load(&rt2, &pid, &c2, turns));
        ra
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

    ent.update(cx, |s, cx| {
        s.enter_editor_review_for_file_in_chat(Some(c2.clone()), Some("t1".into()), res_a.clone(), cx);
        let sess = s.editor_review.session.as_ref().unwrap();
        assert!(s.window_mode == WorkbenchWindowMode::Editor && s.active_chat_id.as_deref() == Some(c2.as_str()));
        assert!(sess.turn_id.as_deref() == Some("t1") && sess.scope == EditorReviewScope::ThisTurn);
        assert!(sess.files.len() == 1 && sess.chat_files.as_ref().map(Vec::len) == Some(3));
        assert!(matches!(s.editor_tabs.last().map(|t| &t.kind), Some(EditorTabKind::Diff { resource, .. }) if resource == &res_a));

        let turns = vec![mk("t4", 4, &[]), mk("t3", 3, &[(&rb, "src/new.rs")]), mk("t2", 2, &[(&ra, "src/lib.rs"), (&rb, "src/lib.rs")]), mk("t1", 1, &[(&ra, "src/a.rs")])];
        s.chat_pages.insert(c2.clone(), load(&rt2, &pid, &c2, turns));
        s.sync_editor_review_for_chat(&c2, true);
        let sess = s.editor_review.session.as_ref().unwrap();
        assert!(sess.turn_id.as_deref() == Some("t3") && sess.files.len() == 1 && sess.chat_files.as_ref().map(Vec::len) == Some(4));
        assert_eq!(s.chat_edited_files_for(&c2, ChatTurnFilter::LatestEditingTurn).1.len(), 1);

        s.enter_editor_review_for_file_in_chat(Some(c2.clone()), Some("t2".into()), lib_a.clone(), cx);
        s.dispatch_review_intent(EditorReviewIntent::SetActiveResource { active_resource: Some(lib_b.clone()) }, cx);
        s.open_diff_tab(lib_b.clone(), cx);
        assert_eq!(s.editor_review.session.as_ref().unwrap().active_resource.as_ref(), Some(&lib_b));
        assert!(s.disambiguated_resource_path(&lib_a) == "alpha/src/lib.rs" && s.disambiguated_resource_path(&lib_b) == "beta/src/lib.rs");
        let titles: Vec<&str> = s.editor_tabs.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"alpha/lib.rs (Diff)") && titles.contains(&"beta/lib.rs (Diff)"));
    });
    let _ = fs::remove_dir_all(base);
}
