use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AppContext as _, ClipboardItem, Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
    TestAppContext, VisualTestContext, point, px, size,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::{ImageMediaType, ImageSource};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageItemId, SageTurnId},
    lifecycle::{ServerRequestState, TurnState},
};
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection, hex_digest};
use sage_core::time::now_millis;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::ModelOption;
use sage_domain::resource::ResourceRef;
use sage_gpui::platform::label;
use sage_gpui::requests::RequestCard;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ANSWER_HOLD, ActiveOverlay, CitationSource, ComposerAttachment, ComposerCitationMeta,
    NEW_THREAD_KEY, PendingSendSnapshot, PermissionTarget, SettingsSection,
    SubagentTranscriptRequest, SurfacePage, UnsentPrompt, WorkbenchState, open_request_attention,
};
use sage_gpui::ui::Status;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewIntent, EditorReviewScope, RailAttention, SubagentUiState,
};
use sage_workbench_store::{
    ChatReadMark, CleanupScope, DataCleanupStore as _, PullRequestRecord, SurfacePreferences,
    UnsentWorkRow,
};
use sage_workspace::path_index::focus_project;
use uuid::Uuid;

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
const PERMISSION: &str = r#"{"kind":"permissionRequest","payload":{"category":"execute","summary":"npm test","offeredOptionKinds":["allow_once"],"alwaysAllowScopes":[]}}"#;
const LASTING: &str = r#"{"kind":"permissionRequest","payload":{"category":"execute","summary":"npm test","offeredOptionKinds":["allow_once","allow_always"],"alwaysAllowScopes":[]}}"#;
const QUESTION: &str = r#"{"kind":"permissionRequest","payload":{"category":"other","summary":"Which one?","alwaysAllowScopes":[],"userInput":{"questions":[{"id":"q1","header":"Pick","question":"Which one?","options":[{"label":"A","description":""},{"label":"B","description":""}]}]}}}"#;

const RESULT: &str = r#"{"kind":"text","payload":{"text":"All tests pass"}}"#;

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
           installed_at) VALUES(?1,?2,?3,0,1)",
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
         VALUES(?1,?2,?3,1,0,1024,0,0,1024,1)",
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
    let conn = rt.database().write_connection().unwrap();
    conn.execute(
        "UPDATE acp_session_usage SET item_count=item_count+1 WHERE session_id=?1",
        [session],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
               payload_digest,revision,created_at,updated_at,terminal_at)
             SELECT ?1,project_id,id,?3,?4,1,?8,'primary',json_extract(?6,'$.kind'),?5,
               CASE WHEN ?5='started' THEN 'waitingForApproval'
                 WHEN json_extract(?6,'$.kind')='toolCall' THEN 'failed' END,?1,?6,length(CAST(?6 AS BLOB)),?7,0,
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

fn seed_edit_texts(rt: &BackendRuntime, item: &str, file: &ResourceRef, [old, new]: [&str; 2]) {
    let connection = rt.database().write_connection().unwrap();
    connection
        .execute(
            "INSERT INTO acp_file_change_snapshots(item_id,project_id,chat_id,session_id,turn_id,
               runtime_epoch,diff_ordinal,snapshot_revision,root_id,relative_path,old_blob,
               new_blob,old_bytes,new_bytes,content_digest,created_at)
             SELECT id,project_id,chat_id,session_id,turn_id,1,0,1,?2,?3,CAST(?4 AS BLOB),
               CAST(?5 AS BLOB),length(?4),length(?5),payload_digest,updated_at
             FROM items WHERE id=?1",
            [item, &file.root_id, &file.relative_path, old, new],
        )
        .unwrap();
}

fn git_in(repo: &std::path::Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    command.args(["-c", "user.name=Sage", "-c", "user.email=test@sage.local"]);
    let status = command.args(args).current_dir(repo).status();
    assert!(status.unwrap().success());
}

fn seed_request(
    rt: &BackendRuntime,
    project: &str,
    chat: &str,
    payload: &str,
    at: i64,
) -> [String; 2] {
    let ids = seed_turn(rt, project, chat, "running", 1);
    seed_request_in(rt, project, chat, &ids, payload, at);
    ids
}

fn seed_request_in(
    rt: &BackendRuntime,
    project: &str,
    chat: &str,
    ids: &[String; 2],
    payload: &str,
    at: i64,
) {
    let request = seed_item(rt, chat, ids, "started", payload, at);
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

struct NowBench<'a> {
    cx: &'a mut VisualTestContext,
    state: Entity<WorkbenchState>,
    chats: Vec<String>,
    dirs: [PathBuf; 2],
}

impl Drop for NowBench<'_> {
    fn drop(&mut self) {
        for dir in &self.dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl NowBench<'_> {
    fn settle(&mut self, wait: u64) {
        self.cx
            .executor()
            .advance_clock(Duration::from_millis(wait));
        for _ in 0..4 {
            self.cx.run_until_parked();
            self.cx.update(|w, cx| w.draw(cx).clear(cx));
        }
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let at = self.cx.debug_bounds(selector).expect(selector).center();
        self.cx.simulate_click(at, Modifiers::default());
    }

    fn key(&mut self, key: &'static str, is_held: bool) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap().with_simulated_ime(),
            is_held,
            prefer_character_input: false,
        });
    }

    fn press(&mut self, key: &'static str) {
        self.key(key, false);
        self.cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
    }

    fn held(&mut self) -> Vec<(String, PermissionDecision)> {
        self.state.read_with(self.cx, |s, _| {
            let held = s.open_requests.held().iter();
            held.map(|held| {
                let chat = held.request.item.chat_id.as_str().to_owned();
                (chat, held.decision.clone())
            })
            .collect()
        })
    }

    fn end_request_of(&mut self, chat: usize) {
        let chat = self.chats[chat].clone();
        self.state.update(self.cx, |s, cx| {
            s.runtime
                .database()
                .write_connection()
                .unwrap()
                .execute(
                    "UPDATE server_requests SET state='cancelled',resolved_at=99 WHERE chat_id=?1",
                    [chat],
                )
                .unwrap();
            s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
        });
    }
}

fn open_now<'a>(cx: &'a mut TestAppContext, requests: &[&str]) -> NowBench<'a> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let dirs = [temp_dir("profile"), temp_dir("now")];
    let rt = BackendRuntime::open_in(dirs[0].clone()).expect("open runtime");
    let project = rt.create_project(&dirs[1]).unwrap().project.unwrap().id;
    let chats: Vec<_> = requests
        .iter()
        .map(|_| rt.create_chat(&project).unwrap())
        .collect();
    rt.create_chat(&project).unwrap();
    for (at, (chat, request)) in (10..).zip(chats.iter().zip(requests)) {
        seed_request(&rt, &project, chat, request, at);
    }
    let state = cx.new(|_| WorkbenchState::new(rt));
    let view_state = state.clone();
    let (_view, cx) = cx.add_window_view(move |w, cx| WorkbenchView::new(view_state, w, cx));
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    state.update(cx, |s, cx| {
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
    });
    let mut now = NowBench {
        cx,
        state,
        chats,
        dirs,
    };
    now.settle(0);
    now
}

#[gpui::test]
fn now_asks_one_request_at_a_time(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[QUESTION, PERMISSION]);
    assert!(now.shows("now-dismiss"), "question first");
    assert!(now.shows("now-next-1"));
    now.press("1");
    now.settle(300);
    assert!(now.held().is_empty(), "a key pressed too early is ignored");

    now.settle(350);
    now.click("now-skip");
    now.settle(350);
    assert!(!now.shows("now-dismiss"), "permission now in front");

    now.state.update(now.cx, |s, cx| {
        s.overlay = Some(ActiveOverlay::CommandPalette);
        cx.notify();
    });
    now.settle(0);
    now.cx.simulate_keystrokes("a d");
    now.settle(50);
    now.cx.simulate_keystrokes("escape");
    now.settle(50);
    now.press("1");
    now.settle(350);
    assert!(now.held().is_empty(), "typed for the command list");

    now.press("1");
    now.settle(300);
    let permission = (now.chats[1].clone(), PermissionDecision::AllowOnce);
    assert_eq!(now.held(), [permission]);
    assert!(now.shows("now-dismiss"), "next one is up");

    now.click("now-undo");
    now.settle(350);
    assert!(now.held().is_empty());
    assert!(!now.shows("now-dismiss"), "it came back");
}

#[gpui::test]
fn numbers_answer_again_after_a_visit_to_another_page(cx: &mut TestAppContext) {
    let pages = [
        SurfacePage::Threads,
        SurfacePage::Projects,
        SurfacePage::Recents,
        SurfacePage::Archive,
        SurfacePage::Apps,
    ];
    let mut now = open_now(cx, &[PERMISSION; 5]);
    for (answered, page) in (1..).zip(pages) {
        now.state
            .update(now.cx, |s, cx| s.open_surface_page(page, cx));
        now.settle(0);
        now.click("surface-rail-now");
        now.settle(350);
        now.press("1");
        now.settle(300);
        assert_eq!(now.held().len(), answered, "after {page:?}");
    }
}

#[gpui::test]
fn now_allows_a_long_command_only_after_showing_all_of_it(cx: &mut TestAppContext) {
    let steps = (1..40).map(|step| format!("step {step} &&\\n"));
    let long = PERMISSION.replace("npm test", &(steps.collect::<String>() + "rm -rf build"));
    let edit = PERMISSION.replace("execute", "edit");
    let edit = edit.replace(
        "npm test",
        "Edit src/__init__.py and **/*.rs\\n+api = [redacted]",
    );
    let form = r#""reason":"tickets: Which project?","userInput""#;
    let form = QUESTION.replace(r#""userInput""#, form);
    let mut now = open_now(cx, &[&long, &edit, &form]);
    let lines = now.state.read_with(now.cx, |s, _| {
        let cards = s.open_requests.waiting().map(|r| RequestCard::new(s, r));
        cards
            .map(|card| card.unwrap())
            .inspect(|card| assert!(card.suggests_first, "{card:?}"))
            .map(|card| card.line())
            .collect::<Vec<_>>()
            .join("\n")
    });
    assert!(lines.contains(": step 1 && …"), "{lines}");
    assert!(
        lines.contains(": Edit src/__init__.py and **/*.rs …"),
        "{lines}"
    );
    assert!(lines.contains("tickets: Which project?"), "{lines}");
    now.settle(350);
    assert!(now.shows("perm-summary-cut"));

    now.press("1");
    now.settle(300);
    assert!(now.held().is_empty(), "1 shows the rest first");
    assert!(!now.shows("perm-summary-cut"));
    let page = now.cx.debug_bounds("surface-page-now").unwrap();
    let allow = now.cx.debug_bounds("now-choice-1").unwrap();
    assert!(allow.bottom() < page.bottom(), "the end is in view");

    now.settle(350);
    now.press("1");
    now.settle(300);
    assert_eq!(now.held()[0].1, PermissionDecision::AllowOnce);
}

#[gpui::test]
fn a_request_that_ends_under_a_typed_reply_keeps_the_text(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION, PERMISSION]);
    now.settle(350);
    now.click("now-reply");
    now.cx.simulate_input("use version ");
    now.end_request_of(0);
    now.settle(400);
    let first = now.chats[0].clone();
    let kept = now
        .state
        .read_with(now.cx, |s, _| s.restored_drafts.get(&first).cloned());
    assert_eq!(kept.as_deref(), Some("use version "));

    for key in ["1", "backspace", "1"] {
        now.press(key);
        now.settle(150);
    }
    assert!(now.held().is_empty(), "the keys were meant for the reply");

    now.press("tab");
    now.settle(350);
    now.press("1");
    now.settle(300);
    assert_eq!(now.held()[0].0, now.chats[1]);
}

#[gpui::test]
fn numbers_answer_nothing_while_the_threads_cannot_be_shown(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION]);
    now.state.update(now.cx, |s, cx| {
        s.bootstrap_error = Some("offline".into());
        cx.notify();
    });
    now.settle(400);
    assert!(!now.shows("now-card"));
    now.press("1");
    now.settle(300);
    assert!(now.held().is_empty());
}

#[gpui::test]
fn a_reply_cut_short_by_a_failed_load_does_not_answer(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION]);
    now.settle(350);
    now.click("now-reply");
    now.cx.simulate_input("use version ");
    for error in [Some("offline".into()), None] {
        now.state.update(now.cx, |s, cx| {
            s.bootstrap_error = error;
            cx.notify();
        });
        now.settle(400);
    }
    assert!(now.shows("now-card"));
    now.press("1");
    now.settle(300);
    assert!(now.held().is_empty(), "the key was meant for the reply");

    now.press("tab");
    now.settle(350);
    now.press("1");
    now.settle(300);
    assert_eq!(now.held().len(), 1);
}

#[gpui::test]
fn numbers_answer_the_request_that_was_just_clicked(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION, QUESTION]);
    now.settle(350);
    now.click("now-next-1");
    now.settle(350);
    now.press("1");
    now.settle(300);
    assert_eq!(now.held().len(), 1, "after a click under Up next");

    now.click("now-undo");
    now.settle(350);
    assert!(now.held().is_empty());
    now.press("1");
    now.settle(300);
    assert_eq!(now.held().len(), 1, "after a click on Undo");
}

#[gpui::test]
fn one_press_or_double_click_answers_one_request(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[QUESTION; 4]);
    now.settle(350);
    now.key("1", false);
    for _ in 0..40 {
        now.settle(50);
        now.key("1", true);
    }
    now.settle(0);
    assert_eq!(now.held().len(), 1);

    now.click("now-dismiss");
    now.settle(150);
    now.click("now-dismiss");
    now.settle(150);
    assert_eq!(now.held().len(), 2);
}

#[gpui::test]
fn undo_brings_back_a_form_as_it_was_filled_in(cx: &mut TestAppContext) {
    let mut now = open_now(
        cx,
        &[
            r#"{"kind":"permissionRequest","payload":{"category":"other","summary":"Two things","alwaysAllowScopes":[],"userInput":{"questions":[{"id":"q1","header":"One","question":"Which one?","options":[{"label":"A","description":""},{"label":"B","description":""}]},{"id":"q2","header":"Two","question":"And here?","options":[{"label":"C","description":""}]}]}}}"#,
        ],
    );
    now.settle(350);
    now.click("now-option-q1-B");
    now.click("now-option-q2-C");
    now.click("now-choice-1");
    now.settle(150);
    let sent = now.held();
    assert_eq!(sent.len(), 1);

    now.click("now-undo");
    now.settle(350);
    assert!(now.held().is_empty());
    now.click("now-choice-1");
    now.settle(150);
    assert_eq!(now.held(), sent);
}

fn install_every_agent(now: &mut NowBench) {
    now.state.update(now.cx, |s, _| {
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            harness.install_state = "available".into();
        }
    });
}

fn only_chat(rt: &BackendRuntime) -> String {
    let database = rt.database().connection();
    database
        .query_row("SELECT id FROM chats", [], |row| row.get(0))
        .unwrap()
}

fn sent_prompt(now: &mut NowBench) -> Option<String> {
    now.state.read_with(now.cx, |s, _| {
        let mut sends = s.pending_send_turns.values();
        sends.next().map(|send| send.prompt_text.clone())
    })
}

#[gpui::test]
fn a_thread_continued_in_surface_carries_an_editable_summary(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let old = only_chat(&rt);
    let ids = seed_turn(&rt, &project, &old, "completed", 10);
    let folder: String = rt
        .database()
        .connection()
        .query_row("SELECT id FROM project_roots", [], |row| row.get(0))
        .unwrap();
    let asked =
        |text: &str| format!(r#"{{"kind":"text","payload":{{"role":"user","text":"{text}"}}}}"#);
    let answer = |text: &str| format!(r#"{{"kind":"text","payload":{{"text":"{text}"}}}}"#);
    let long_answer = format!(
        "I read /a first. {}The test passes",
        "More work. ".repeat(600)
    );
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{folder}","relativePath":"src/login.rs"}}}},"summary":"login","additions":1,"deletions":1,"operation":"updated","truncated":false}}}}"#
    );
    let second = [ids[0].clone(), Uuid::new_v4().to_string()];
    let turn = "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         SELECT ?2,project_id,chat_id,session_id,1,2,?2,state,delivery_state,1,13,13,13
         FROM turns WHERE id=?1";
    let database = rt.database().write_connection().unwrap();
    database.execute(turn, [&ids[1], &second[1]]).unwrap();
    drop(database);
    for (at, turn, payload) in [
        (11, &ids, asked("Fix the login")),
        (12, &ids, answer("Looking at it")),
        (13, &ids, edit),
        (14, &second, asked("Now add a test")),
        (15, &second, asked("Also cover the timeout")),
        (16, &second, answer(&long_answer)),
    ] {
        seed_item(&rt, &old, turn, "completed", &payload, at);
    }
    let stored = || -> String {
        let chat = "SELECT (SELECT group_concat(id||payload_json||revision) FROM items
             WHERE chat_id=?1)||projection_revision||'/'||updated_at FROM chats WHERE id=?1";
        let database = rt.database().connection();
        database.query_row(chat, [&old], |row| row.get(0)).unwrap()
    };
    let before = stored();

    now.state.update(now.cx, |s, cx| {
        s.projects[0].rail_chats[0].last_binding_id = Some("antigravity-acp".into());
        s.select_harness_for_chat(NEW_THREAD_KEY, "codex".into(), cx);
        s.select_access_mode_for_chat(NEW_THREAD_KEY, Some(SessionAccessMode::Ask), cx);
        s.choose_new_thread_project(None, cx);
        s.continue_in_surface(&old, cx);
        assert!(s.new_thread_project().is_some());
        let unsent = UnsentPrompt {
            prompt: "Too early".into(),
            plan_mode: false,
            images: Vec::new(),
            snapshot: PendingSendSnapshot {
                raw_draft: String::new(),
                attachments: Vec::new(),
                chips: Vec::new(),
            },
        };
        assert!(s.start_thread(unsent, false, cx).is_err(), "still loading");
    });
    now.settle(0);
    let agent = |s: &WorkbenchState| s.selection_for_chat(NEW_THREAD_KEY).harness_id;
    let chosen = now.state.read_with(now.cx, |s, _| agent(s));
    assert_eq!(chosen.as_deref(), Some("antigravity"), "the old agent");
    assert!(!now.shows("carried-goes-to"));
    now.state.update(now.cx, |s, cx| {
        s.select_harness_for_chat(NEW_THREAD_KEY, "codex".into(), cx);
    });
    now.settle(0);
    assert!(now.shows("carried-goes-to"), "another agent is named");
    now.click("carried-summary");
    now.settle(0);
    now.cx.simulate_input("Mind the timeout. ");
    now.cx.simulate_keystrokes("escape");
    now.settle(0);
    assert!(now.cx.debug_bounds("carried-editor").is_none());
    now.cx.simulate_input("Go on");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);

    let prompt = sent_prompt(&mut now).expect("sent");
    let parts = [
        "Go on",
        "Mind the timeout. This is a summary of an earlier Sage thread",
        "First request:\nFix the login",
        "Latest request:\nNow add a test\n\nAlso cover the timeout",
        "Last answer:\nI read [redacted] first.",
        "[…]",
        "The test passes",
        "src/login.rs",
    ];
    let found: Vec<_> = parts.iter().map(|part| prompt.find(part)).collect();
    assert!(
        found.iter().all(Option::is_some) && found.is_sorted(),
        "{prompt}"
    );
    assert!(now.cx.debug_bounds("carried-summary").is_none());
    assert_eq!(stored(), before, "the old thread is unchanged");
    let own = |now: &mut NowBench| {
        let own = (now.state).read_with(now.cx, |s, _| s.selection_for_chat(NEW_THREAD_KEY));
        (own.harness_id.unwrap(), own.access_mode.unwrap())
    };
    assert_eq!(own(&mut now), ("codex".into(), SessionAccessMode::Ask));
    let project = |now: &mut NowBench| {
        (now.state).read_with(now.cx, |s, _| s.new_thread_project().map(|p| p.id.clone()))
    };
    assert_eq!(project(&mut now), None, "the project chosen before");
    now.state
        .update(now.cx, |s, cx| s.continue_in_surface(&old, cx));
    now.settle(0);
    now.state.update(now.cx, |s, cx| {
        s.select_access_mode_for_chat(NEW_THREAD_KEY, Some(SessionAccessMode::Plan), cx);
    });
    now.cx.simulate_input("And this");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);
    assert_eq!(own(&mut now), ("codex".into(), SessionAccessMode::Plan));

    now.state.update(now.cx, |s, cx| {
        s.continue_in_surface(&old, cx);
        s.set_composer_draft(NEW_THREAD_KEY, "After a restart".into(), cx);
        s.set_plan_mode(NEW_THREAD_KEY, true);
    });
    now.settle(1_500);
    now.state.update(now.cx, |s, cx| {
        *s = WorkbenchState::new(rt.clone());
        cx.notify();
    });
    let is_checking = || {
        let agents = rt.harness_definitions();
        let mut agents = agents.iter();
        agents.any(|agent| agent.install_state == "detecting" || agent.version_checking)
    };
    let started = std::time::Instant::now();
    while is_checking() {
        assert!(started.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(20));
    }
    now.settle(0);
    install_every_agent(&mut now);
    now.settle(0);
    assert_eq!(own(&mut now).0, "antigravity");
    now.click("composer-new-thread");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);
    assert_eq!(own(&mut now), ("codex".into(), SessionAccessMode::Plan));
    let planning = rt.settings().planning_chat_ids().unwrap();
    assert_eq!(planning.len(), 2, "the box and the new chat");

    let run = |sql| {
        let database = rt.database().write_connection().unwrap();
        database.execute_batch(sql).unwrap();
    };
    run("CREATE TRIGGER full BEFORE INSERT ON chats BEGIN SELECT RAISE(ABORT, 'full'); END");
    now.state
        .update(now.cx, |s, cx| s.continue_in_surface(&old, cx));
    now.settle(0);
    now.cx.simulate_input("Again");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);
    assert_eq!(own(&mut now).0, "antigravity", "a retry asks the old agent");
    assert!(project(&mut now).is_some(), "in the old project");
    assert!(now.shows("carried-summary"));
    run("DROP TRIGGER full");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);
    assert_eq!(own(&mut now), ("codex".into(), SessionAccessMode::Plan));
}

#[gpui::test]
fn a_digit_typed_for_a_summary_answers_no_request(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION]);
    install_every_agent(&mut now);
    now.state.update(now.cx, |s, cx| {
        let old = now.chats[0].clone();
        s.continue_in_surface(&old, cx);
    });
    now.settle(350);
    now.click("carried-by-hand");
    let search = label("cmd-k", "ctrl-k");
    let commands = label("cmd-shift-p", "ctrl-shift-p");
    let settings = label("cmd-,", "ctrl-,");
    for open in [search, commands, settings, search] {
        now.settle(0);
        now.cx.simulate_input("line ");
        now.cx.simulate_keystrokes(open);
        now.settle(350);
        now.cx.simulate_keystrokes("escape");
        now.settle(350);
        now.cx.simulate_keystrokes("1");
        now.settle(350);
        assert!(now.held().is_empty(), "after {open}");
        now.state.read_with(now.cx, |s, _| {
            assert_eq!(s.surface_page, SurfacePage::Now);
            let draft = s.composer_drafts.get(NEW_THREAD_KEY);
            assert_eq!(draft.map(String::as_str), Some("1"), "after {open}");
        });
        now.cx.simulate_keystrokes("backspace");
        now.click("carried-summary");
    }
}

#[gpui::test]
fn a_digit_typed_after_dictating_answers_no_request(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION]);
    let dictate = |now: &mut NowBench, on: bool| {
        now.state.update(now.cx, |s, cx| {
            if on {
                s.voice_state.dictating_chat_id = Some(NEW_THREAD_KEY.into());
            } else {
                let ended = BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                };
                s.handle_backend_event(ended, cx);
            }
            cx.notify();
        });
        now.settle(350);
    };
    dictate(&mut now, true);
    let frame = now.cx.debug_bounds("composer-new-thread").unwrap();
    let edge = frame.origin + point(px(3.0), px(3.0));
    now.cx.simulate_click(edge, Modifiers::default());
    now.press("1");
    dictate(&mut now, false);
    now.cx.simulate_input("1 more");
    now.cx
        .write_to_clipboard(ClipboardItem::new_string(" line".into()));
    now.cx.simulate_keystrokes(label("cmd-v", "ctrl-v"));
    now.settle(350);
    assert!(now.held().is_empty());
    now.state.read_with(now.cx, |s, _| {
        let draft = s.composer_drafts.get(NEW_THREAD_KEY);
        assert_eq!(draft.map(String::as_str), Some("1 more line"));
    });
}

#[gpui::test]
fn a_summary_changed_after_a_failed_send_is_the_one_sent(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    now.state.update(now.cx, |s, cx| {
        let old = only_chat(&s.runtime);
        s.continue_in_surface(&old, cx);
    });
    now.settle(0);
    now.click("carried-by-hand");
    now.settle(0);
    now.cx.simulate_input("private line");
    now.cx.simulate_keystrokes("escape");
    now.settle(0);
    now.cx.simulate_input("Go on");
    now.cx.simulate_keystrokes("ctrl-enter");
    now.settle(0);
    let chat = now.state.update(now.cx, |s, cx| {
        let chat = s.active_chat_id.clone().unwrap();
        s.handle_backend_event(
            BackendEvent::SendFailed {
                chat_id: chat.clone(),
                prompt: "Go on".into(),
                error: "offline".into(),
            },
            cx,
        );
        chat
    });
    now.settle(0);
    now.click("carried-summary");
    now.settle(0);
    now.cx.simulate_keystrokes("ctrl-a backspace");
    now.cx.simulate_input("The login is done");
    now.settle(0);
    now.state.read_with(now.cx, |s, _| {
        assert_eq!(s.context_chips_for(&chat)[0].payload, "The login is done");
    });
}

#[gpui::test]
fn a_thread_without_a_summary_can_be_continued_by_hand(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let empty = only_chat(&rt);
    now.state
        .update(now.cx, |s, cx| s.continue_in_surface(&empty, cx));
    now.settle(0);
    now.click("carried-retry");
    now.settle(0);
    assert!(now.cx.debug_bounds("carried-summary").is_none());
    let reopened = |now: &mut NowBench| {
        now.settle(1_500);
        let runtime = now.state.read_with(now.cx, |s, _| s.runtime.clone());
        WorkbenchState::new(runtime)
    };
    let after = reopened(&mut now);
    assert!(after.context_chips_for(NEW_THREAD_KEY).is_empty());
    assert!(
        after.carried_load().is_none(),
        "a failed summary is dropped"
    );
    now.click("carried-by-hand");
    now.settle(0);
    now.cx.simulate_input("The login is done");
    now.cx.simulate_keystrokes("escape");
    now.settle(0);
    assert!(now.cx.debug_bounds("carried-load").is_none());
    let after = reopened(&mut now);
    let [summary] = after.context_chips_for(NEW_THREAD_KEY) else {
        panic!("the written summary is back once");
    };
    assert!(summary.is_carried() && summary.label.ends_with("Your summary"));
    assert_eq!(summary.payload, "The login is done");
    now.cx.simulate_input("Go on");
    now.cx.simulate_keystrokes("enter");
    now.settle(0);
    let prompt = sent_prompt(&mut now).expect("sent");
    assert!(prompt.contains("The login is done"), "{prompt}");
    let after = reopened(&mut now);
    let kept: Vec<_> = after.composer_context_chips.values().flatten().collect();
    assert_eq!(
        kept.len(),
        1,
        "the agent does not have it, so it is back once"
    );

    let ids = seed_turn(&rt, &project, &empty, "completed", 10);
    let answer = r#"{"kind":"text","payload":{"text":"All done"}}"#;
    seed_item(&rt, &empty, &ids, "completed", answer, 11);
    now.state
        .update(now.cx, |s, cx| s.continue_in_surface(&empty, cx));
    now.settle(0);
    now.state.read_with(now.cx, |s, _| {
        let [summary] = s.context_chips_for(NEW_THREAD_KEY) else {
            panic!("an answer without a request is carried");
        };
        assert!(summary.payload.ends_with("Last answer:\nAll done"));
    });
}

#[gpui::test]
fn an_access_choice_is_not_lost_when_many_chats_have_one(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let rt = now.state.read_with(now.cx, |s, _| s.runtime.clone());
    let blank = only_chat(&rt);
    let choose = |now: &mut NowBench, chat: &str, mode| {
        now.state.update(now.cx, |s, cx| {
            s.select_access_mode_for_chat(chat, Some(mode), cx);
        });
    };
    choose(&mut now, NEW_THREAD_KEY, SessionAccessMode::Ask);
    choose(&mut now, &blank, SessionAccessMode::Ask);
    now.settle(0);
    let unsent: Vec<_> = (0..20).map(|chat| format!("unsent {chat}")).collect();
    for chat in &unsent {
        now.state.update(now.cx, |s, _| {
            s.composer_drafts.insert(chat.clone(), "Not sent".into());
        });
        choose(&mut now, chat, SessionAccessMode::Ask);
    }
    for other in 0..1_000 {
        choose(&mut now, &format!("{other}"), SessionAccessMode::Auto);
    }
    now.state.update(now.cx, |s, cx| {
        s.chat_selections.remove(&blank);
        s.selected_access_mode = None;
        s.select_chat(blank.clone(), cx);
        let others = [NEW_THREAD_KEY.to_owned(), blank];
        for chat in unsent.iter().chain(&others) {
            let access = s.selection_for_chat(chat).access_mode;
            assert_eq!(access, Some(SessionAccessMode::Ask), "{chat}");
        }
    });
}

const ASKED: &str = r#"{"kind":"text","payload":{"role":"user","text":"Fix\nthe login"}}"#;

fn finished_chat(now: &mut NowBench, answer: &str) -> (String, [String; 2]) {
    install_every_agent(now);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let chat = only_chat(&rt);
    let ids = seed_turn(&rt, &project, &chat, "completed", 10);
    let folder: String = rt
        .database()
        .connection()
        .query_row("SELECT id FROM project_roots", [], |row| row.get(0))
        .unwrap();
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{folder}","relativePath":"src/login.rs"}}}},"summary":"login","additions":1,"deletions":1,"operation":"updated","truncated":false}}}}"#
    );
    let answer = format!(r#"{{"kind":"text","payload":{{"text":"{answer}"}}}}"#);
    for (at, payload) in (11..).zip([ASKED, &edit, &answer]) {
        seed_item(&rt, &chat, &ids, "completed", payload, at);
    }
    now.state.update(now.cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(chat.clone(), cx);
        s.handle_backend_event(BackendEvent::Resync, cx);
    });
    for _ in 0..3 {
        now.settle(1_000);
    }
    (chat, ids)
}

#[gpui::test]
fn another_default_agent_counts_for_new_chats_only(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, _) = finished_chat(&mut now, "Fixed");
    now.state.update(now.cx, |s, cx| {
        s.select_access_mode_for_chat(&chat, Some(SessionAccessMode::Auto), cx);
        s.open_settings_section(SettingsSection::Harnesses, cx);
    });
    let selection = |now: &mut NowBench, chat: &str| {
        now.state
            .read_with(now.cx, |s, _| s.selection_for_chat(chat))
    };
    let before = selection(&mut now, &chat);
    assert_eq!(before.harness_id.as_deref(), Some("antigravity"));
    now.settle(1_000);
    now.click("default-harness-codex");
    now.settle(1_000);
    assert_eq!(selection(&mut now, &chat), before);
    let agent = |now: &mut NowBench, chat: &str| selection(now, chat).harness_id;
    let codex = Some("codex".to_owned());
    assert_eq!(agent(&mut now, NEW_THREAD_KEY), codex);

    let rt = now.state.read_with(now.cx, |s, _| s.runtime.clone());
    now.state.update(now.cx, |s, cx| {
        *s = WorkbenchState::new(rt.clone());
        s.reload_bootstrap();
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(chat.clone(), cx);
    });
    install_every_agent(&mut now);
    now.settle(1_000);
    let restarted = selection(&mut now, &chat);
    assert_eq!(restarted.harness_id, before.harness_id);
    assert_eq!(restarted.access_mode, Some(SessionAccessMode::Auto));

    let empty = now.state.update(now.cx, |s, cx| {
        s.create_projectless_new_chat(cx);
        s.active_chat_key()
    });
    now.settle(1_000);
    assert_eq!(agent(&mut now, &empty), codex);
    let choose = |now: &mut NowBench, pill| {
        now.state.update(now.cx, |s, cx| {
            s.open_settings_section(SettingsSection::Harnesses, cx);
        });
        now.settle(1_000);
        now.click(pill);
        now.settle(1_000);
    };
    choose(&mut now, "default-harness-claude-code");
    let claude = Some("claude-code".to_owned());
    assert_eq!(agent(&mut now, &empty), claude, "nobody has touched it");
    choose(&mut now, "default-harness-antigravity");
    now.state.update(now.cx, |s, _| {
        let gemini = ModelOption {
            id: "gemini".into(),
            name: "Gemini".into(),
            description: None,
            is_default: Some(true),
            context_window: None,
            effort_levels: None,
        };
        s.cache_harness_models("antigravity".to_owned(), vec![gemini]);
    });
    choose(&mut now, "default-harness-claude-code");
    assert_eq!(agent(&mut now, &empty), claude, "its models arrived later");
    now.state.update(now.cx, |s, cx| {
        s.set_composer_draft(&empty, "Fix the login".to_owned(), cx);
        s.chat_selections.remove(&empty);
    });
    choose(&mut now, "default-harness-codex");
    now.state.update(now.cx, |s, cx| {
        s.handle_backend_event(BackendEvent::HarnessesUpdated, cx);
    });
    assert_eq!(agent(&mut now, &empty), claude, "it holds text");
    install_every_agent(&mut now);
    now.state.update(now.cx, |s, cx| {
        s.set_composer_draft(&empty, String::new(), cx);
        s.select_access_mode_for_chat(&empty, Some(SessionAccessMode::Plan), cx);
    });
    choose(&mut now, "default-harness-claude-code");
    choose(&mut now, "default-harness-codex");
    assert_eq!(agent(&mut now, &empty), claude, "its access was chosen");
}

#[gpui::test]
fn the_status_bar_opens_the_chat_that_works_in_the_folder(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let chat = only_chat(&rt);
    let [_, turn] = seed_turn(&rt, &project, &chat, "running", 10);
    let show_editor = |now: &mut NowBench| {
        now.state.update(now.cx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Editor, cx);
            let changed = BackendEvent::ProjectionChanged {
                project_id: project.clone(),
                chat_id: chat.clone(),
            };
            s.handle_backend_event(changed, cx);
        });
        for _ in 0..3 {
            now.settle(1_000);
        }
    };
    show_editor(&mut now);
    now.click("editor-status-agent");
    now.settle(0);
    now.state.read_with(now.cx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.active_chat_id.as_deref(), Some(&*chat));
    });

    let finish = "UPDATE turns SET state='completed',terminal_at=11,updated_at=11 WHERE id=?1";
    let changed = rt
        .database()
        .write_connection()
        .unwrap()
        .execute(finish, [turn]);
    assert_eq!(changed.unwrap(), 1);
    show_editor(&mut now);
    assert!(!now.shows("editor-status-agent"));
}

#[gpui::test]
fn a_double_click_on_reopen_stays_in_the_chat(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, _) = finished_chat(&mut now, &"One more line.\\n\\n".repeat(80));
    now.state
        .update(now.cx, |s, cx| s.set_done(&chat, true, cx));
    now.settle(1_000);
    let reopen = now.cx.debug_bounds("reopen-work-primary").unwrap().center();
    now.click("reopen-work-primary");
    now.settle(100);
    let review = now.cx.debug_bounds("review-work-primary").unwrap();
    assert!(review.contains(&reopen), "{review:?} covers {reopen:?}");
    let button = gpui::MouseButton::Left;
    now.cx.simulate_event(gpui::MouseDownEvent {
        button,
        position: reopen,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    now.cx.simulate_event(gpui::MouseUpEvent {
        button,
        position: reopen,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    now.settle(100);
    let mode = |s: &WorkbenchState, _: &gpui::App| s.window_mode;
    assert_eq!(
        now.state.read_with(now.cx, mode),
        WorkbenchWindowMode::Agent
    );
}

#[gpui::test]
fn work_waits_for_its_subagents_and_not_for_a_side_thread(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, ids) = finished_chat(&mut now, "Fixed");
    assert!(now.shows("review-work-primary"));
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let offers_review_after_change = |now: &mut NowBench, chat_id: String| {
        let project_id = project.clone();
        let changed = BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        };
        now.state
            .update(now.cx, |s, cx| s.handle_backend_event(changed, cx));
        for _ in 0..3 {
            now.settle(1_000);
        }
        now.shows("review-work-primary")
    };
    let side_thread = rt.create_side_thread(&project, &chat).unwrap();
    seed_turn(&rt, &project, &side_thread, "running", 20);
    assert!(offers_review_after_change(&mut now, side_thread));

    let own_subagent = r#"{"kind":"collaboration","payload":{"label":"Reader","message":null,"receiverLabels":[],"operation":"started","agentKey":"reader"}}"#;
    let item_id = seed_item(&rt, &chat, &ids, "completed", own_subagent, 14);
    now.state.update(now.cx, |s, cx| {
        let reader = SubagentTranscriptRequest {
            parent_chat_id: chat.clone(),
            item_id,
            child_thread_id: "reader".into(),
            role_label: "Reader".into(),
            identity: sage_ui_model::resolve_native_identity(None, None, None, &[]),
            ui_state: SubagentUiState::Running,
            state_reason: None,
            stalled: false,
        };
        s.open_subagent(reader, cx);
    });
    let is_offered = offers_review_after_change(&mut now, chat.clone());
    assert!(is_offered, "nothing runs it any more");
    let shown = (now.state).read_with(now.cx, |s, _| s.right_pane_subagents.tabs[0].1.ui_state);
    assert_eq!(shown.label(), "Interrupted", "its own tab says so too");
    for (state, is_offered) in [("running", false), ("completed", true)] {
        change_turns(&now.state, &chat, now.cx, |turns| {
            for item in turns[0].items.as_mut_slice() {
                if let ItemContent::Collaboration { agent_states, .. } = &mut item.content {
                    agent_states.as_mut_slice()[0].1 = SafeText::new("state", state).unwrap();
                }
            }
        });
        assert_eq!(now.shows("review-work-primary"), is_offered);
    }

    let child = rt.create_chat(&project).unwrap();
    seed_subagent(&rt, &project, &chat, &child);
    seed_turn(&rt, &project, &child, "running", 30);
    assert!(!offers_review_after_change(&mut now, child));
}

#[gpui::test]
fn a_refused_subagent_is_one_of_the_actions_and_not_a_subagent(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, ids) = finished_chat(&mut now, "Fixed");
    let (rt, project_id) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let refused = r#"{"kind":"toolCall","payload":{"category":"mcp","label":"sage_spawn_subthread","inputSummary":"{\"title\":\"Count\"}","outputSummary":"{\"error\":{\"message\":\"Four are running.\"}}"}}"#;
    let item_id = seed_item(&rt, &chat, &ids, "completed", refused, 14);
    let changed = BackendEvent::ProjectionChanged {
        project_id,
        chat_id: chat,
    };
    (now.state).update(now.cx, |s, cx| s.handle_backend_event(changed, cx));
    for _ in 0..3 {
        now.settle(1_000);
    }
    let turn = &ids[1];
    let row: &'static str = format!("sub-tool-primary-{item_id}").leak();
    now.click("turn-work-hdr:closed:Worked · 2 actions");
    now.settle(1_000);
    assert!(now.shows(row));
    assert!(!now.shows(format!("subagents-primary-{turn}").leak()));
}

#[gpui::test]
fn a_finished_turn_without_anything_to_show_has_no_row(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, _) = finished_chat(&mut now, "Fixed");
    let empty = Uuid::new_v4().to_string();
    let row: &'static str = format!("turn-row-{empty}").leak();
    let picture = ItemContent::Image {
        media_type: ImageMediaType::Png,
        data_url: SafeText::new("image", "data:image/png;base64,iVBORw0KGgo=").unwrap(),
        source: ImageSource::Agent,
    };
    let states = [
        (TurnState::Running, None, true),
        (TurnState::Completed, None, false),
        (TurnState::Completed, Some(picture), true),
    ];
    for (at, (state, content, is_shown)) in states.into_iter().enumerate() {
        change_turns(&now.state, &chat, now.cx, |turns| {
            turns.drain(..at.min(1));
            let mut reported = turns[0].clone();
            let mut item = reported.items.as_slice()[0].clone();
            reported.id = SageTurnId::parse(empty.clone()).unwrap();
            reported.state = state;
            let items = content.map(|content| {
                item.content = content;
                item
            });
            reported.items = BoundedVec::new("items", items.into_iter().collect()).unwrap();
            turns.insert(0, reported);
        });
        assert_eq!(now.shows(row), is_shown, "{state:?}");
    }
}

#[gpui::test]
fn the_only_running_thread_on_now_lists_the_agents_own_subagents(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let chat = only_chat(&rt);
    let ids = seed_turn(&rt, &project, &chat, "running", 10);
    seed_item(&rt, &chat, &ids, "completed", ASKED, 11);
    let reader = r#"{"kind":"collaboration","payload":{"label":"Reader","message":null,"receiverLabels":[],"operation":"started","agentKey":"reader"}}"#;
    let item = seed_item(&rt, &chat, &ids, "completed", reader, 12);
    (now.state).update(now.cx, |s, cx| {
        s.handle_backend_event(BackendEvent::Resync, cx);
    });
    for _ in 0..3 {
        now.settle(1_000);
    }
    assert!(now.shows("now-only-thread"));
    assert!(now.shows(format!("now-subagent-{item}").leak()));
}

#[gpui::test]
fn a_full_project_says_so_once_and_keeps_the_text(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    while rt.create_chat(&project).is_ok() {}
    now.cx.simulate_input("Fix the login");
    now.cx.simulate_keystrokes("enter");
    for _ in 0..3 {
        now.settle(1_000);
    }
    assert!(now.shows("send-error-banner-new-thread"));
    now.state.read_with(now.cx, |s, _| {
        let error = &s.last_send_errors[NEW_THREAD_KEY];
        assert!(error.contains("Archive a thread"), "{error}");
        assert!(!error.contains("resource limit"), "{error}");
        assert!(s.toasts.is_empty(), "the message box already says it");
        assert_eq!(s.composer_drafts[NEW_THREAD_KEY], "Fix the login");
    });
}

#[gpui::test]
fn a_thread_and_its_side_thread_wait_on_now_as_one(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, _) = finished_chat(&mut now, "Fixed");
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let side_thread = rt.create_side_thread(&project, &chat).unwrap();
    seed_turn(&rt, &project, &side_thread, "completed", 20);
    now.state.update(now.cx, |s, cx| {
        s.handle_backend_event(BackendEvent::Resync, cx);
        s.open_surface_page(SurfacePage::Now, cx);
    });
    for _ in 0..3 {
        now.settle(1_000);
    }
    assert!(!now.shows("now-inbox-empty"));
    assert!(!now.shows("now-next-1"));
}

#[gpui::test]
fn a_pin_waits_for_the_new_first_message_after_a_rewind(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, ids) = finished_chat(&mut now, "Fixed");
    now.click("hdr-pin-request-primary");
    now.settle(0);
    assert!(now.shows("pinned-request-primary"));
    let (rt, project) =
        (now.state).read_with(now.cx, |s, _| (s.runtime.clone(), s.projects[0].id.clone()));
    let undone = r#"{"cutAt":null}"#;
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO session_facts SELECT project_id,chat_id,id,1,?2,'turnUndone',?3,length(?3),
               ?4,1,1 FROM agent_sessions WHERE id=?1",
            (&ids[0], &ids[1], undone, hex_digest(undone.as_bytes())),
        )
        .unwrap();
    let toasts = now.state.read_with(now.cx, |s, _| s.toasts.len());
    now.state
        .update(now.cx, |s, cx| s.reload_pinned_request(&chat, cx));
    now.settle(0);
    assert!(!now.shows("pinned-request-primary"));
    now.state.read_with(now.cx, |s, _| {
        assert!(s.is_request_pinned(&chat));
        assert_eq!(s.toasts.len(), toasts, "nobody pressed the pin");
    });

    let next = [ids[0].clone(), Uuid::new_v4().to_string()];
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             SELECT ?2,project_id,chat_id,session_id,1,2,?2,'completed','correlated',1,30,30,30
             FROM turns WHERE id=?1",
            [&ids[1], &next[1]],
        )
        .unwrap();
    let continued = r#"{"kind":"text","payload":{"role":"user","text":"Go on\n\n[Context: Login · Summary + login.rs]\nThis is a summary"}}"#;
    seed_item(&rt, &chat, &next, "completed", continued, 30);
    now.state.update(now.cx, |s, cx| {
        s.reload_chat_page(&project, &chat, cx);
    });
    now.settle(1_000);
    assert!(now.shows("pinned-request-primary"));
    let pinned = now.state.read_with(now.cx, |s, _| s.pinned_request(&chat));
    assert_eq!(pinned.as_deref(), Some("Go on"), "without Sage's summary");
}

#[gpui::test]
fn finished_work_can_be_reviewed_reopened_and_continued(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, ids) = finished_chat(&mut now, "Fixed");
    let file: &'static str = format!("fedit-open-primary-{}-0", ids[1]).leak();
    assert!(now.shows(file), "one changed file is listed at once");

    now.click("hdr-pin-request-primary");
    now.settle(0);
    assert!(now.shows("pinned-request-primary"));
    let pinned = now.state.read_with(now.cx, |s, _| s.pinned_request(&chat));
    assert_eq!(pinned.as_deref(), Some("Fix the login"));
    now.click("unpin-request-primary");
    now.settle(0);
    assert!(!now.shows("pinned-request-primary"));

    now.state
        .update(now.cx, |s, cx| s.set_done(&chat, true, cx));
    now.settle(0);
    assert!(!now.shows("review-work-primary"));
    now.click("reopen-work-primary");
    now.settle(0);
    assert!(!now.shows("reopen-work-primary"));
    now.click("review-work-primary");
    now.settle(0);
    let mode = |s: &WorkbenchState, _: &gpui::App| s.window_mode;
    assert_eq!(
        now.state.read_with(now.cx, mode),
        WorkbenchWindowMode::Editor
    );
    now.state.update(now.cx, |s, cx| {
        let file = ResourceRef {
            root_id: s.active_project.as_ref().unwrap().roots[0].id.clone(),
            relative_path: "src/login.rs".into(),
        };
        s.open_file_tab(file, cx);
    });
    now.settle(0);
    now.click("editor-original-request");
    now.settle(0);
    assert!(now.shows("original-request"));
    now.click("original-request-close");
    now.settle(0);
    assert!(!now.shows("original-request"));

    now.state.update(now.cx, |s, cx| {
        s.set_done(&chat, true, cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    now.settle(0);
    now.click("continue-work-primary");
    now.settle(0);
    assert!(now.shows("carried-summary"), "it goes on in Surface");
}

#[gpui::test]
fn unsent_text_on_now_keeps_its_project_and_agent(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    let runtime = now.state.read_with(now.cx, |s, _| s.runtime.clone());
    let folders = [temp_dir("chosen"), temp_dir("other")];
    let file = "mentioned.rs";
    for dir in &folders {
        std::fs::write(dir.join(file), "").unwrap();
    }
    let create = |dir: &PathBuf| runtime.create_project(dir).unwrap().project.unwrap().id;
    let chosen = create(&folders[0]);
    let shared = runtime.add_project_root(&chosen, &folders[1]).unwrap();
    let shared = format!("{}:{file}", shared.roots[1].name);
    let other = create(&folders[1]);
    now.state.update(now.cx, |s, cx| {
        s.reload_bootstrap();
        assert_eq!(s.active_project.as_ref().unwrap().id, other);
        s.choose_new_thread_project(Some(&chosen), cx);
        s.select_harness_for_chat(NEW_THREAD_KEY, "antigravity".into(), cx);
        s.set_composer_draft(NEW_THREAD_KEY, "an idea".into(), cx);
    });
    let others_open = std::thread::spawn(|| {
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_millis(300) {
            focus_project("another");
        }
    });
    now.cx.simulate_input(&format!(" @{shared}"));
    now.settle(0);
    now.cx.simulate_keystrokes("tab");
    now.settle(0);
    others_open.join().unwrap();
    now.state.update(now.cx, |s, cx| {
        let mentioned = format!("an idea @{shared} ");
        assert_eq!(s.composer_drafts[NEW_THREAD_KEY], mentioned);
        s.set_composer_draft(NEW_THREAD_KEY, "an idea".into(), cx);
    });
    now.settle(1_500);
    let reopen = || WorkbenchState::new(runtime.clone());
    let project = |s: &WorkbenchState| s.new_thread_project().map(|project| project.id.clone());
    let agent = |s: &WorkbenchState| s.selection_for_chat(NEW_THREAD_KEY).harness_id;
    let reopened = reopen();
    assert_eq!(project(&reopened).as_ref(), Some(&chosen));
    assert_eq!(agent(&reopened).as_deref(), Some("antigravity"));
    assert_eq!(reopened.new_thread_target_gone(), None);

    let removed = runtime.database().clean_up(&chosen, CleanupScope::Project);
    assert!(removed.unwrap().refusal.is_none());
    now.state.update(now.cx, |s, cx| {
        *s = WorkbenchState::new(runtime.clone());
        cx.notify();
    });
    install_every_agent(&mut now);
    now.settle(0);
    assert!(now.shows("composer-notice"));
    let unsent = || UnsentPrompt {
        prompt: "an idea".into(),
        plan_mode: false,
        images: Vec::new(),
        snapshot: PendingSendSnapshot {
            raw_draft: "an idea".into(),
            attachments: Vec::new(),
            chips: Vec::new(),
        },
    };
    now.state.update(now.cx, |s, cx| {
        assert!(s.start_thread(unsent(), false, cx).is_err());
        assert_eq!(s.composer_drafts[NEW_THREAD_KEY], "an idea");
        s.choose_new_thread_project(Some(&other), cx);
        s.harnesses.retain(|agent| agent.id != "antigravity");
    });
    now.settle(0);
    assert!(now.shows("composer-notice"), "the agent is gone too");
    now.state.update(now.cx, |s, cx| {
        assert!(s.start_thread(unsent(), false, cx).is_err());
        s.select_harness_for_chat(NEW_THREAD_KEY, "codex".into(), cx);
    });
    now.settle(0);
    assert!(!now.shows("composer-notice"));
}

#[gpui::test]
fn a_reply_to_a_finished_thread_keeps_its_access_mode(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo) = (temp_dir("profile"), temp_dir("reply"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [chat, _shown] = [(); 2].map(|()| rt.create_chat(&project).unwrap());
    let [session, _] = seed_turn(&rt, &project, &chat, "completed", 1);
    rt.settings()
        .set_chat_access(&session, SessionAccessMode::ReadOnly, 1)
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            if harness.id == "antigravity" {
                harness.install_state = "available".into();
                harness.binding_id = Some("antigravity-acp".into());
            }
        }
        s.reply_to_thread(&project, &chat, "Go on".into(), cx);
    });
    cx.run_until_parked();
    state.update(cx, |s, _| {
        let selection = &s.chat_selections[&chat];
        assert_eq!(selection.harness_id.as_deref(), Some("antigravity"));
        assert_eq!(selection.access_mode, Some(SessionAccessMode::ReadOnly));
    });
    state.update(cx, |s, cx| {
        let mut rows = s.projects[0].rail_chats.iter_mut();
        rows.find(|row| row.id == chat).unwrap().title = "Fix the login".into();
        let failed = BackendEvent::SendFailed {
            chat_id: chat.clone(),
            prompt: "Go on".into(),
            error: "offline".into(),
        };
        s.handle_backend_event(failed, cx);
        assert_eq!(s.toasts.last().unwrap().message, "Fix the login: offline");
    });
    for dir in [profile, repo] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn an_answer_is_held_for_undo_and_sent_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo) = (temp_dir("profile"), temp_dir("held"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [approval, question] = [(); 2].map(|()| rt.create_chat(&project).unwrap());
    seed_request(&rt, &project, &approval, PERMISSION, 10);
    seed_request(&rt, &project, &question, QUESTION, 20);

    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
    });
    cx.run_until_parked();
    let waiting = |s: &WorkbenchState| s.open_requests.waiting().count();
    let list = state.update(cx, |s, _| s.open_requests.list().clone());
    let id = list[0].request_id.as_str();
    let hold = |s: &mut WorkbenchState, cx: &mut gpui::Context<WorkbenchState>| {
        s.hold_answer(
            &list[0],
            PermissionDecision::DENY,
            Some("Use pnpm".into()),
            cx,
        )
    };

    state.update(cx, |s, cx| {
        assert_eq!(waiting(s), 2);
        assert!(hold(s, cx));
        assert!(!hold(s, cx), "one answer for one request");
        assert!(s.open_requests.is_answering(id));
        assert_eq!(waiting(s), 1);
        let undone = s.undo_answer(id, cx).expect("still held");
        assert_eq!(undone.typed_text(), Some("Use pnpm"));
        assert_eq!(waiting(s), 2);
    });
    cx.executor().advance_clock(ANSWER_HOLD);
    cx.run_until_parked();
    state.update(cx, |s, cx| {
        assert!(s.toasts.is_empty(), "an undone answer is never sent");
        assert!(hold(s, cx));
    });
    cx.executor().advance_clock(ANSWER_HOLD);
    cx.run_until_parked();
    state.update(cx, |s, cx| {
        assert_eq!(
            waiting(s),
            2,
            "an answer that fails leaves the request open"
        );
        assert_eq!(s.restored_drafts[&approval], "Use pnpm");
        assert!(hold(s, cx));
        s.send_held_answers_before_quit();
        assert!(s.open_requests.held().is_empty());
        for _ in 0..2 {
            let reopened = WorkbenchState::new(s.runtime.clone());
            assert_eq!(
                reopened.composer_drafts, s.restored_drafts,
                "a start that ends in a crash keeps the text"
            );
        }
        assert_eq!(s.restored_drafts[&approval], "Use pnpm\n\nUse pnpm");
        assert!(s.undo_answer(id, cx).is_none());
        assert!(hold(s, cx));
        s.runtime
            .database()
            .write_connection()
            .unwrap()
            .execute(
                "UPDATE server_requests SET state='cancelled',resolved_at=99 WHERE id=?1",
                [id],
            )
            .unwrap();
        s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
    });
    cx.run_until_parked();
    state.update(cx, |s, _| {
        assert_eq!(waiting(s), 1);
        assert!(s.open_requests.held().is_empty(), "withdrawn");
    });
    for dir in [profile, repo] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn instructions_for_a_chat_outside_the_sidebar_keep_its_own_agent(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo) = (temp_dir("profile"), temp_dir("outside"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [chat, never_started] = [(); 2].map(|()| rt.create_chat(&project).unwrap());
    seed_turn(&rt, &project, &chat, "running", 1);
    rt.database()
        .write_connection()
        .unwrap()
        .execute("DELETE FROM chat_tabs", [])
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.harnesses = s.runtime.harness_definitions();
        s.selected_harness_id = Some("codex".into());
        for chat in [&chat, &never_started] {
            s.composer_plan_modes.insert(chat.clone(), true);
            s.reply_to_thread(&project, chat, "Use pnpm".into(), cx);
        }
    });
    cx.run_until_parked();
    state.update(cx, |s, _| {
        let queued = s.queued_prompts_for(&chat);
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].harness_id.as_deref(), Some("antigravity"));
        assert!(queued[0].plan_mode);
        assert!(s.queued_prompts_for(&never_started).is_empty());
        assert_eq!(s.restored_drafts[&never_started], "Use pnpm");
    });
    for dir in [profile, repo] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn a_thread_that_is_not_loaded_reports_all_its_chats(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (profile, repo) = (temp_dir("profile"), temp_dir("thread"));
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [root, archived, fork, subagent, unrelated] =
        [(); 5].map(|()| rt.create_chat(&project).unwrap());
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
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Surface;
        s.ensure_thread_list(cx);
    });
    cx.run_until_parked();
    state.update(cx, |s, _| {
        let rows = s.thread_list().rows();
        let row = rows.iter().find(|row| row.thread.thread_id == root);
        let row = row.expect("listed");
        assert_eq!(s.listed_thread_status(row), s.thread_status(&root));
        assert_eq!(row.chat_ids, s.thread_summary(&root).unwrap().chat_ids);
        assert_eq!(rows.len(), 1, "forks and untouched drafts have no row");
    });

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
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(result(cx).as_deref(), Some("Third"));

    let changed = |chat: &str| BackendEvent::ProjectionChanged {
        project_id: project.clone(),
        chat_id: chat.to_owned(),
    };
    let finish = |[_, turn]: &[String; 2], ordinal: i64, started_at: i64| {
        rt.database()
            .write_connection()
            .unwrap()
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
                   client_intent_id,state,delivery_state,revision,created_at,updated_at,
                   terminal_at)
                 SELECT ?1,project_id,chat_id,session_id,1,?2,?1,'completed','correlated',1,
                   ?3,?4,?4 FROM turns WHERE id=?5",
                (
                    Uuid::new_v4().to_string(),
                    ordinal,
                    started_at,
                    started_at.max(now_millis() + 1),
                    turn,
                ),
            )
            .unwrap();
    };
    for (chat, ids, ordinal, started_at, stays_done) in [
        (&root, &root_ids, 2, 70, true),
        (&fork, &fork_ids, 2, 70, false),
        (&root, &root_ids, 3, i64::MAX, false),
    ] {
        state.update(cx, |s, cx| s.set_done(&root, true, cx));
        finish(ids, ordinal, started_at);
        cx.executor().advance_clock(Duration::from_secs(1));
        state.update(cx, |s, cx| {
            s.handle_backend_event(changed(chat), cx);
            s.ensure_thread_list(cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        state.update(cx, |s, _| {
            assert_eq!(s.done_chat_ids.contains(&root), stays_done);
            assert_eq!(s.runtime.done_chat_ids().contains(&root), stays_done);
        });
    }
    for dir in [profile, repo] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

struct NotchBench<'a> {
    rt: BackendRuntime,
    project: String,
    chats: [String; 3],
    state: Entity<WorkbenchState>,
    vcx: &'a mut VisualTestContext,
    dirs: [PathBuf; 2],
}

impl Drop for NotchBench<'_> {
    fn drop(&mut self) {
        self.rt.shutdown_background_workers();
        for dir in &self.dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl NotchBench<'_> {
    fn play(&mut self, time: Duration) {
        const FRAME: Duration = Duration::from_millis(50);
        for _ in 0..time.as_millis().div_ceil(FRAME.as_millis()) {
            self.vcx.executor().advance_clock(FRAME);
            self.vcx.run_until_parked();
            self.vcx.update(|w, cx| w.draw(cx).clear(cx));
        }
    }

    fn ask(&mut self, chat: usize, payload: &str) -> [String; 2] {
        let at = 10 + chat as i64;
        let ids = seed_request(&self.rt, &self.project, &self.chats[chat], payload, at);
        self.requests_changed();
        ids
    }

    fn requests_changed(&mut self) {
        self.state.update(self.vcx, |s, cx| {
            for chat in &self.chats {
                let changed = BackendEvent::ProjectionChanged {
                    project_id: self.project.clone(),
                    chat_id: chat.clone(),
                };
                s.handle_backend_event(changed, cx);
            }
            s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
        });
        self.vcx.run_until_parked();
        self.vcx.update(|w, cx| w.draw(cx).clear(cx));
    }

    fn size(&mut self) -> (i32, i32) {
        let bounds = self.vcx.debug_bounds("notch").expect("notch");
        let round = |length| f32::from(length).round() as i32;
        (round(bounds.size.width), round(bounds.size.height))
    }

    fn set_prefs(&mut self, change: impl FnOnce(&mut SurfacePreferences)) {
        self.state.update(self.vcx, |s, cx| {
            let mut prefs = s.surface_prefs;
            change(&mut prefs);
            s.set_surface_prefs(prefs, cx);
        });
        self.play(SETTLED);
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.vcx.debug_bounds(selector).expect(selector);
        self.vcx
            .simulate_click(bounds.center(), Modifiers::default());
    }

    fn open_menu_of(&mut self, chat: &str) {
        let row: &'static str = format!("thread-row-{chat}").leak();
        let at = self.vcx.debug_bounds(row).expect(row).center();
        self.vcx.simulate_mouse_move(at, None, Modifiers::default());
        self.play(SETTLED);
        self.click(format!("thread-more-{chat}").leak());
        self.play(SETTLED);
    }

    fn press(&mut self, chord: &str) {
        self.vcx.simulate_keystrokes(chord);
    }

    fn end_first_request(&mut self) {
        self.rt
            .database()
            .write_connection()
            .unwrap()
            .execute(
                "UPDATE server_requests SET state='cancelled',resolved_at=99
                 WHERE id=(SELECT id FROM server_requests WHERE state='received'
                           ORDER BY created_at LIMIT 1)",
                [],
            )
            .unwrap();
        self.state.update(self.vcx, |s, cx| {
            s.handle_backend_event(BackendEvent::OpenRequestsChanged, cx);
        });
        self.vcx.run_until_parked();
    }

    fn draft(&mut self, chat: usize) -> String {
        let chat = &self.chats[chat];
        self.state
            .read_with(self.vcx, |s, _| s.restored_drafts[chat].clone())
    }

    fn peeked(&mut self) -> Option<usize> {
        let peeked = self.state.read_with(self.vcx, |s, _| {
            s.open_requests.peeked_chats().first().cloned()
        });
        self.chats
            .iter()
            .position(|chat| Some(chat) == peeked.as_ref())
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.vcx.debug_bounds(selector).is_some()
    }

    fn search(&mut self, keys: &str) {
        self.press(label("cmd-k", "ctrl-k"));
        self.play(SETTLED);
        self.press(keys);
        self.play(SETTLED);
    }

    fn active_chat(&mut self) -> Option<String> {
        self.state
            .read_with(self.vcx, |s, _| s.active_chat_id.clone())
    }

    fn held(&mut self) -> usize {
        self.state
            .read_with(self.vcx, |s, _| s.open_requests.held().len())
    }
}

fn open_notch<'a>(cx: &'a mut TestAppContext, page: SurfacePage) -> NotchBench<'a> {
    open_seeded(cx, page, |_, _, _| {})
}

fn open_named(cx: &mut TestAppContext, page: SurfacePage) -> NotchBench<'_> {
    open_seeded(cx, page, |rt, project, chats| {
        for (chat, title) in chats.iter().zip(["Blue whale", "Red panda", "Red fox"]) {
            rt.rename_chat(project, chat, title).unwrap();
        }
    })
}

fn open_seeded<'a>(
    cx: &'a mut TestAppContext,
    page: SurfacePage,
    seed: impl FnOnce(&BackendRuntime, &str, &[String; 3]),
) -> NotchBench<'a> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let dirs = [temp_dir("profile"), temp_dir("notch")];
    let rt = BackendRuntime::open_in(dirs[0].clone()).expect("open runtime");
    let project = rt.create_project(&dirs[1]).unwrap().project.unwrap().id;
    let chats = [(); 3].map(|()| rt.create_chat(&project).unwrap());
    seed(&rt, &project, &chats);
    let state_rt = rt.clone();
    let state = cx.new(|cx| {
        let mut s = WorkbenchState::new(state_rt);
        s.open_surface_page(page, cx);
        s
    });
    let view_state = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(view_state, w, cx));
    vcx.simulate_resize(size(px(1440.0), px(900.0)));
    let mut bench = NotchBench {
        rt,
        project,
        chats,
        state,
        vcx,
        dirs,
    };
    bench.play(Duration::from_millis(100));
    bench
}

const SETTLED: Duration = Duration::from_secs(2);

#[gpui::test]
fn a_new_request_opens_the_notch_without_taking_focus(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    assert_eq!(bench.size(), (280, 28));
    let focus = bench.vcx.update(|w, cx| w.focused(cx));

    bench.ask(0, PERMISSION);
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), focus);
    bench.click("notch-answer-1");
    let focus = bench.vcx.update(|w, cx| w.focused(cx));
    bench.press("1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 0, "too early, and keys belong to the page");
    assert_eq!(bench.size(), (632, 106), "the command is shown too");
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), focus);

    bench.click("notch-answer-1");
    bench.click("notch-answer-0");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 1);
    assert_eq!(bench.size(), (430, 50));
    bench.click("notch-undo");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 0);
    assert!(bench.vcx.debug_bounds("notch-choice-1").is_some());
    bench.press("escape");
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28));
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), focus);
    assert!(bench.vcx.debug_bounds("notch-count").is_some());
}

#[gpui::test]
fn the_inbox_answers_by_number_one_request_at_a_time(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Now);
    bench.ask(0, PERMISSION);
    bench.ask(1, QUESTION);
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28), "Now shows its own cards");

    bench.press(label("cmd-i", "ctrl-i"));
    bench.play(SETTLED);
    bench.press("2 2");
    bench.play(Duration::from_millis(350));
    assert_eq!(bench.held(), 1, "the next request ignores a repeated key");
    bench.play(SETTLED);
    bench.press("1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 1, "the first was sent");
    assert_eq!(bench.size(), (430, 50));
    bench.play(Duration::from_secs(6));
    assert_eq!(bench.held(), 0);
    assert_eq!(bench.size(), (280, 28));
}

const TYPED: [(&str, usize); 7] = [
    ("d 2", 0),
    ("shift-b 2", 0),
    ("d 2 2 2", 0),
    ("2 0 2 4", 0),
    ("2 m o r e", 0),
    ("2 space m", 0),
    ("2", 1),
];

#[gpui::test]
fn only_a_number_on_its_own_answers_on_now(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[PERMISSION]);
    for (typed, answers) in TYPED {
        now.settle(400);
        for key in typed.split(' ') {
            now.press(key);
            now.settle(150);
        }
        now.settle(400);
        assert_eq!(now.held().len(), answers, "{typed}");
    }
}

#[gpui::test]
fn only_a_number_on_its_own_answers_in_the_notch_and_peek(cx: &mut TestAppContext) {
    for open in [label("cmd-i", "ctrl-i"), "home space"] {
        let mut bench = open_notch(cx, SurfacePage::Threads);
        bench.ask(0, PERMISSION);
        for (typed, answers) in TYPED {
            bench.play(SETTLED);
            bench.press("escape");
            bench.press(open);
            bench.play(SETTLED);
            for key in typed.split(' ') {
                bench.press(key);
                bench.play(Duration::from_millis(150));
            }
            bench.play(Duration::from_millis(400));
            assert_eq!(bench.held(), answers, "{typed} after {open}");
            let refused = bench.state.read_with(bench.vcx, |s, _| s.toasts.len());
            assert_eq!(refused, 0, "{typed} after {open} was sent");
        }
    }
}

const SELECTED_THEN_CONFIRMED: [(&str, bool, usize); 6] = [
    ("2", true, 0),
    ("m", false, 0),
    ("2", true, 0),
    ("shift-m", false, 0),
    ("2", true, 0),
    ("enter", false, 1),
];

#[gpui::test]
fn a_number_only_selects_a_lasting_answer_on_now(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[LASTING]);
    for (typed, selected, answers) in SELECTED_THEN_CONFIRMED {
        now.settle(400);
        now.press(typed);
        now.settle(400);
        assert_eq!(now.shows("confirm-with-enter"), selected, "{typed}");
        assert_eq!(now.held().len(), answers, "{typed}");
    }
    assert_eq!(now.held()[0].1, PermissionDecision::ALLOW_ALWAYS);
}

#[gpui::test]
fn typing_or_a_search_takes_a_selected_answer_back_on_now(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[LASTING]);
    now.settle(400);
    now.press("2");
    now.settle(400);
    now.click("now-reply");
    now.press("a");
    now.settle(400);
    assert!(!now.shows("confirm-with-enter"));

    now.click("surface-page-now");
    now.settle(400);
    now.press("2");
    now.settle(400);
    assert!(now.shows("confirm-with-enter"));
    now.press(label("cmd-k", "ctrl-k"));
    now.settle(400);
    assert!(!now.shows("confirm-with-enter"), "a search covers Now");
}

#[gpui::test]
fn a_search_takes_a_selected_answer_back_in_peek(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, LASTING);
    bench.play(SETTLED);
    bench.press("home space");
    bench.play(SETTLED);
    bench.press("2");
    bench.play(SETTLED);
    assert!(bench.shows("confirm-with-enter"));
    bench.press(label("cmd-k", "ctrl-k"));
    bench.play(SETTLED);
    assert!(!bench.shows("confirm-with-enter"), "a search covers Peek");
}

#[gpui::test]
fn a_number_only_selects_a_lasting_answer_in_the_notch_and_peek(cx: &mut TestAppContext) {
    for open in [label("cmd-i", "ctrl-i"), "home space"] {
        let mut bench = open_notch(cx, SurfacePage::Threads);
        bench.ask(0, LASTING);
        bench.play(SETTLED);
        bench.press(open);
        for (typed, selected, answers) in SELECTED_THEN_CONFIRMED {
            bench.play(SETTLED);
            bench.press(typed);
            bench.play(Duration::from_millis(400));
            let shown = bench.shows("confirm-with-enter");
            assert_eq!(
                (shown, bench.held()),
                (selected, answers),
                "{typed} after {open}"
            );
        }
    }
}

#[gpui::test]
fn a_command_that_does_not_fit_is_only_allowed_after_showing_all(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let long = format!("npm test {}", "--verbose ".repeat(12));
    for (chat, command) in ["npm test\\nrm -rf dist", &long].into_iter().enumerate() {
        bench.ask(chat, &PERMISSION.replace("npm test", command));
        bench.play(SETTLED);
        assert!(bench.vcx.debug_bounds("notch-answer-0").is_none());
        assert!(bench.vcx.debug_bounds("notch-answer-1").is_some());
        bench.click("notch-details");
        bench.play(SETTLED);
        assert!(bench.vcx.debug_bounds("notch-choice-0").is_some());
        bench.press("escape");
        bench.play(SETTLED);
    }
    let noted = "npm test\\n(cwd: .)\\n(runs without a sandbox)";
    bench.ask(2, &PERMISSION.replace("npm test", noted));
    bench.play(SETTLED);
    assert!(bench.vcx.debug_bounds("notch-answer-0").is_some());
}

#[gpui::test]
fn the_opened_notch_allows_a_long_command_only_after_showing_its_end(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let long = "npm test\\n".repeat(60);
    bench.ask(0, &PERMISSION.replace("npm test", &long));
    bench.press(label("cmd-i", "ctrl-i"));
    bench.play(SETTLED);
    bench.press("1 1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 0, "1 shows the whole command");
    bench.press("1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 1);
}

#[gpui::test]
fn the_inbox_stays_closed_behind_a_dialog(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    for overlay in [ActiveOverlay::ChatSearch, ActiveOverlay::ConfirmQuit] {
        bench.state.update(bench.vcx, |s, cx| {
            s.confirm_quit_running = 1;
            s.overlay = Some(overlay);
            cx.notify();
        });
        bench.play(SETTLED);
        bench.press(label("cmd-i", "ctrl-i"));
        bench.play(SETTLED);
        bench.press("1");
        bench.play(SETTLED);
        assert_eq!(bench.held(), 0);
        assert!(bench.vcx.debug_bounds("notch-choice-0").is_none());
    }
}

#[gpui::test]
fn a_request_that_ends_while_replying_never_answers_the_next(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.ask(1, PERMISSION);
    bench.press(label("cmd-i", "ctrl-i"));
    bench.play(SETTLED);
    bench.click("notch-reply");
    bench.press("u s e");
    bench.end_first_request();
    bench.play(SETTLED);
    bench.press("1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 0);
    assert_eq!(bench.draft(0), "use");
}

#[gpui::test]
fn a_request_that_ends_leaves_the_keyboard_in_the_chat(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.ask(1, PERMISSION);
    bench.press(label("cmd-i", "ctrl-i"));
    bench.press(label("cmd-2", "ctrl-2"));
    bench.play(SETTLED);
    let focus = bench.vcx.update(|w, cx| w.focused(cx));
    bench.end_first_request();
    bench.play(SETTLED);
    bench.press("1");
    bench.play(SETTLED);
    assert_eq!(bench.held(), 0);
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), focus);
}

#[gpui::test]
fn a_request_beside_the_code_takes_the_keyboard_only_from_its_chat(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    std::fs::write(bench.dirs[1].join("notes.txt"), "text").unwrap();
    for (chat, is_writing) in [(0, false), (1, true)] {
        bench.state.update(bench.vcx, |s, cx| {
            s.open_chat_in_agent(&bench.project, bench.chats[chat].clone(), cx);
            let file = ResourceRef {
                root_id: s.active_project.as_ref().unwrap().roots[0].id.clone(),
                relative_path: "notes.txt".into(),
            };
            s.open_file_in_editor(file, cx);
            s.set_editor_chat_mode(EditorChatPopoverMode::Pill, cx);
        });
        bench.play(SETTLED);
        bench.press(label("cmd-alt-b", "ctrl-alt-b"));
        bench.play(SETTLED);
        if !is_writing {
            bench.click("explorer-entry-notes.txt");
        }
        let focus = bench.vcx.update(|w, cx| w.focused(cx));
        bench.ask(chat, PERMISSION);
        bench.play(SETTLED);
        let has_moved = bench.vcx.update(|w, cx| w.focused(cx)) != focus;
        assert_eq!(has_moved, is_writing);
        let counted = bench.vcx.debug_bounds("notch-count").is_some();
        assert_eq!(counted, is_writing, "only the other chat waits unseen");
    }
    bench.state.update(bench.vcx, |s, cx| {
        s.set_editor_chat_mode(EditorChatPopoverMode::Floating, cx);
    });
    bench.play(SETTLED);
    let mut bounds = |part| bench.vcx.debug_bounds(part).unwrap();
    assert!(bounds("perm-actions").bottom() <= bounds("composer-editor").top());
}

#[gpui::test]
fn a_reply_put_aside_returns_to_the_chat_when_its_request_ends(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.press(label("cmd-i", "ctrl-i"));
    bench.play(SETTLED);
    bench.click("notch-reply");
    bench.press("u s e escape");
    bench.play(SETTLED);
    bench.end_first_request();
    assert_eq!(bench.draft(0), "use");
    let toast = bench.state.read_with(bench.vcx, |s, _| s.toasts[0].clone());
    assert!(!toast.is_error, "nobody tried to send it");
}

#[gpui::test]
fn search_jumps_to_a_thread_and_back_keeps_unsent_text(cx: &mut TestAppContext) {
    let mut bench = open_named(cx, SurfacePage::Threads);
    let back = label("cmd-[", "alt-left");
    let level = |bench: &mut NotchBench| bench.state.read_with(bench.vcx, |s, _| s.window_mode);
    bench.search("r e d");
    assert_eq!(bench.size().0, 632);
    assert!(bench.vcx.debug_bounds("notch-found-1").is_some());
    assert!(bench.vcx.debug_bounds("notch-found-2").is_none());
    bench.press("space p down up enter");
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28));
    assert_eq!(level(&mut bench), WorkbenchWindowMode::Agent);
    let [whale, panda, fox] = bench.chats.clone();
    assert_eq!(bench.active_chat().as_ref(), Some(&panda));

    bench.press("h i");
    bench.search("w h a l e enter");
    assert_eq!(bench.active_chat().as_ref(), Some(&whale));
    bench.press(back);
    bench.play(SETTLED);
    assert_eq!(bench.active_chat().as_ref(), Some(&panda));
    let draft = |s: &WorkbenchState, _: &_| s.composer_drafts[&panda].clone();
    assert_eq!(bench.state.read_with(bench.vcx, draft), "hi");

    bench.state.update(bench.vcx, |s, cx| {
        s.open_chat_to_side(whale.clone(), cx);
    });
    bench.search("f o x enter");
    assert_eq!(bench.active_chat(), Some(fox));
    bench.press(back);
    bench.play(SETTLED);
    let split = bench
        .state
        .read_with(bench.vcx, |s, _| s.split_chats.clone())
        .expect("two chats");
    let both = [split.primary_chat_id, split.secondary_chat_id];
    assert_eq!(both, [panda, whale], "both chats are back");
    bench.press(back);
    bench.play(SETTLED);
    assert_eq!(level(&mut bench), WorkbenchWindowMode::Surface);
}

#[gpui::test]
fn an_answer_can_still_be_undone_after_a_search(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.play(SETTLED);
    bench.click("notch-answer-1");
    bench.play(Duration::from_millis(300));
    bench.press(label("cmd-k", "ctrl-k"));
    bench.play(Duration::from_millis(500));
    bench.press("escape");
    bench.play(Duration::from_millis(500));
    bench.click("notch-undo");
    assert_eq!(bench.held(), 0);
    bench.play(SETTLED);
    assert!(bench.vcx.debug_bounds("notch-choice-1").is_some());
}

#[gpui::test]
fn a_request_during_a_search_shows_no_answers(cx: &mut TestAppContext) {
    let mut bench = open_named(cx, SurfacePage::Threads);
    let focus = bench.vcx.update(|w, cx| w.focused(cx));

    bench.search("z z z");
    assert!(bench.vcx.debug_bounds("notch-found-0").is_none());
    bench.ask(1, QUESTION);
    bench.play(SETTLED);
    assert!(bench.vcx.debug_bounds("notch-answer-0").is_none());
    let outside = gpui::point(px(700.0), px(800.0));
    bench.vcx.simulate_click(outside, Modifiers::default());
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28));
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), focus);
}

impl NotchBench<'_> {
    fn reopened(&mut self) -> WorkbenchState {
        WorkbenchState::new(self.rt.clone())
    }

    fn reopened_during_send(&mut self, chat: &str) -> WorkbenchState {
        let is_saved = || {
            let rows = self.rt.settings().unsent_work().unwrap();
            let mut rows = rows.iter();
            rows.any(|row| row.chat_id == chat && row.part == "sending")
        };
        let started = std::time::Instant::now();
        while !is_saved() {
            assert!(started.elapsed() < Duration::from_secs(60), "not saved");
            std::thread::sleep(Duration::from_millis(20));
        }
        self.reopened()
    }

    fn type_in(&mut self, chat: usize, text: &str) {
        let (project, chat) = (self.project.clone(), self.chats[chat].clone());
        self.state.update(self.vcx, |s, cx| {
            s.open_chat_in_agent(&project, chat, cx);
            install_codex(s);
        });
        self.play(SETTLED);
        self.vcx.simulate_input(text);
        self.play(SETTLED);
    }

    fn send(&mut self, chat: usize, text: &str) {
        let chat = self.chats[chat].clone();
        self.state.update(self.vcx, |s, cx| {
            let draft = PendingSendSnapshot {
                raw_draft: text.to_owned(),
                attachments: Vec::new(),
                chips: Vec::new(),
            };
            s.dispatch_prompt_with_snapshot(
                Some(chat),
                text.to_owned(),
                false,
                Vec::new(),
                Some(draft),
                cx,
            )
            .expect("the send starts");
        });
    }
}

fn install_codex(state: &mut WorkbenchState) {
    state.harnesses = state.runtime.harness_definitions();
    state.selected_harness_id = Some("codex".into());
    for harness in &mut state.harnesses {
        harness.install_state = "available".into();
    }
}

#[gpui::test]
fn unsent_work_is_back_after_a_crash_and_nothing_is_sent(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let image = (ImageMediaType::Png, vec![137, 80, 78, 71]);
    let [chat, other, _] = bench.chats.clone();
    bench.type_in(0, "half a thought");
    let citation = ComposerCitationMeta {
        source: CitationSource::Artifact,
        quote: "the quote".into(),
        comment: Some("why?".into()),
        source_label: None,
        message_id: None,
        artifact_id: Some("plan".into()),
        occurrence: 2,
        anchor_pos: None,
        anchor_scroll_y: None,
    };
    bench.state.update(bench.vcx, |s, cx| {
        let attachment = ComposerAttachment {
            id: s.next_attachment_id(),
            label: "shot.png".into(),
            kind: "image".into(),
            content: String::new(),
            byte_len: 4,
            image_media_type: Some(image.0),
            image_bytes: Some(image.1.clone()),
            image_preview: None,
        };
        assert!(s.push_attachment(&other, attachment, cx));
        s.upsert_citation_chip(&other, citation.clone(), cx);
        s.select_access_mode_for_chat(&chat, Some(SessionAccessMode::Ask), cx);
        for (text, plan) in [("frist", true), ("second", false)] {
            let images = vec![image.clone(); 2];
            assert!(s.queue_prompt_with_plan_and_images(&chat, text.into(), plan, images, cx));
        }
    });
    bench.play(SETTLED);
    bench.state.update(bench.vcx, |s, cx| {
        let edited = s.queued_prompts_for(&chat)[0].id;
        s.edit_queued_prompt(&chat, edited, cx);
        s.restored_drafts.clear();
        s.clear_composer_extras(&chat, cx);
        let images = vec![image.clone(); 2];
        assert!(s.queue_prompt_with_plan_and_images(&chat, "first".into(), true, images, cx));
        s.select_access_mode_for_chat(&chat, Some(SessionAccessMode::Auto), cx);
    });
    bench.play(SETTLED);

    let reopened = bench.reopened();
    assert_eq!(reopened.composer_drafts[&chat], "half a thought");
    let [attachment] = reopened.attachments_for(&other) else {
        panic!("one attachment");
    };
    assert_eq!(attachment.label, "shot.png");
    assert_eq!(attachment.image_bytes.as_ref(), Some(&image.1));
    assert!(attachment.image_preview.is_some());
    let [chip] = reopened.context_chips_for(&other) else {
        panic!("one chip");
    };
    assert_eq!(chip.citation.as_ref(), Some(&citation));
    let queued = reopened.queued_prompts_for(&chat);
    let texts: Vec<_> = queued.iter().map(|q| q.text.as_str()).collect();
    assert_eq!(texts, ["first", "second"]);
    let images = vec![image.clone(); 2];
    assert!(queued.iter().all(|q| q.held && q.images == images));
    let access: Vec<_> = queued
        .iter()
        .map(|q| (q.plan_mode, q.access_mode))
        .collect();
    assert_eq!(
        access,
        [
            (true, SessionAccessMode::Plan),
            (false, SessionAccessMode::Ask)
        ],
        "a returned message keeps the access it was written with"
    );

    let project = bench.project.clone();
    let state = bench.vcx.update(|_, cx| cx.new(|_| reopened));
    state.update(bench.vcx, |s, cx| {
        install_codex(s);
        s.open_chat_in_agent(&project, chat.clone(), cx);
    });
    bench.vcx.run_until_parked();
    state.update(bench.vcx, |s, cx| {
        s.handle_backend_event(BackendEvent::Resync, cx);
        assert!(s.pending_sends.is_empty(), "nothing is sent by itself");
        let first = s.queued_prompts_for(&chat)[0].id;
        install_codex(s);
        assert!(s.send_queued_now(&chat, first, cx));
        assert_eq!(s.queued_prompts_for(&chat).len(), 1);
    });
}

fn change_settings_file(bench: &NotchBench, sql: &str) -> (BackendRuntime, PathBuf) {
    let dir = temp_dir("outside");
    let outside = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let settings = bench.dirs[0].join("settings.db");
    let attach = format!("ATTACH '{}' AS kept; {sql}", settings.display());
    let connection = outside.database().write_connection().unwrap();
    connection.execute_batch(&attach).unwrap();
    drop(connection);
    (outside, dir)
}

fn image_of(state: &mut WorkbenchState, megabytes: usize) -> ComposerAttachment {
    ComposerAttachment {
        id: state.next_attachment_id(),
        label: "shot.png".into(),
        kind: "image".into(),
        content: String::new(),
        byte_len: megabytes * 1024 * 1024,
        image_media_type: Some(ImageMediaType::Png),
        image_bytes: Some(vec![0; megabytes * 1024 * 1024]),
        image_preview: None,
    }
}

#[gpui::test]
fn a_thread_with_a_message_on_its_way_is_not_archived(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let side_thread = bench.rt.create_side_thread(&bench.project, &bench.chats[1]);
    bench.chats[0] = side_thread.unwrap();
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.type_in(0, "ship it");
    let (outside, dir) =
        change_settings_file(&bench, "BEGIN; UPDATE kept.unsent_work SET body=body;");
    bench.send(0, "ship it");
    let refused = bench.rt.archive_chat(&bench.project, &bench.chats[1]);
    assert!(refused.is_err(), "a side thread is still sending");
    let connection = outside.database().write_connection().unwrap();
    connection.execute_batch("ROLLBACK").unwrap();
    drop(connection);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn work_that_was_not_kept_is_told_once_and_kept_when_it_can_be(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let [chat, other, _] = bench.chats.clone();
    let big = bench.state.update(bench.vcx, |s, cx| {
        let big = image_of(s, 30);
        assert!(s.push_attachment(&chat, big.clone(), cx));
        big.id
    });
    bench.play(SETTLED);
    bench.state.update(bench.vcx, |s, cx| {
        let (late, small) = (image_of(s, 30), image_of(s, 1));
        assert!(s.push_attachment(&other, late, cx));
        assert!(s.push_attachment(&other, small, cx));
    });
    bench.play(SETTLED);
    let sizes = |bench: &mut NotchBench| {
        let reopened = bench.reopened();
        let sizes = [&chat, &other].map(|chat| {
            let attachments = reopened.attachments_for(chat).iter();
            attachments.map(|a| a.byte_len >> 20).collect::<Vec<_>>()
        });
        let toasts = bench.state.read_with(bench.vcx, |s, _| s.toasts.len());
        (sizes, toasts)
    };
    assert_eq!(sizes(&mut bench), ([vec![30], vec![1]], 1));

    bench
        .state
        .update(bench.vcx, |s, cx| s.remove_attachment(&chat, &big, cx));
    bench.play(SETTLED);
    let ([gone, kept], _) = sizes(&mut bench);
    assert_eq!((gone, kept.len()), (Vec::new(), 2), "there is room now");

    let (_, dir) = change_settings_file(&bench, "ALTER TABLE kept.unsent_work RENAME TO away;");
    bench.type_in(0, "half ");
    let toasts = bench.state.read_with(bench.vcx, |s, _| {
        s.toasts
            .iter()
            .filter(|t| t.message.contains("could not be saved"))
            .count()
    });
    assert_eq!(toasts, 1);
    let (_, dir2) = change_settings_file(&bench, "ALTER TABLE kept.away RENAME TO unsent_work;");
    bench.type_in(0, "a thought");
    assert_eq!(bench.reopened().composer_drafts[&chat], "half a thought");
    for dir in [dir, dir2] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn unsent_work_of_a_deleted_chat_is_forgotten(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let chat = bench.chats[0].clone();
    let rows = ["deleted", &chat, NEW_THREAD_KEY].map(|chat| UnsentWorkRow {
        chat_id: chat.to_owned(),
        part: "text".to_owned(),
        body: Some("typed".to_owned()),
    });
    bench.rt.settings().save_unsent_work(rows).unwrap();
    let mut reopened = bench.reopened();
    let mut chats: Vec<_> = reopened.composer_drafts.keys().cloned().collect();
    chats.sort();
    let mut expected = vec![NEW_THREAD_KEY.to_owned(), chat];
    expected.sort();
    assert_eq!(chats, expected);
    reopened.send_held_answers_before_quit();
    let rows = bench.rt.settings().unsent_work().unwrap();
    assert!(rows.iter().all(|row| row.chat_id != "deleted"));
    assert_eq!(rows.iter().filter(|row| row.part == "text").count(), 2);
}

#[gpui::test]
fn sent_text_never_comes_back(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let chat = bench.chats[0].clone();
    let typed = |bench: &mut NotchBench| bench.reopened().composer_drafts.get(&chat).cloned();
    bench.type_in(0, "ship it");
    assert_eq!(typed(&mut bench).as_deref(), Some("ship it"));
    bench.send(0, "ship it");
    assert_eq!(
        typed(&mut bench).as_deref(),
        Some("ship it"),
        "the agent does not have it yet"
    );
    bench.type_in(0, "and then");
    seed_turn(&bench.rt, &bench.project, &chat, "running", i64::MAX);
    assert_eq!(typed(&mut bench).as_deref(), Some("and then"));
}

#[gpui::test]
fn a_new_thread_that_was_not_created_yet_is_typed_text_again(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let project = bench.project.clone();
    bench.state.update(bench.vcx, |s, cx| {
        install_codex(s);
        s.choose_new_thread_project(Some(&project), cx);
        let unsent = UnsentPrompt {
            prompt: "a new idea".into(),
            plan_mode: false,
            images: Vec::new(),
            snapshot: PendingSendSnapshot {
                raw_draft: "a new idea".into(),
                attachments: Vec::new(),
                chips: Vec::new(),
            },
        };
        s.start_thread(unsent, false, cx)
            .expect("the thread starts");
        s.send_held_answers_before_quit();
        let reopened = WorkbenchState::new(s.runtime.clone());
        assert_eq!(reopened.composer_drafts[NEW_THREAD_KEY], "a new idea");
    });
    bench.play(SETTLED);
    let chat = bench.state.read_with(bench.vcx, |s, _| {
        s.pending_sends.keys().next().cloned().expect("a chat")
    });
    let reopened = bench.reopened_during_send(&chat);
    assert!(!reopened.composer_drafts.contains_key(NEW_THREAD_KEY));
    assert_eq!(reopened.composer_drafts[&chat], "a new idea");
}

#[gpui::test]
fn turning_notices_off_keeps_the_notch_closed_but_counted(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.set_prefs(|prefs| prefs.request_notices = false);
    bench.ask(0, PERMISSION);
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28));
    assert!(bench.vcx.debug_bounds("notch-count").is_some());

    bench.set_prefs(|prefs| prefs.request_notices = true);
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28), "an old request is not announced");
    bench.ask(1, QUESTION);
    bench.play(SETTLED);
    assert_eq!(bench.size().0, 632);
    bench.set_prefs(|prefs| prefs.request_notices = false);
    bench.play(SETTLED);
    assert_eq!(bench.size(), (280, 28));
}

#[gpui::test]
fn now_puts_requests_first_and_shows_results_only_when_wanted(cx: &mut TestAppContext) {
    let finished = now_millis() - 60_000;
    let mut bench = open_seeded(cx, SurfacePage::Now, |rt, project, [chat, ..]| {
        let ids = seed_turn(rt, project, chat, "completed", finished);
        seed_item(rt, chat, &ids, "completed", RESULT, finished);
        rt.settings().set_last_seen(finished - 600_000).unwrap();
        let read = ChatReadMark {
            chat_id: chat.clone(),
            read_through: finished + 1,
        };
        rt.settings().mark_chat_read(&read, &[]).unwrap();
    });
    bench.play(SETTLED);
    let card = bench.vcx.debug_bounds("now-card").unwrap().origin;
    for (chat, x, passes) in [(1, 9.0, false), (2, -9.0, true)] {
        let pointer = card + gpui::point(px(x), px(9.0));
        bench
            .vcx
            .simulate_mouse_move(pointer, None, Modifiers::default());
        bench.ask(chat, QUESTION);
        bench.play(SETTLED);
        assert_eq!(bench.shows("now-dismiss"), passes, "only an unused card");
        bench.end_first_request();
        bench.play(SETTLED);
    }
    let review = bench.vcx.debug_bounds("now-choice-1").unwrap().center();
    bench
        .vcx
        .simulate_mouse_move(review, None, Modifiers::default());
    bench.play(SETTLED);
    bench.click("now-choice-1");
    bench.play(SETTLED);
    assert!(!bench.shows("now-card"), "Review opens the thread");
    let away = gpui::point(px(1.0), px(1.0));
    bench
        .vcx
        .simulate_mouse_move(away, None, Modifiers::default());
    bench.press(label("cmd-1", "ctrl-1"));
    bench.play(SETTLED);
    bench.chats[1] = bench.rt.create_chat(&bench.project).unwrap();
    bench.ask(1, QUESTION);
    bench.play(SETTLED);
    assert!(bench.shows("now-dismiss"), "the card is no longer in use");
    bench.end_first_request();

    let chat = bench.chats[0].clone();
    bench
        .state
        .update(bench.vcx, |s, cx| s.set_done(&chat, true, cx));
    bench.play(SETTLED);
    let shown = |bench: &mut NotchBench| {
        ["now-results-all", "now-since-you-left"].map(|part| bench.vcx.debug_bounds(part).is_some())
    };
    assert_eq!(shown(&mut bench), [true, true]);
    bench.set_prefs(|prefs| prefs.recent_results = false);
    assert_eq!(shown(&mut bench), [false, true]);
    bench.set_prefs(|prefs| prefs.since_you_left = false);
    assert_eq!(shown(&mut bench), [false, false]);
}

#[gpui::test]
fn now_offers_finished_threads_the_sidebar_does_not_list(cx: &mut TestAppContext) {
    let finished = now_millis() - 60_000;
    let dir = temp_dir("older");
    let mut bench = open_seeded(cx, SurfacePage::Now, |rt, _, _| {
        for name in ["a", "b", "c"] {
            let folder = dir.join(name);
            std::fs::create_dir(&folder).unwrap();
            let project = rt.create_project(&folder).unwrap().project.unwrap().id;
            for at in 0..50 {
                let chat = rt.create_chat(&project).unwrap();
                let ids = seed_turn(rt, &project, &chat, "completed", finished + at);
                seed_item(rt, &chat, &ids, "completed", RESULT, finished + at);
            }
            rt.create_chat(&project).unwrap();
        }
    });
    bench.play(SETTLED);
    let in_sidebar: Vec<_> = bench.state.read_with(bench.vcx, |s, _| {
        let chats = s.projects.iter().flat_map(|project| &project.rail_chats);
        chats.map(|chat| chat.id.clone()).collect()
    });
    assert!((10..100).contains(&in_sidebar.len()));
    let (few, rest) = in_sidebar.split_at(5);
    for (done, part) in [(few, "now-results-all"), (rest, "now-card")] {
        bench.state.update(bench.vcx, |s, cx| {
            for chat in done {
                s.set_done(chat, true, cx);
            }
        });
        bench.play(SETTLED);
        assert!(bench.shows(part), "{part}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn all_finished_threads_can_be_marked_done_and_brought_back(cx: &mut TestAppContext) {
    let mut done_before = String::new();
    let mut bench = open_seeded(cx, SurfacePage::Threads, |rt, project, chats| {
        done_before = rt.create_chat(project).unwrap();
        rt.settings().set_chat_done(&done_before, true).unwrap();
        let waiting = rt.create_chat(project).unwrap();
        for (chat, state) in [
            (&chats[0], "completed"),
            (&chats[1], "failed"),
            (&chats[2], "running"),
            (&done_before, "completed"),
        ] {
            seed_turn(rt, project, chat, state, 1);
        }
        seed_request(rt, project, &waiting, PERMISSION, 10);
        rt.create_chat(project).unwrap();
    });
    bench.requests_changed();
    bench.play(SETTLED);
    let done = |bench: &mut NotchBench| {
        let shown = bench
            .state
            .read_with(bench.vcx, |s, _| s.done_chat_ids.clone());
        assert_eq!(bench.rt.done_chat_ids(), shown, "saved as shown");
        shown
    };
    let before = done(&mut bench);
    let shortcut = label("cmd-shift-d", "ctrl-shift-d");
    bench.press(shortcut);
    bench.play(SETTLED);
    assert_eq!(done(&mut bench), before, "only for the Inbox");

    bench.click("threads-filter-inbox");
    bench.play(SETTLED);
    bench.press(shortcut);
    bench.play(SETTLED);
    let finished = [&bench.chats[0], &bench.chats[1], &done_before].map(String::clone);
    assert_eq!(done(&mut bench), finished.into());
    assert!(!bench.shows("threads-mark-all-done"));

    bench.click("toast-undo-done-btn");
    bench.play(SETTLED);
    assert_eq!(done(&mut bench), before);
    bench.end_first_request();
    bench.play(SETTLED);
    bench.press(shortcut);
    bench.play(SETTLED);
    assert!(bench.shows("threads-no-match"));
    bench.click("toast-undo-done-btn");
    bench.play(SETTLED);
    let solo = format!("thread-solo-{}", bench.chats[1]).leak();
    assert!(bench.shows(solo), "the rows are filled in again");

    let change = |bench: &NotchBench, sql: &str| {
        let conn = bench.rt.database().write_connection().unwrap();
        conn.execute(sql, (&bench.chats[0], now_millis())).unwrap();
    };
    change(
        &bench,
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at)
         SELECT 'again',project_id,chat_id,session_id,1,2,'again','running','correlated',1,?2,?2
         FROM turns WHERE chat_id=?1",
    );
    bench.press(shortcut);
    bench.play(SETTLED);
    change(
        &bench,
        "UPDATE turns SET state='completed',terminal_at=?2,updated_at=?2
         WHERE chat_id=?1 AND id='again'",
    );
    bench.requests_changed();
    bench.play(SETTLED);
    let still_done = [&bench.chats[1], &done_before].map(String::clone);
    assert_eq!(
        done(&mut bench),
        still_done.into(),
        "the new result is back"
    );
}

#[gpui::test]
fn peek_answers_by_number_and_sends_when_moving_on(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.ask(1, QUESTION);
    bench.play(Duration::from_secs(10));
    bench.press("home space 2");
    bench.play(Duration::from_millis(400));
    assert_eq!(bench.held(), 0, "too early");
    let first = bench.peeked().expect("peek is open");
    assert!(bench.shows("peek-choice-0"));
    assert!(bench.shows("notch-count"), "the other thread still counts");

    bench.press("1 1");
    bench.play(Duration::from_millis(350));
    assert_eq!(bench.held(), 1);
    bench.click("peek-undo");
    bench.play(Duration::from_millis(400));
    assert_eq!(bench.held(), 0);
    bench.press("1");
    bench.play(Duration::from_millis(350));
    assert_eq!(bench.held(), 1, "undo gives the keyboard back to the list");

    bench.press("down");
    bench.play(Duration::from_millis(100));
    assert_eq!(bench.held(), 0, "moving on sends the answer");
    assert_eq!(bench.peeked(), Some(1 - first));
    bench.press("down");
    assert_eq!(bench.peeked(), Some(1 - first), "the last thread stays");
    bench.click("peek-previous");
    assert_eq!(bench.peeked(), Some(first));
    let other: &'static str = format!("thread-row-{}", bench.chats[1 - first]).leak();
    let row = bench.vcx.debug_bounds(other).expect(other);
    let at = gpui::point(row.left() + px(200.0), row.center().y);
    bench.vcx.simulate_click(at, Modifiers::default());
    bench.play(SETTLED);
    assert_eq!(bench.peeked(), Some(1 - first), "a click moves Peek");

    bench.press("enter");
    bench.play(SETTLED);
    let mode = |s: &WorkbenchState, _: &gpui::App| s.window_mode;
    assert_eq!(
        bench.state.read_with(bench.vcx, mode),
        WorkbenchWindowMode::Agent
    );
    bench.state.update(bench.vcx, |s, cx| s.navigate_back(cx));
    bench.play(SETTLED);
    assert_eq!(bench.peeked(), Some(1 - first));
    assert!(bench.shows("peek"), "Back returns to Peek");
    bench.press("escape");
    bench.play(SETTLED);
    assert_eq!(bench.peeked(), None);
    assert!(!bench.shows("peek"));
}

#[gpui::test]
fn peek_allows_a_long_command_only_after_showing_its_end(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let long = "npm test\\n".repeat(60);
    bench.ask(0, &PERMISSION.replace("npm test", &long));
    bench.play(Duration::from_secs(10));
    bench.press("home space");
    bench.play(Duration::from_millis(400));
    bench.press("1 1");
    bench.play(Duration::from_millis(350));
    assert_eq!(bench.held(), 0, "1 shows the whole command");
    assert!(bench.shows("peek-choice-0"));

    bench.play(Duration::from_millis(400));
    bench.press("1");
    bench.play(Duration::from_millis(350));
    assert_eq!(bench.held(), 1);
    let undo = bench.vcx.debug_bounds("peek-undo").expect("peek-undo");
    let reply = bench.vcx.debug_bounds("peek-reply").expect("peek-reply");
    assert!(undo.bottom() < reply.top(), "Undo stays in view");
}

#[gpui::test]
fn peek_replies_and_shows_what_the_thread_asks_next(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let ids = bench.ask(0, PERMISSION);
    bench.play(SETTLED);
    bench.press("home space");
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press("u s e 1 escape");
    bench.play(SETTLED);
    assert!(!bench.shows("peek"));
    bench.press("space");
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press("enter");
    bench.play(Duration::from_millis(200));
    assert_eq!(bench.held(), 1, "the unsent text came back");
    bench.click("peek-undo");
    bench.play(Duration::from_millis(400));
    bench.click("peek-send");
    bench.play(Duration::from_millis(200));
    assert_eq!(bench.held(), 1, "undo returned the text");
    let typed = |s: &WorkbenchState, _: &gpui::App| {
        s.open_requests.held()[0].typed_text().map(str::to_owned)
    };
    assert_eq!(
        bench.state.read_with(bench.vcx, typed).as_deref(),
        Some("use1")
    );

    bench.end_first_request();
    let (rt, project, chat) = (&bench.rt, &bench.project, &bench.chats[0]);
    seed_request_in(rt, project, chat, &ids, QUESTION, 30);
    bench.requests_changed();
    bench.press("2");
    bench.play(Duration::from_millis(400));
    assert_eq!(bench.held(), 0, "a key meant for the old question");
    assert!(bench.shows("peek-choice-1"));
    bench.click("peek-choice-1");
    bench.play(Duration::from_millis(200));
    assert_eq!(bench.held(), 1);
}

#[gpui::test]
fn a_reply_that_cannot_be_sent_returns_to_the_reply_box(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let chat = bench.chats[0].clone();
    seed_turn(&bench.rt, &bench.project, &chat, "completed", 1);
    bench.requests_changed();
    bench.play(SETTLED);
    bench.press("home space");
    bench.play(SETTLED);
    bench.state.update(bench.vcx, |s, _| s.harnesses.clear());
    bench.click("peek-reply");
    bench.press("h i enter");
    bench.play(Duration::from_millis(100));
    bench.state.read_with(bench.vcx, |s, _| {
        assert!(s.queued_prompts_for(&chat).is_empty());
        assert_eq!(s.composer_drafts[&chat], "hi");
        assert!(s.restored_drafts.is_empty(), "the reply box shows it");
    });
}

#[gpui::test]
fn an_answer_picked_just_before_moving_on_is_sent(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.ask(1, QUESTION);
    bench.play(Duration::from_secs(10));
    for leave in ["down", "escape"] {
        bench.press("home space");
        bench.play(SETTLED);
        bench.state.update(bench.vcx, |s, _| s.toasts.clear());
        bench.press("1");
        bench.play(Duration::from_millis(50));
        bench.press(leave);
        assert_eq!(bench.held(), 0);
        let refused = |s: &WorkbenchState, _: &gpui::App| s.toasts.len();
        let refused = bench.state.read_with(bench.vcx, refused);
        assert_eq!(
            refused, 1,
            "{leave} sends the answer, which has no agent here"
        );
        bench.play(SETTLED);
        bench.press("escape");
        bench.play(SETTLED);
    }
}

#[gpui::test]
fn undo_keeps_what_was_typed_since(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.play(SETTLED);
    bench.press("home space");
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press("o n e enter t w o");
    bench.play(Duration::from_millis(100));
    bench.click("peek-undo");
    bench.play(Duration::from_millis(100));
    let draft = bench
        .state
        .read_with(bench.vcx, |s, _| s.composer_drafts[&bench.chats[0]].clone());
    assert_eq!(draft, "one\n\ntwo");
}

#[gpui::test]
fn a_reply_leaves_held_back_messages_in_the_queue(cx: &mut TestAppContext) {
    for ended in ["failed", "interrupted", "cancelled", "deliveryUnknown"] {
        let mut bench = open_notch(cx, SurfacePage::Threads);
        let (project, chat) = (bench.project.clone(), bench.chats[0].clone());
        seed_turn(&bench.rt, &project, &chat, ended, 1);
        bench.state.update(bench.vcx, |s, cx| {
            s.harnesses = s.runtime.harness_definitions();
            for harness in &mut s.harnesses {
                harness.install_state = "available".into();
            }
            s.chat_pages.remove(&chat);
            s.queue_prompt(&chat, "old".into(), cx);
            s.reply_to_thread(&project, &chat, "new".into(), cx);
        });
        bench.vcx.run_until_parked();
        bench.state.read_with(bench.vcx, |s, _| {
            let queued = s.queued_prompts_for(&chat).iter();
            let queued: Vec<_> = queued.map(|q| q.text.as_str()).collect();
            assert_eq!(queued, ["old"], "{ended}");
            assert_eq!(s.pending_sends[&chat].raw_draft, "new", "{ended}");
        });
        bench.play(SETTLED);
        let reopened = bench.reopened_during_send(&chat);
        let queued = reopened.queued_prompts_for(&chat).iter();
        let mut queued: Vec<_> = queued.map(|q| (q.text.as_str(), q.held)).collect();
        queued.sort_unstable();
        assert_eq!(queued, [("new", true), ("old", true)], "{ended}");
        assert!(!reopened.composer_drafts.contains_key(&chat), "{ended}");
    }
}

#[gpui::test]
fn peek_shows_the_branch_and_opens_the_linked_pull_request(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let git = bench.dirs[1].join(".git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/feat/cart\n").unwrap();
    let chat = bench.chats[0].clone();
    seed_turn(&bench.rt, &bench.project, &chat, "completed", 10);
    let url = "https://github.invalid/acme/shop/pull/7";
    bench.state.update(bench.vcx, |s, _| {
        let linked = PullRequestRecord {
            number: 7,
            url: url.into(),
            ..PullRequestRecord::default()
        };
        s.chat_pull_requests.insert(chat, vec![linked]);
    });
    bench.requests_changed();
    bench.play(SETTLED);
    bench.press("home space");
    bench.play(SETTLED);
    assert!(bench.shows("peek-branch"));
    bench.click("peek-pull-request-7");
    bench.play(SETTLED);
    bench.state.read_with(bench.vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.browser_tabs.len(), 1);
        assert_eq!(s.browser_tabs[0].url.as_deref(), Some(url));
    });
}

#[gpui::test]
fn a_finished_thread_stays_unread_until_it_is_opened(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let chat = bench.chats[0].clone();
    seed_turn(&bench.rt, &bench.project, &chat, "completed", 10);
    seed_turn(&bench.rt, &bench.project, &bench.chats[1], "cancelled", 11);
    bench.requests_changed();
    bench.play(SETTLED);
    let dots = [&chat, &bench.chats[1]].map(|chat| format!("thread-unread-{chat}"));
    let [dot, cancelled]: [&'static str; 2] = dots.map(|dot| &*dot.leak());
    assert!(bench.shows(dot));
    assert!(!bench.shows(cancelled));

    bench.press("home");
    bench.click(format!("thread-row-{chat}").leak());
    bench.play(SETTLED);
    bench.press(label("cmd-1", "ctrl-1"));
    bench.play(SETTLED);
    assert!(!bench.shows(dot), "opening the chat reads it");

    let side_thread = bench.rt.create_side_thread(&bench.project, &chat).unwrap();
    seed_turn(&bench.rt, &bench.project, &side_thread, "completed", 12);
    bench.requests_changed();
    bench.play(SETTLED);
    assert!(bench.shows(dot), "its side thread finished");
    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.select_chat_in_project(&bench.project, side_thread, cx));
    });
    bench.play(SETTLED);
    assert!(!bench.shows(dot));

    let open_side = bench.rt.create_side_thread(&bench.project, &chat).unwrap();
    let chat_id = open_side.clone();
    let project_id = bench.project.clone();
    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.select_chat_in_project(&project_id, open_side.clone(), cx));
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    bench.play(SETTLED);
    let ended_at = sage_core::time::now_millis() + 1;
    seed_turn(&bench.rt, &project_id, &open_side, "completed", ended_at);
    std::thread::sleep(Duration::from_millis(5));
    let changed = BackendEvent::ProjectionChanged {
        project_id,
        chat_id,
    };
    bench
        .state
        .update(bench.vcx, |s, cx| s.handle_backend_event(changed, cx));
    bench.play(SETTLED);
    bench.press(label("cmd-1", "ctrl-1"));
    bench.play(SETTLED);
    assert!(!bench.shows(dot), "it finished while it was open");

    bench.click(format!("thread-more-{chat}").leak());
    bench.play(SETTLED);
    bench.click("threads-menu-unread");
    bench.play(SETTLED);
    assert!(bench.shows(dot));
    bench.state.update(bench.vcx, |s, cx| {
        s.open_surface_page(SurfacePage::Recents, cx)
    });
    bench.play(SETTLED);
    assert!(bench.shows("surface-page-recents") && bench.shows(dot));
}

#[gpui::test]
fn a_failed_thread_stays_in_the_inbox_and_keeps_its_mark(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    let chat = bench.chats[0].clone();
    seed_turn(&bench.rt, &bench.project, &chat, "failed", 10);
    bench.requests_changed();
    bench.state.update(bench.vcx, |s, cx| {
        s.sidebar_show_badges = false;
        assert!(s.select_chat_in_project(&bench.project, chat.clone(), cx));
        cx.notify();
    });
    bench.play(SETTLED);
    bench.press(label("cmd-1", "ctrl-1"));
    bench.click("threads-filter-inbox");
    bench.play(SETTLED);
    let shown =
        ["row", "mark", "unread"].map(|part| bench.shows(format!("thread-{part}-{chat}").leak()));
    assert_eq!(shown, [true, true, false]);
}

#[gpui::test]
fn moving_a_thread_reads_nothing_and_keeps_the_project_of_now(cx: &mut TestAppContext) {
    let (mut chat, mut home) = (String::new(), String::new());
    let mut bench = open_seeded(cx, SurfacePage::Threads, |rt, project, chats| {
        seed_turn(rt, project, &chats[0], "completed", 9);
        chat = rt.create_private_chat().unwrap();
        home = rt.bootstrap().unwrap().project.unwrap().id;
    });
    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.select_chat_in_project(&home, chat.clone(), cx));
        s.set_composer_draft(NEW_THREAD_KEY, "an idea".into(), cx);
    });
    bench.play(Duration::from_secs(1));
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert_eq!(reopened.composer_drafts[NEW_THREAD_KEY], "an idea");
    assert_eq!(reopened.new_thread_target_gone(), None);
    assert!(reopened.new_thread_project().is_none());

    let later = now_millis() + 1;
    let ids = seed_turn(&bench.rt, &home, &chat, "completed", later);
    seed_item(&bench.rt, &chat, &ids, "completed", RESULT, later);
    bench.state.update(bench.vcx, |s, cx| {
        let changed = BackendEvent::ProjectionChanged {
            project_id: home.clone(),
            chat_id: chat.clone(),
        };
        s.handle_backend_event(changed, cx);
    });
    bench.play(SETTLED);

    let ran_in_project = bench.chats[0].clone();
    bench.open_menu_of(&ran_in_project);
    bench.click("threads-menu-move");
    bench.play(SETTLED);
    assert!(bench.shows("threads-menu-rename"), "it has to stay");
    bench.press("escape");
    bench.play(SETTLED);

    let dot = format!("thread-unread-{chat}").leak();
    assert!(bench.shows(dot));
    bench.open_menu_of(&chat);
    bench.click("threads-menu-move");
    bench.play(SETTLED);
    bench.click(format!("threads-move-{}", bench.project).leak());
    bench.play(SETTLED);
    bench.state.read_with(bench.vcx, |s, _| {
        let mut rows = s.thread_list().rows().iter();
        let row = rows.find(|row| row.thread.thread_id == chat).unwrap();
        assert_eq!(row.thread.project_id, bench.project);
        assert_eq!(s.active_chat_id.as_ref(), Some(&chat));
        assert!(s.new_thread_project().is_none());
    });
    assert!(bench.shows(dot), "nobody opened it");
}

#[gpui::test]
fn peek_works_from_the_board(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.ask(1, QUESTION);
    bench.play(SETTLED);
    bench.click("threads-as-board");
    let [first, second] = [0, 1].map(|chat| bench.chats[chat].clone());
    let draft = |bench: &mut NotchBench<'_>, chat: &str| {
        bench
            .state
            .read_with(bench.vcx, |s, _| s.composer_drafts.get(chat).cloned())
    };
    bench.click(format!("thread-answer-{first}").leak());
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press("a left b");
    assert_eq!(draft(&mut bench, &first).as_deref(), Some("ba"));

    bench.click(format!("thread-card-{second}").leak());
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press("c");
    assert_eq!(draft(&mut bench, &second).as_deref(), Some("c"));
    bench.click("threads-board");
    bench.play(SETTLED);
    assert!(bench.vcx.debug_bounds("peek-reply").is_none());
}

#[gpui::test]
fn single_keys_only_type_while_a_box_has_the_cursor(cx: &mut TestAppContext) {
    let mut bench = open_notch(cx, SurfacePage::Threads);
    bench.ask(0, PERMISSION);
    bench.play(SETTLED);
    let sidebar =
        |s: &WorkbenchState, _: &gpui::App| (s.sidebar_open(), s.surface_prefs.show_labels);
    let before = bench.state.read_with(bench.vcx, sidebar);
    let keys = "/ [ ] 1 space up down home left x";

    bench.press("/");
    bench.press(keys);
    bench.play(SETTLED);
    assert!(!bench.shows("peek"), "keys go to the search box");
    bench.press("escape home space");
    bench.play(SETTLED);
    bench.click("peek-reply");
    bench.press(keys);
    bench.play(SETTLED);
    let draft = bench
        .state
        .read_with(bench.vcx, |s, _| s.composer_drafts[&bench.chats[0]].clone());
    assert_eq!(draft, "x/[]1 ");
    assert_eq!(bench.reopened().composer_drafts[&bench.chats[0]], draft);
    assert_eq!(bench.held(), 0);
    assert_eq!(bench.state.read_with(bench.vcx, sidebar), before);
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

fn open_chat_with_a_request<'a>(
    cx: &'a mut TestAppContext,
    payload: &str,
) -> (Entity<WorkbenchState>, String, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let (profile, repo) = (temp_dir("profile"), temp_dir("asked-again"));
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let chat = rt.create_chat(&project.id).unwrap();
    seed_request(&rt, &project.id, &chat, payload, 10);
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
    let (state, chat, vcx) = open_chat_with_a_request(cx, PERMISSION);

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
fn a_click_never_answers_a_request_that_was_not_drawn_yet(cx: &mut TestAppContext) {
    let (state, chat, vcx) = open_chat_with_a_request(cx, PERMISSION);
    vcx.executor().advance_clock(Duration::from_millis(350));
    let allow = vcx.debug_bounds("perm-opt-allow-selected").unwrap();
    let (position, modifiers) = (allow.center(), Modifiers::none());
    vcx.simulate_mouse_down(position, gpui::MouseButton::Left, modifiers);
    vcx.update(|window, cx| {
        state.update(cx, |s, _| {
            let loaded = s.chat_pages.get_mut(&chat).unwrap();
            let mut turns = loaded.page.turns.as_slice().to_vec();
            ask_in_a_new_turn(&mut turns, "rm -rf everything");
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
        });
        let release = gpui::MouseUpEvent {
            position,
            modifiers,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(gpui::PlatformInput::MouseUp(release), cx);
    });
    settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.toasts.is_empty()));
}

#[gpui::test]
fn typing_as_a_card_appears_never_approves_it(cx: &mut TestAppContext) {
    let (state, chat, vcx) = open_chat_with_a_request(cx, PERMISSION);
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
fn one_press_in_a_chat_answers_and_a_lasting_number_waits_for_enter(cx: &mut TestAppContext) {
    let (state, _, vcx) = open_chat_with_a_request(cx, LASTING);
    let tries = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_secs(1));
        settle(vcx);
        state.read_with(vcx, |s, _| s.toasts.len())
    };
    assert_eq!(tries(vcx), 0);
    vcx.simulate_keystrokes("2");
    assert_eq!(tries(vcx), 0, "a lasting choice waits for Enter");
    assert!(vcx.debug_bounds("perm-opt-always-selected").is_some());
    assert!(vcx.debug_bounds("confirm-with-enter").is_some());
    vcx.simulate_keystrokes("enter");
    assert_eq!(tries(vcx), 1);
    vcx.simulate_keystrokes("1");
    assert_eq!(tries(vcx), 2, "a number answers");
    vcx.simulate_keystrokes("1");
    vcx.simulate_input("x");
    assert_eq!(tries(vcx), 2, "typing on after a number takes it back");
    let deny = vcx.debug_bounds("perm-opt-deny-idle").expect("deny");
    vcx.simulate_click(deny.center(), Modifiers::none());
    assert_eq!(tries(vcx), 3, "a click answers");
}

#[gpui::test]
fn a_request_has_the_keyboard_again_after_a_visit_to_the_editor(cx: &mut TestAppContext) {
    cx.update(sage_gpui::shell::register_keybindings);
    let (state, chat, vcx) = open_chat_with_a_request(cx, PERMISSION);
    for (tries, open_notch) in [false, true].into_iter().enumerate() {
        vcx.simulate_keystrokes(label("cmd-3", "ctrl-3"));
        settle(vcx);
        if open_notch {
            vcx.simulate_keystrokes(label("cmd-i", "ctrl-i"));
            settle(vcx);
        }
        vcx.simulate_keystrokes(label("cmd-2", "ctrl-2"));
        settle(vcx);
        let answers = |vcx: &mut VisualTestContext| {
            vcx.simulate_keystrokes("enter");
            settle(vcx);
            state.read_with(vcx, |s, _| s.toasts.len())
        };
        assert_eq!(answers(vcx), tries, "a key pressed on the way is ignored");
        vcx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(answers(vcx), tries + 1);
    }

    let model = vcx.debug_bounds("comp-model-primary").expect("composer");
    let composer = gpui::point(model.origin.x, model.origin.y - px(24.0));
    vcx.simulate_click(composer, Modifiers::none());
    vcx.simulate_input("next");
    for (asked_meanwhile, draft) in [(false, "next!"), (true, "next!!")] {
        vcx.simulate_keystrokes(label("cmd-3", "ctrl-3"));
        settle(vcx);
        if asked_meanwhile {
            change_turns(&state, &chat, vcx, |turns| {
                close_request(turns, ServerRequestState::Cancelled);
                ask_in_a_new_turn(turns, "npm publish");
            });
        }
        vcx.simulate_keystrokes(label("cmd-2", "ctrl-2"));
        settle(vcx);
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.simulate_input("!");
        settle(vcx);
        let shown = state.read_with(vcx, |s, _| s.composer_drafts.get(&chat).cloned());
        assert_eq!(
            shown.as_deref(),
            Some(draft),
            "the draft keeps the keyboard"
        );
    }
}

#[gpui::test]
fn a_question_in_a_chat_is_answered_by_its_buttons(cx: &mut TestAppContext) {
    let (state, _, vcx) = open_chat_with_a_request(cx, QUESTION);
    let second = vcx.debug_bounds("perm-opt-answer-1-idle").expect("B");
    vcx.simulate_click(second.center(), Modifiers::none());
    settle(vcx);
    let tries = |vcx: &mut VisualTestContext| state.read_with(vcx, |s, _| s.toasts.len());
    assert_eq!(tries(vcx), 0, "a click as the card appears is ignored");
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.simulate_click(second.center(), Modifiers::none());
    settle(vcx);
    assert_eq!(tries(vcx), 1);
}

#[gpui::test]
fn a_long_question_in_a_chat_is_shown_whole(cx: &mut TestAppContext) {
    let long = "Which of the two ways should the login keep the session alive? ".repeat(5);
    let asked = QUESTION
        .replace(
            r#""question":"Which one?""#,
            &format!(r#""question":"{long}""#),
        )
        .replace(r#""description":"""#, &format!(r#""description":"{long}""#));
    let (_, _, vcx) = open_chat_with_a_request(cx, &asked);
    let question = vcx.debug_bounds("request-question").expect("question");
    assert!(question.size.height >= px(110.0), "{question:?}");
    let card = vcx.debug_bounds("perm-card-question").expect("card");
    let answers = vcx.debug_bounds("perm-actions").expect("answers");
    assert!(answers.bottom() <= card.bottom(), "{answers:?} {card:?}");
}

#[gpui::test]
fn closing_the_terminal_never_focuses_a_card_that_came_meanwhile(cx: &mut TestAppContext) {
    cx.update(sage_gpui::shell::register_keybindings);
    let (state, chat, vcx) = open_chat_with_a_request(cx, PERMISSION);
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

#[gpui::test]
fn a_first_message_that_could_not_be_sent_stays_in_threads_and_on_now(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    install_every_agent(&mut now);
    now.cx.simulate_input("Fix the login");
    now.cx.simulate_keystrokes("enter");
    for _ in 0..3 {
        now.settle(1_000);
    }
    let chat = now.state.update(now.cx, |s, cx| {
        let chat = s.pending_send_turns.keys().next().cloned().unwrap();
        assert_eq!(s.thread_status(&chat), Some(Status::Running));
        let failed = sage_gpui::runtime::BackendEvent::SendFailed {
            chat_id: chat.clone(),
            prompt: "Fix the login".into(),
            error: "Send failed: Codex stopped".into(),
        };
        s.handle_backend_event(failed, cx);
        chat
    });
    for _ in 0..3 {
        now.settle(1_000);
    }
    let listed = now.state.read_with(now.cx, |s, _| {
        let mut rows = s.thread_list().rows().iter();
        rows.any(|row| row.thread.thread_id == chat)
    });
    assert!(listed);
    now.state.update(now.cx, |s, cx| s.toggle_sidebar(cx));
    now.settle(350);
    assert!(now.shows("surface-rail-now-count"));
    now.settle(350);
    now.click("now-card-open");
    now.settle(0);
    let open = now.state.read_with(now.cx, |s, _| s.active_chat_id.clone());
    assert_eq!(open.as_ref(), Some(&chat));
    let status = now.state.read_with(now.cx, |s, _| s.thread_status(&chat));
    assert_eq!(status, Some(Status::Failed), "Inbox on Threads lists it");
}

#[test]
fn a_file_lists_each_thread_that_edited_it_and_its_last_agent_until_the_commit() {
    let (profile, repo) = (temp_dir("edits"), temp_dir("edits-repo"));
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let file = ResourceRef {
        root_id: project.roots[0].id.clone(),
        relative_path: "src/a.rs".into(),
    };
    let [first, second] = [(); 2].map(|()| rt.create_chat(&project.id).unwrap());
    let [early, middle, late] = [20, 30, 40].map(|at| now_millis() - 60_000 + at);
    for (chat, times) in [(&first, vec![early, late]), (&second, vec![middle])] {
        let ids = seed_turn(&rt, &project.id, chat, "completed", 10);
        for at in times {
            let item = seed_item(&rt, chat, &ids, "completed", RESULT, at);
            seed_edit_texts(&rt, &item, &file, ["a", "b"]);
        }
    }
    let edits = rt.file_edits(&project.id, &file, 10).unwrap();
    let edits: Vec<_> = edits
        .iter()
        .map(|edit| (edit.chat_id.as_str(), edit.edited_at))
        .collect();
    assert_eq!(edits, [(first.as_str(), late), (second.as_str(), middle)]);

    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/a.rs"), "fn a() {}\n").unwrap();
    git_in(&repo, &["init", "-q"]);
    let changed = HashSet::from([file.relative_path.clone()]);
    let marked = || {
        let edits = rt.uncommitted_agent_edits(&project.id, &file.root_id, &changed);
        let edits = edits.unwrap().into_iter();
        edits
            .map(|(path, edit)| (path, edit.chat_id))
            .collect::<Vec<_>>()
    };
    assert_eq!(marked(), [(file.relative_path.clone(), first)]);
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "Commit the edit"]);
    assert!(marked().is_empty());
}

#[test]
fn a_new_branch_waits_until_no_agent_works_in_the_folder() {
    let dirs = ["profile", "repo"].map(|name| {
        std::env::temp_dir().join(format!("sage-new-branch-{name}-{}", Uuid::new_v4()))
    });
    std::fs::create_dir_all(&dirs[1]).unwrap();
    git_in(&dirs[1], &["init", "-q", "-b", "main"]);
    git_in(&dirs[1], &["commit", "-q", "--allow-empty", "-m", "Start"]);
    let rt = BackendRuntime::open_in(dirs[0].clone()).unwrap();
    let project = rt.create_project(&dirs[1]).unwrap().project.unwrap();
    let chat = rt.create_chat(&project.id).unwrap();
    seed_turn(&rt, &project.id, &chat, "running", now_millis());
    let made = rt.git_create_branch(&project.id, &project.roots[0].id, "new", None);
    let head = std::fs::read_to_string(dirs[1].join(".git/HEAD")).unwrap();
    drop(rt);
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
    let refused = made.unwrap_err().to_string();
    assert!(
        refused.contains("Can't switch branches while an agent is working"),
        "{refused}"
    );
    assert_eq!(head, "ref: refs/heads/main\n");
}

#[gpui::test]
fn what_a_chat_changed_is_still_shown_after_the_commit(cx: &mut TestAppContext) {
    let mut now = open_now(cx, &[]);
    let (chat, ids) = finished_chat(&mut now, "Fixed");
    let rt = now.state.read_with(now.cx, |s, _| s.runtime.clone());
    let (payload, root_id): (String, String) = rt
        .database()
        .connection()
        .query_row(
            "SELECT payload_json, r.id FROM items i, project_roots r
             WHERE kind='fileChangeDiff'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let file = ResourceRef {
        root_id,
        relative_path: "src/login.rs".into(),
    };
    let started = now_millis();
    let edits = [["one\n", "two\n"], ["two\n", "two\nthree\n"]];
    for (at, texts) in (started..).zip(edits) {
        let item = seed_item(&rt, &chat, &ids, "completed", &payload, at);
        seed_edit_texts(&rt, &item, &file, texts);
    }

    let repo = now.dirs[1].clone();
    let write = |lines: usize| {
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let text = "two\nthree\n".to_owned() + &"later\n".repeat(lines);
        std::fs::write(repo.join("src/login.rs"), text).unwrap();
    };
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "Start"]);
    git_in(&repo, &["branch", "other"]);
    write(3);
    now.state.update(now.cx, |s, cx| {
        s.set_overview_open(false, cx);
        let (chat, file) = (Some(chat.clone()), file.clone());
        s.open_diff_in_right_pane_for_chat(chat, Some(ids[1].clone()), file, cx);
    });
    let shown_lines = |now: &mut NowBench| {
        let project = now.state.read_with(now.cx, |s, _| s.projects[0].id.clone());
        let refresh = sage_repo_state::RefreshReason::UserRefresh;
        let refreshed = rt.repo_state().refresh_and_wait(&project, refresh);
        rt.tokio_handle().block_on(refreshed);
        now.state.update(now.cx, |s, cx| {
            let project_id = Some(project);
            s.handle_backend_event(BackendEvent::RepoStateChanged { project_id }, cx);
        });
        now.settle(1_000);
        let is_shown = |row: &i32| now.shows(format!("diff-cmt-{row}").leak());
        (0..12).filter(is_shown).count()
    };
    assert_eq!(
        shown_lines(&mut now),
        5,
        "Git shows all that is not committed"
    );
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "Fix the login"]);
    assert_eq!(
        shown_lines(&mut now),
        6,
        "one line replaced, one added and three around them"
    );
    write(9);
    assert_eq!(
        shown_lines(&mut now),
        6,
        "the later lines are not from this chat"
    );
    git_in(&repo, &["checkout", "-q", "-f", "other"]);
    let no_comments = "a line without a known place takes no comment";
    assert_eq!(shown_lines(&mut now), 0, "{no_comments}");
    write(9);
    assert_eq!(shown_lines(&mut now), 6);

    let project = now.state.read_with(now.cx, |s, _| s.projects[0].id.clone());
    let new_lines = |text: &str| {
        std::fs::write(repo.join("src/login.rs"), text).unwrap();
        let git = rt.git_file_diff(&project, &file);
        let (diff, _) = rt.chat_diff(&project, &(chat.clone(), None), &file, git);
        let lines = diff.unwrap().hunks.remove(0).lines;
        lines.iter().map(|line| line.new_line).collect::<Vec<_>>()
    };
    assert_eq!(new_lines("top\ntwo\nthree\n")[2..], [Some(2), Some(3)]);
    assert_eq!(new_lines(&"two\nthree\n".repeat(2)), [None; 3]);
    write(9);

    now.state.update(now.cx, |s, cx| {
        s.enter_editor_review_for_file_in_chat(Some(chat), Some(ids[1].clone()), file, cx);
    });
    assert_eq!(shown_lines(&mut now), 6, "the review in the Editor");
    let scope = EditorReviewScope::AllGit;
    now.state.update(now.cx, |s, cx| {
        s.dispatch_review_intent(EditorReviewIntent::SetScope { scope }, cx);
    });
    assert_eq!(shown_lines(&mut now), 11);
}
