use std::path::PathBuf;
use std::time::Duration;

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageItemId, SageTurnId},
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
};
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection, hex_digest};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{PermissionTarget, WorkbenchState, open_request_attention};
use sage_gpui::ui::Status;
use sage_ui_model::RailAttention;
use uuid::Uuid;

const PERMISSION: &str = r#"{"kind":"permissionRequest","payload":{"category":"execute","summary":"npm test","offeredOptionKinds":["allow_once"],"alwaysAllowScopes":[]}}"#;
const QUESTION: &str = r#"{"kind":"permissionRequest","payload":{"category":"other","summary":"Which one?","alwaysAllowScopes":[],"userInput":{"questions":[{"id":"q1","header":"Pick","question":"Which one?","options":[{"label":"A","description":""},{"label":"B","description":""}]}]}}}"#;

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-open-requests-{tag}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}
fn seed_turn(rt: &BackendRuntime, project: &str, chat: &str, state: &str, at: i64) -> [String; 2] {
    let (session, turn) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let digest = "a".repeat(64);
    let mut conn = rt.database().write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           external_session_id,capabilities_json,state,residency,legacy,revision,
           projection_revision,created_at,updated_at)
         VALUES(?3,?1,?2,1,'antigravity-acp',?4,?3,?5,'active','hot',0,1,0,1,1)",
        [project, chat, &session, &digest, CAPABILITIES],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,
           installed_at) VALUES(?1,?2,?3,1,1)",
        [project, chat, &session],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
           artifact_digest,started_at) VALUES(?1,?2,?3,1,'running',?4,1)",
        [project, chat, &session, &digest],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES(?4,?1,?2,?3,1,1,?4,?5,'correlated',1,?6,?6,IIF(?5='running',NULL,?6))",
        (project, chat, &session, &turn, state, at),
    )
    .unwrap();
    tx.execute(
        "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
           item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES(?1,?2,?3,1,1,1024,0,0,1024,1)",
        [project, chat, &session],
    )
    .unwrap();
    tx.execute(
        "INSERT OR IGNORE INTO acp_project_usage(project_id,chat_count,session_count,turn_count,
           item_count,fact_count,payload_bytes,revision) VALUES(?1,2,2,2,2,0,4096,1)",
        [project],
    )
    .unwrap();
    tx.commit().unwrap();
    [session, turn]
}

fn seed_item(
    rt: &BackendRuntime,
    chat: &str,
    [session, turn]: &[String; 2],
    lifecycle: &str,
    payload: &str,
    at: i64,
) -> String {
    let id = Uuid::new_v4().to_string();
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
               payload_digest,revision,created_at,updated_at,terminal_at)
             SELECT ?1,project_id,id,?3,?4,1,?8,'primary',json_extract(?6,'$.kind'),?5,
               IIF(?5='started','waitingForApproval',NULL),?1,?6,length(CAST(?6 AS BLOB)),?7,0,
               ?8,?8,IIF(?5='started',NULL,?8) FROM chats WHERE id=?2",
            (
                &id,
                chat,
                session,
                turn,
                lifecycle,
                payload,
                hex_digest(payload.as_bytes()),
                at,
            ),
        )
        .unwrap();
    id
}

fn seed_request(rt: &BackendRuntime, project: &str, chat: &str, payload: &str, at: i64) {
    let ids = seed_turn(rt, project, chat, "running", 1);
    let request = seed_item(rt, chat, &ids, "started", payload, at);
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,
               binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,
               normalized_payload_json,revision,created_at,updated_at)
             VALUES(?5,?1,?2,?3,?4,1,?6,?5,'permission',1,?7,'received',?8,0,?9,?9)",
            (
                project,
                chat,
                &ids[0],
                &ids[1],
                &request,
                "a".repeat(64),
                hex_digest(payload.as_bytes()),
                payload,
                at,
            ),
        )
        .unwrap();
}

fn seed_subagent(rt: &BackendRuntime, project: &str, parent: &str, child: &str) {
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,
               depth,lifecycle,created_at,updated_at) VALUES(?1,?2,?3,?3,1,'running',1,1)",
            [child, project, parent],
        )
        .unwrap();
}

fn listed(state: &WorkbenchState) -> Vec<String> {
    let requests = state.open_requests.list().iter();
    requests
        .map(|r| r.item.chat_id.as_str().to_owned())
        .collect()
}

#[gpui::test]
fn open_requests_span_projects_and_answer_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo_a, repo_b) = (temp_dir("profile"), temp_dir("a"), temp_dir("b"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project_a = rt.create_project(&repo_a).unwrap().project.unwrap().id;
    let asks_question = rt.create_chat(&project_a).unwrap();
    let parent = rt.create_chat(&project_a).unwrap();
    let project_b = rt.create_project(&repo_b).unwrap().project.unwrap().id;
    let other_project = rt.create_chat(&project_b).unwrap();
    let child = rt.create_chat(&project_a).unwrap();
    seed_subagent(&rt, &project_a, &parent, &child);
    seed_request(&rt, &project_b, &other_project, PERMISSION, 20);
    seed_request(&rt, &project_a, &asks_question, QUESTION, 10);
    seed_request(&rt, &project_a, &child, PERMISSION, 30);

    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
    });
    cx.run_until_parked();
    let mut answer = state.update(cx, |s, cx| {
        assert_eq!(listed(s), [&*asks_question, &*other_project, &*child]);
        let list = s.open_requests.list().clone();
        for (chat, expected) in [
            (&asks_question, Some(RailAttention::Input)),
            (&other_project, Some(RailAttention::Approval)),
            (&child, Some(RailAttention::Approval)),
            (&parent, Some(RailAttention::Approval)),
            (&"another-chat".to_owned(), None),
        ] {
            assert_eq!(open_request_attention(&list, chat), expected, "{chat}");
        }

        for chat in [&other_project, &other_project, &parent] {
            s.set_done(chat, true, cx);
        }
        assert!(s.settled_chat_ids().is_empty());
        assert!(!s.chat_pages.contains_key(&other_project));
        let target = PermissionTarget::from_item(&list[1].item).expect("answerable");
        let first = s.answer_request(&target, PermissionDecision::AllowOnce, None, cx);
        assert!(
            s.answer_request(&target, PermissionDecision::DENY, None, cx)
                .is_none(),
            "a second answer must be refused while the first is on its way"
        );
        first.expect("first answer is sent")
    });
    cx.run_until_parked();
    assert_eq!(answer.try_recv(), Ok(false), "no agent is running");
    state.update(cx, |s, cx| {
        assert_eq!(listed(s), [&*asks_question, &*other_project, &*child]);
        s.runtime
            .database()
            .write_connection()
            .unwrap()
            .execute(
                "UPDATE server_requests SET state='declinePending' WHERE chat_id=?1",
                [&other_project],
            )
            .unwrap();
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
    });
    cx.run_until_parked();
    state.update(cx, |s, _| {
        assert_eq!(listed(s), [&*asks_question, &*child]);
        assert_eq!(s.settled_chat_ids(), [other_project].into());
    });
    for dir in [profile, repo_a, repo_b] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn a_thread_that_is_not_loaded_reports_all_its_chats(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo) = (temp_dir("profile"), temp_dir("thread"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [root, archived, fork, subagent, new_to_thread, unrelated] =
        [(); 6].map(|()| rt.create_chat(&project).unwrap());
    rt.archive_chat(&project, &archived).unwrap();
    let root_ids = seed_turn(&rt, &project, &root, "completed", 10);
    let archived_ids = seed_turn(&rt, &project, &archived, "completed", 90);
    let fork_ids = seed_turn(&rt, &project, &fork, "completed", 30);
    let folder: String = {
        let conn = rt.database().write_connection().unwrap();
        for (child, parent, [session, turn]) in [
            (&archived, &root, &root_ids),
            (&fork, &archived, &archived_ids),
        ] {
            conn.execute(
                "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,
               parent_chat_id,source_session_id,source_turn_id,relation,created_at)
             VALUES(?1,?2,?1,?3,?4,?5,'nativeFork',1)",
                [&project, child, parent, session, turn],
            )
            .unwrap();
        }
        let folder = "SELECT id FROM project_roots WHERE project_id=?1";
        conn.query_row(folder, [&project], |row| row.get(0))
            .unwrap()
    };
    seed_subagent(&rt, &project, &fork, &subagent);
    seed_request(&rt, &project, &subagent, PERMISSION, 40);
    let text = |text: &str| format!(r#"{{"kind":"text","payload":{{"text":"{text}"}}}}"#);
    let edit = |path: &str, additions: u32| {
        format!(
            r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{folder}","relativePath":"{path}"}}}},"summary":"{path}","additions":{additions},"deletions":1,"operation":"updated","truncated":false}}}}"#
        )
    };
    seed_item(&rt, &root, &root_ids, "completed", &edit("a.rs", 5), 11);
    seed_item(&rt, &root, &root_ids, "completed", &text("First"), 12);
    seed_item(&rt, &fork, &fork_ids, "completed", &edit("a.rs", 2), 31);
    seed_item(&rt, &fork, &fork_ids, "completed", &edit("b.rs", 1), 32);
    seed_item(&rt, &fork, &fork_ids, "failed", &edit("c.rs", 9), 33);
    seed_item(&rt, &fork, &fork_ids, "completed", &text("Second"), 34);

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let ask = |cx: &mut TestAppContext| {
        state.update(cx, |s, cx| {
            s.ensure_threads([(&*project, &*root), (&*project, &*unrelated)], cx);
        });
        cx.run_until_parked();
    };
    let result = |cx: &mut TestAppContext| {
        state.update(cx, |s, _| {
            let summary = s.thread_summary(&root).expect("loaded");
            summary.result.as_ref().map(|result| result.text.clone())
        })
    };
    ask(cx);
    state.update(cx, |s, _| {
        let summary = s.thread_summary(&root).expect("loaded");
        assert_eq!(summary.chat_ids.len(), 3);
        assert_eq!(summary.changed_file_count, 2);
        assert_eq!((summary.additions, summary.deletions), (8, 3));
        let subagents = summary.delegated_subagents.iter();
        let subagents: Vec<_> = subagents.map(|agent| &agent.subthread_id).collect();
        assert_eq!(subagents, [&subagent]);
        assert_eq!(s.thread_status(&root), Some(Status::Running));
        assert_eq!(s.thread_status(&unrelated), None);
        assert!(!s.chat_pages.contains_key(&fork));
    });
    assert_eq!(result(cx).as_deref(), Some("Second"));

    seed_item(&rt, &fork, &fork_ids, "completed", &text("Third"), 50);
    state.update(cx, |s, cx| {
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
        s.handle_backend_event(
            BackendEvent::ProjectionChanged {
                project_id: project.clone(),
                chat_id: fork.clone(),
            },
            cx,
        );
    });
    cx.run_until_parked();
    let status = state.update(cx, |s, _| s.thread_status(&root));
    assert_eq!(status, Some(Status::NeedsInput));
    ask(cx);
    assert_eq!(result(cx).as_deref(), Some("Second"), "one load a second");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(result(cx).as_deref(), Some("Third"));

    let changed = |chat: &str| BackendEvent::ProjectionChanged {
        project_id: project.clone(),
        chat_id: chat.to_owned(),
    };
    seed_subagent(&rt, &project, &fork, &new_to_thread);
    for (at, chat, answer, shown) in [
        (60, &new_to_thread, "Fourth", "Fourth"),
        (61, &unrelated, "Fifth", "Fourth"),
    ] {
        cx.executor().advance_clock(Duration::from_secs(1));
        state.update(cx, |s, cx| {
            for chat in [&root, chat] {
                s.handle_backend_event(changed(chat), cx);
                s.ensure_threads([(&*project, &*root)], cx);
            }
        });
        cx.run_until_parked();
        seed_item(&rt, &fork, &fork_ids, "completed", &text(answer), at);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(result(cx).as_deref(), Some(shown), "{chat} changed");
    }
    for dir in [profile, repo] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn change_turns(
    state: &Entity<WorkbenchState>,
    chat: &str,
    vcx: &mut VisualTestContext,
    change: impl FnOnce(&mut Vec<TurnProjection>),
) {
    state.update(vcx, |s, cx| {
        let loaded = s.chat_pages.get_mut(chat).expect("loaded chat");
        let mut turns = loaded.page.turns.as_slice().to_vec();
        change(&mut turns);
        loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
        loaded.view = loaded.cache.apply_page(&loaded.page).clone();
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    settle(vcx);
}

fn set_request(turn: &mut TurnProjection, change: impl FnOnce(&mut ItemProjection)) {
    let mut item = turn.items.as_slice()[0].clone();
    change(&mut item);
    turn.items = BoundedVec::new("items", vec![item]).unwrap();
}

fn close_request(turns: &mut [TurnProjection], closed: ServerRequestState) {
    set_request(&mut turns[0], |item| {
        let ItemContent::PermissionRequest { state, .. } = &mut item.content else {
            panic!("the seeded item is a request");
        };
        *state = closed;
    });
}

fn ask_in_a_new_turn(turns: &mut Vec<TurnProjection>, command: &str) {
    let mut next = turns[0].clone();
    next.id = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let turn_id = next.id.clone();
    set_request(&mut next, |item| {
        item.id = SageItemId::parse(Uuid::new_v4().to_string()).unwrap();
        item.turn_id = turn_id;
        let ItemContent::PermissionRequest { state, summary, .. } = &mut item.content else {
            panic!("the seeded item is a request");
        };
        *state = ServerRequestState::Received;
        *summary = SafeText::new("summary", command).unwrap();
    });
    turns.insert(0, next);
}

fn open_chat_with_a_request(
    cx: &mut TestAppContext,
) -> (Entity<WorkbenchState>, String, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let (profile, repo) = (temp_dir("profile"), temp_dir("asked-again"));
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let chat = rt.create_chat(&project.id).unwrap();
    seed_request(&rt, &project.id, &chat, PERMISSION, 10);
    let state = cx.new(|cx| {
        let mut s = WorkbenchState::new(rt);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(project);
        s.sidebar_collapsed = true;
        s.select_chat(chat.clone(), cx);
        s
    });
    let shown = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| {
        let view = cx.new(|cx| WorkbenchView::new(shown, w, cx));
        gpui_component::Root::new(view, w, cx)
    });
    let window = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(window, gpui::size(px(1280.0), px(960.0)));
    settle(vcx);
    (state, chat, vcx)
}

#[gpui::test]
fn a_request_asked_again_keeps_the_typed_refusal_and_a_new_one_leaves_the_composer_alone(
    cx: &mut TestAppContext,
) {
    let (state, chat, vcx) = open_chat_with_a_request(cx);

    let refusal = vcx
        .debug_bounds("perm-writein-idle")
        .expect("refusal field");
    vcx.simulate_click(refusal.center(), Modifiers::none());
    vcx.simulate_input("use pnpm");
    settle(vcx);
    assert!(vcx.debug_bounds("perm-writein-selected").is_some());

    change_turns(&state, &chat, vcx, |turns| {
        close_request(turns, ServerRequestState::Cancelled)
    });
    assert!(vcx.debug_bounds("perm-card-generic").is_none());
    change_turns(&state, &chat, vcx, |turns| {
        ask_in_a_new_turn(turns, "npm test");
    });
    vcx.simulate_input("1");
    settle(vcx);
    assert!(
        vcx.debug_bounds("perm-writein-selected").is_some(),
        "the refusal and its focus are kept"
    );
    assert!(vcx.debug_bounds("perm-opt-allow-selected").is_none());

    let model = vcx.debug_bounds("comp-model-primary").expect("composer");
    let composer = gpui::point(model.origin.x, model.origin.y - px(24.0));
    vcx.simulate_click(composer, Modifiers::none());
    vcx.simulate_input("next");
    settle(vcx);
    change_turns(&state, &chat, vcx, |turns| {
        close_request(turns, ServerRequestState::Cancelled);
        ask_in_a_new_turn(turns, "npm publish");
    });
    vcx.simulate_input(" step 2");
    settle(vcx);
    assert!(vcx.debug_bounds("perm-opt-allow-selected").is_some());
    let draft = state.read_with(vcx, |s, _| s.composer_drafts.get(&chat).cloned());
    assert_eq!(draft.as_deref(), Some("next step 2"));
}

#[gpui::test]
fn typing_as_a_card_appears_never_approves_it(cx: &mut TestAppContext) {
    let (state, chat, vcx) = open_chat_with_a_request(cx);
    let next_card = |vcx: &mut VisualTestContext, closed, command: &str| {
        change_turns(&state, &chat, vcx, |turns| {
            close_request(turns, closed);
            ask_in_a_new_turn(turns, command);
        });
    };
    let nothing_answered = |vcx: &mut VisualTestContext| {
        settle(vcx);
        assert!(state.read_with(vcx, |s, _| s.toasts.is_empty()));
    };
    let shown = |vcx: &mut VisualTestContext, selector: &'static str| {
        settle(vcx);
        assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
    };
    let wait = Duration::from_millis(350);
    let pause = Duration::from_millis(200);
    let (cancelled, answered) = (
        ServerRequestState::Cancelled,
        ServerRequestState::AllowPending,
    );

    vcx.executor().advance_clock(wait);
    vcx.simulate_keystrokes("2");
    shown(vcx, "perm-opt-deny-selected");
    next_card(vcx, answered, "npm test");
    shown(vcx, "perm-opt-allow-selected");
    vcx.simulate_keystrokes("enter");
    nothing_answered(vcx);

    let model = vcx.debug_bounds("comp-model-primary").expect("composer");
    let composer = gpui::point(model.origin.x, model.origin.y - px(24.0));
    vcx.simulate_click(composer, Modifiers::none());
    next_card(vcx, cancelled, "npm publish");
    for key in ["2", "enter", "enter"] {
        vcx.simulate_keystrokes(key);
        vcx.executor().advance_clock(pause);
    }
    shown(vcx, "perm-opt-allow-selected");
    nothing_answered(vcx);
    vcx.simulate_keystrokes("n");
    shown(vcx, "perm-writein-selected");

    vcx.simulate_click(composer, Modifiers::none());
    next_card(vcx, cancelled, "npm install");
    shown(vcx, "perm-writein-idle");
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("use pnpm".into()));
    vcx.simulate_keystrokes("ctrl-v");
    shown(vcx, "perm-writein-selected");

    state.update(vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    settle(vcx);
    next_card(vcx, cancelled, "npm test");
    vcx.executor().advance_clock(wait);
    vcx.simulate_input("2x");
    shown(vcx, "perm-opt-allow-selected");
    shown(vcx, "perm-writein-idle");
}

#[gpui::test]
fn closing_the_terminal_never_focuses_a_card_that_came_meanwhile(cx: &mut TestAppContext) {
    cx.update(sage_gpui::shell::register_keybindings);
    let (state, chat, vcx) = open_chat_with_a_request(cx);
    vcx.simulate_keystrokes("2 ctrl-j");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !vcx.update(|w, _| w.context_stack().iter().any(|c| c.contains("Terminal"))) {
        assert!(std::time::Instant::now() < deadline);
        settle(vcx);
        std::thread::sleep(Duration::from_millis(10));
    }
    change_turns(&state, &chat, vcx, |turns| {
        close_request(turns, ServerRequestState::AllowPending);
        ask_in_a_new_turn(turns, "rm -rf build");
    });
    vcx.simulate_keystrokes("ctrl-j");
    settle(vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.simulate_keystrokes("enter");
    settle(vcx);
    state.read_with(vcx, |s, _| {
        s.runtime.terminals().shutdown().unwrap();
        assert!(s.toasts.is_empty(), "the new card was answered");
    });
}
