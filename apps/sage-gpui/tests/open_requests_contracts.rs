use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::hex_digest;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::state::{PermissionTarget, WorkbenchState, open_request_attention};
use sage_ui_model::RailAttention;
use uuid::Uuid;

const PERMISSION: &str = r#"{"kind":"permissionRequest","payload":{"category":"execute","summary":"npm test","offeredOptionKinds":["allow_once"],"alwaysAllowScopes":[]}}"#;
const QUESTION: &str = r#"{"kind":"permissionRequest","payload":{"category":"other","summary":"Which one?","alwaysAllowScopes":[],"userInput":{"questions":[{"id":"q1","header":"Pick","question":"Which one?","options":[{"label":"A","description":""},{"label":"B","description":""}]}]}}}"#;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-open-requests-{tag}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}
fn seed_request(rt: &BackendRuntime, project: &str, chat: &str, payload: &str, at: i64) {
    let (session, turn) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let (digest, request) = ("a".repeat(64), format!("request-{chat}"));
    let mut conn = rt.database().write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           external_session_id,capabilities_json,state,residency,legacy,revision,
           projection_revision,created_at,updated_at)
         VALUES(?3,?1,?2,1,'antigravity-acp',?4,?3,'{}','active','hot',0,1,0,1,1)",
        [project, chat, &session, &digest],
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
           client_intent_id,state,delivery_state,revision,created_at,updated_at)
         VALUES(?4,?1,?2,?3,1,1,?4,'running','correlated',1,1,1)",
        [project, chat, &session, &turn],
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
    let payload_digest = hex_digest(payload.as_bytes());
    tx.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,
           kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,
           revision,created_at,updated_at)
         VALUES(?5,?1,?2,?3,?4,1,1,'primary','permissionRequest','started','waitingForApproval',
           ?5,?6,?7,?8,0,?9,?9)",
        (
            project,
            chat,
            &session,
            &turn,
            &request,
            payload,
            payload.len() as i64,
            &payload_digest,
            at,
        ),
    )
    .unwrap();
    tx.execute(
        "INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,
           binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,
           normalized_payload_json,revision,created_at,updated_at)
         VALUES(?5,?1,?2,?3,?4,1,?6,?5,'permission',1,?7,'received',?8,0,?9,?9)",
        (
            project,
            chat,
            &session,
            &turn,
            &request,
            &digest,
            &payload_digest,
            payload,
            at,
        ),
    )
    .unwrap();
    tx.commit().unwrap();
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
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,
               depth,lifecycle,created_at,updated_at) VALUES(?1,?2,?3,?3,1,'running',1,1)",
            (&child, &project_a, &parent),
        )
        .unwrap();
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
