use std::time::{Duration, Instant};

use sage_acp_protocol::codex_protocol::{
    ChildItem, ChildTranscriptSnapshot, ChildTurn, PINNED_PROTOCOL_IDENTITY,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageTurnId,
};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::ChildTranscriptRead;
use sage_acp_store::TurnProjection;
use sage_gpui_chat::agent::{
    EarlierTurnsState, FollowBottomState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES,
    MAX_UNLOADED_NEWER_CURSORS, should_reattach_live_for_activity,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_test_support::TestTempDir;
use sage_ui_model::project_chat_page;

fn chat_in(folder: &TestTempDir) -> (BackendRuntime, String, String) {
    let repo = folder.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let project = runtime.create_project(&repo).unwrap().project.unwrap().id;
    let chat = runtime.create_chat(&project).unwrap();
    (runtime, project, chat)
}

fn turn(number: usize) -> TurnProjection {
    TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        access_mode: None,
        id: SageTurnId::parse(format!("turn-{number}")).unwrap(),
        session_id: SageAgentSessionId::parse("session").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::default(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
        has_file_checkpoint: false,
    }
}

#[test]
fn reading_far_back_never_skips_messages_or_asks_again_at_once() {
    let folder = TestTempDir::new("sage-long-chat");
    let (runtime, project, chat) = chat_in(&folder);
    let cursor = |number| PageCursor::new("cursor", format!("page-{number}")).unwrap();
    let mut earlier = EarlierTurnsState::default();
    let read_back = |earlier: &mut EarlierTurnsState, pages: std::ops::Range<usize>| {
        for number in pages {
            let mut page = runtime.load_chat_page(&project, &chat).unwrap();
            page.turns = BoundedVec::new("turns", vec![turn(number)]).unwrap();
            page.next_cursor = Some(cursor(number + 1));
            let shown = project_chat_page(&page);
            earlier.push_older_page(cursor(number), page, shown, true);
            assert!(earlier.pages.len() <= MAX_EARLIER_WINDOW_PAGES);
        }
    };
    read_back(&mut earlier, 0..MAX_EARLIER_WINDOW_PAGES + 1);
    assert!(earlier.newest_unloaded && !earlier.newer_history_truncated);
    assert_eq!(earlier.unloaded_newer_cursors.len(), 1);

    let end = MAX_EARLIER_WINDOW_PAGES + MAX_UNLOADED_NEWER_CURSORS + 2;
    read_back(&mut earlier, MAX_EARLIER_WINDOW_PAGES + 1..end);
    assert!(earlier.newer_history_truncated && earlier.has_newer_unloaded());
    assert!(earlier.unloaded_newer_cursors.is_empty());
    earlier.reattach_live_newest();
    assert!(earlier.pages.is_empty() && !earlier.has_newer_unloaded());

    let failed = Instant::now();
    let soon = failed + Duration::from_secs(1);
    let later = failed + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS);
    earlier.older.fail("No answer", failed);
    earlier.newer.fail("No answer", failed);
    assert!(!earlier.older.may_start(soon) && !earlier.newer.may_start(soon));
    assert!(earlier.older.may_start(later) && earlier.newer.may_start(later));

    let returns = |is_away, sent, latest, runs| {
        should_reattach_live_for_activity(is_away, false, sent, Some("one"), Some(latest), runs)
    };
    assert!(returns(true, true, "one", false), "you sent a message");
    assert!(returns(true, false, "two", true), "a new answer started");
    assert!(!returns(true, false, "one", true));
    assert!(!returns(false, true, "two", true));
}

#[test]
fn a_growing_answer_does_not_pull_you_away_from_what_you_read() {
    let mut follow = FollowBottomState::new();
    let mut at = |y, bottom, turn| follow.step(y, bottom, Some(turn));
    assert!(at(1000.0, 1000.0, "one"));
    assert!(at(1600.0, 1600.0, "one"));
    assert!(!at(1532.0, 1600.0, "one"));
    assert!(!at(1532.0, 1900.0, "one"));
    assert!(at(1895.0, 1900.0, "one"));
    assert!(at(1900.0, 1900.0, "one"));
    for ticks in 1..=5_u8 {
        let y = 1900.0 - 3.0 * f32::from(ticks);
        assert!(!at(y, 1900.0, "one"), "{ticks} small steps up");
    }
    assert!(at(1900.0, 1900.0, "one"));
    follow.pause();
    assert!(!follow.step(1900.0, 1900.0, Some("one")), "Find jumps away");
    assert!(follow.step(200.0, 1900.0, Some("two")));
}

#[test]
fn the_messages_of_a_subagent_stay_readable_after_its_agent_ended() {
    let folder = TestTempDir::new("sage-subagent");
    let (runtime, project, chat) = chat_in(&folder);
    let command = ChildItem {
        id: "command".into(),
        role: None,
        observed_sequence: None,
        lifecycle: ItemLifecycle::Started,
        tool_state: Some(ToolState::InProgress),
        payload: serde_json::from_str(r#"{"kind":"text","payload":{"text":"ls"}}"#).unwrap(),
    };
    let messages = ChildTranscriptSnapshot {
        child_thread_id: "child".into(),
        parent_thread_id: "native".into(),
        turns: vec![ChildTurn {
            id: "child-turn".into(),
            status: "inProgress".into(),
            items: vec![command],
        }],
        retention_limited: false,
    };
    let messages = serde_json::to_string(&messages).unwrap();
    let (size, digest) = (messages.len(), "a".repeat(64));
    let owner = format!("'{project}','{chat}','session'");
    let write = |sql: String| {
        let connection = runtime.engine().database().write_connection().unwrap();
        connection.execute_batch(&sql).unwrap();
    };
    write(format!(
        "INSERT INTO agent_sessions(project_id,chat_id,id,ordinal,binding_id,binding_digest,external_session_id,state,residency,capabilities_json,revision,created_at,updated_at)
           VALUES({owner},1,'codex-app-server','{digest}','native','ready','cold',json_object('protocolVersion','{PINNED_PROTOCOL_IDENTITY}'),1,1,1);
         INSERT OR REPLACE INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
           VALUES({owner},1,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
           VALUES({owner},2,'running',1);
         INSERT INTO turns(project_id,chat_id,session_id,id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
           VALUES({owner},'turn',2,1,'intent','completed','correlated',1,1,1,1);
         INSERT INTO items(project_id,chat_id,session_id,id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
           VALUES({owner},'item','turn',2,1,'primary','collaboration','completed','{{}}',2,'{digest}',1,1,1,1);
         INSERT INTO acp_child_thread_owners(project_id,chat_id,session_id,native_child_thread_id,runtime_epoch,parent_thread_id,source,created_at)
           VALUES({owner},'child',2,'native','codexSubAgentActivity',1);
         INSERT INTO acp_child_thread_bindings(project_id,chat_id,session_id,item_id,turn_id,runtime_epoch,native_child_thread_id,created_at)
           VALUES({owner},'item','turn',2,'child',1);
         INSERT INTO acp_child_thread_transcripts(project_id,chat_id,session_id,native_child_thread_id,runtime_epoch,parent_thread_id,snapshot_json,snapshot_bytes,updated_at)
           VALUES({owner},'child',2,'native','{messages}',{size},1);"
    ));
    let read = || {
        let owner = RuntimeOwner {
            project_id: SageProjectId::parse(&project).unwrap(),
            chat_id: SageChatId::parse(&chat).unwrap(),
            session_id: SageAgentSessionId::parse("session").unwrap(),
            runtime_epoch: RuntimeEpoch::new(2).unwrap(),
        };
        runtime
            .read_child_transcript(owner, "item".into(), "child".into())
            .unwrap()
    };
    assert!(matches!(read(), ChildTranscriptRead::Current(_)));
    write(format!(
        "UPDATE session_runtime_epochs SET state='exited',terminal_at=1 WHERE session_id='session';
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
           VALUES({owner},3,'running',1);"
    ));
    let ChildTranscriptRead::FromEarlierSession(ended) = read() else {
        panic!("its agent has ended and started again");
    };
    let command = &ended.turns[0].items[0];
    assert_eq!(ended.turns[0].status, "interrupted");
    assert_eq!(command.lifecycle, ItemLifecycle::Cancelled);
    assert_eq!(command.tool_state, Some(ToolState::Cancelled));
}
