use super::*;
use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_protocol::{contract::ProjectionRevision, intent::BindingId};
use sage_acp_store::store::{StartSessionCommand, start_session};
use sage_workbench_store::chat::lifecycle::create::ChatCreateStore;
use sage_workbench_store::project_registry::create::ProjectCreateStore;

#[tokio::test]
async fn optional_baseline_releases_transition_before_waiting_and_never_blocks_send_on_capacity() {
    let root = std::env::temp_dir().join(format!("sage-send-capture-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id,
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let intent = ClientIntentId::new();
    let capture = mark_before_prompt_with(
        &state,
        transition,
        &intent,
        &session.session_id,
        |_| None,
        |_| async move {
            entered.send(()).unwrap();
            released.await.unwrap();
            turn_workspace::BaselineCapture::Unsupported
        },
    );
    let other_operation = async {
        waiting.await.unwrap();
        let admitted = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            state.project_transitions.lock(),
        )
        .await;
        release.send(()).unwrap();
        assert!(
            admitted.is_ok(),
            "capture held the project-transition guard"
        );
    };
    tokio::join!(capture, other_operation);
    forget_unprepared(&state, &session.session_id, &intent);
    state
        .database
        .connection()
        .execute(
            "UPDATE acp_store_usage SET shared_payload_bytes=?1",
            [sage_core::limits::LIMITS
                .durable
                .shared_payload_bytes_global as i64],
        )
        .unwrap();
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    mark_before_prompt_with(
        &state,
        transition,
        &ClientIntentId::new(),
        &session.session_id,
        |_| panic!("a saturated optional baseline must not capture"),
        |_| async { panic!("a saturated optional baseline must not capture") },
    )
    .await;
    assert!(state.project_transitions.try_lock().is_ok());
    assert_eq!(
        state
            .database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM acp_turn_workspace_changes",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

fn workspace_marks(state: &AppState) -> i64 {
    state
        .database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM acp_turn_workspace_changes",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_during_the_unlocked_capture_fails_the_send_as_stale() {
    let root = std::env::temp_dir().join(format!("sage-send-archive-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(&root.join("sage.db")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let initial = database.bootstrap_snapshot().unwrap();
    let layout = |snapshot: sage_domain::project::BootstrapSnapshot| {
        sage_domain::chat::ProjectLayoutRequest {
            project_id: project.id.clone(),
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_root_id: snapshot.selected_root_id,
            selected_resource: snapshot.selected_resource,
        }
    };
    let chat = initial.active_tab_id.clone().unwrap();
    database.create_chat(&layout(initial)).unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(chat.clone()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id,
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let archive = sage_domain::chat::ChatLifecycleRequest {
        project_id: project.id.clone(),
        chat_id: chat,
        current_layout: layout(database.bootstrap_snapshot().unwrap()),
    };
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let (entered, capturing) = tokio::sync::oneshot::channel();
    let (archived_tx, archived_rx) = tokio::sync::oneshot::channel();
    let intent = ClientIntentId::new();
    let capture = mark_before_prompt_with(
        &state,
        transition,
        &intent,
        &session.session_id,
        |_| None,
        |_| async move {
            entered.send(()).unwrap();
            archived_rx.await.unwrap();
            turn_workspace::BaselineCapture::Unsupported
        },
    );
    let archive = async {
        capturing.await.unwrap();
        let archived = crate::commands::chat::archive::archive_chat_inner(&state, archive, 0).await;
        archived_tx.send(()).unwrap();
        archived
    };
    let ((), archived) = tokio::join!(capture, archive);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while turn_workspace::is_background_capture_active(session.session_id.as_str(), intent.as_str())
    {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(archived.committed, "{:?}", archived.recovery_error);
    assert_eq!(workspace_marks(&state), 1, "the capture saved its mark");

    let relocked = relock_after_capture(
        &state,
        &project_id,
        ProjectGeneration::ZERO,
        &session.session_id,
        &intent,
    )
    .await
    .err();
    assert!(
        matches!(
            relocked,
            Some(AcpIpcError::Conflict {
                resource: sage_acp_service::ipc::AcpConflictResource::ProjectGeneration,
                ..
            })
        ),
        "the send must fail as stale"
    );
    assert_eq!(
        workspace_marks(&state),
        0,
        "the stale send forgets its mark"
    );
    let turns: i64 = state
        .database
        .connection()
        .query_row("SELECT COUNT(*) FROM turns", [], |row| row.get(0))
        .unwrap();
    assert_eq!(turns, 0, "no Turn was created");
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn read_only_and_plan_turns_never_claim_untracked_workspace_edits() {
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!("sage-readonly-turn-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let connection = database.connection();
    connection
        .execute(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
             VALUES(?1,?2,?3,1,'running',1)",
            rusqlite::params![project_id.as_str(), chat_id.as_str(), session.session_id.as_str()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('turn-1',?1,?2,?3,1,0,'intent-1','completed','correlated',1,2,2)",
            rusqlite::params![project_id.as_str(), chat_id.as_str(), session.session_id.as_str()],
        )
        .unwrap();
    let insert_item = |id: &str,
                       ordinal: i64,
                       kind: &str,
                       tool_state: Option<&str>,
                       payload: &str| {
        let digest = "0".repeat(64);
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,'turn-1',1,?5,'primary',NULL,?6,'completed',?7,NULL,?8,?9,?10,1,1,2,2)",
                rusqlite::params![
                    id,
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    ordinal,
                    kind,
                    tool_state,
                    payload,
                    payload.len() as i64,
                    digest
                ],
            )
            .unwrap();
    };
    insert_item(
        "item-read",
        0,
        "toolCall",
        Some("completed"),
        r#"{"kind":"toolCall","payload":{"category":"read","title":"Read file"}}"#,
    );
    insert_item(
        "item-think",
        1,
        "toolCall",
        Some("completed"),
        r#"{"kind":"toolCall","payload":{"category":"think","title":"Drafted plan"}}"#,
    );
    insert_item(
        "item-readonly-shell",
        2,
        "toolCall",
        Some("completed"),
        r#"{"kind":"toolCall","payload":{"category":"execute","title":"Run command","presentation":{"summary":"git ls-files | wc -l"}}}"#,
    );
    assert!(
        !turn_may_have_untracked_workspace_edits(
            &connection,
            project_id.as_str(),
            chat_id.as_str(),
            session.session_id.as_str(),
            "turn-1",
        )
        .unwrap()
    );
    insert_item(
        "item-exec",
        3,
        "toolCall",
        Some("completed"),
        r#"{"kind":"toolCall","payload":{"category":"execute","title":"Run command","presentation":{"summary":"echo hi > out.txt"}}}"#,
    );
    assert!(
        turn_may_have_untracked_workspace_edits(
            &connection,
            project_id.as_str(),
            chat_id.as_str(),
            session.session_id.as_str(),
            "turn-1",
        )
        .unwrap()
    );
    drop(connection);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn send_never_awaits_uncached_baseline_capture_and_cancels_only_unprepared_on_forget() {
    let root = std::env::temp_dir().join(format!("sage-send-bg-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let started = std::time::Instant::now();
    mark_before_prompt_with(
        &state,
        transition,
        &intent,
        &session.session_id,
        |_| None,
        |_| async move {
            let _ = release_rx.await;
            turn_workspace::BaselineCapture::Failed
        },
    )
    .await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(200),
        "mark_before_prompt must return immediately without awaiting uncached git capture"
    );
    assert_eq!(workspace_marks(&state), 1);
    let baseline_before_release: Option<String> = state
        .database
        .connection()
        .query_row(
            "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
            rusqlite::params![session.session_id.as_str(), intent.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        baseline_before_release.as_deref(),
        Some(turn_workspace::PENDING_BASELINE_JSON)
    );
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let saved: Option<String> = state
            .database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![session.session_id.as_str(), intent.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        if saved.as_deref() == Some(turn_workspace::FAILED_BASELINE_JSON) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "background baseline capture should publish asynchronously"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    forget_unprepared(&state, &session.session_id, &intent);
    assert_eq!(workspace_marks(&state), 0);

    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let cancelled_intent = ClientIntentId::new();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &state,
        transition,
        &cancelled_intent,
        &session.session_id,
        |_| None,
        |_| async move {
            let _ = cancel_rx.await;
            turn_workspace::BaselineCapture::Failed
        },
    )
    .await;
    forget_unprepared(&state, &session.session_id, &cancelled_intent);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !cancel_tx.is_closed() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        cancel_tx.is_closed(),
        "forget_unprepared must cancel and drop in-flight background baseline capture when unprepared"
    );
    assert_eq!(workspace_marks(&state), 0);

    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let prepared_intent = ClientIntentId::new();
    let (keep_tx, keep_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &state,
        transition,
        &prepared_intent,
        &session.session_id,
        |_| None,
        |_| async move {
            let _ = keep_rx.await;
            turn_workspace::BaselineCapture::Unsupported
        },
    )
    .await;
    {
        let connection = state.database.connection();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                rusqlite::params![project_id.as_str(), chat_id.as_str(), session.session_id.as_str()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
                 VALUES('turn-prepared',?1,?2,?3,1,0,?4,'running','correlated',1,1,NULL)",
                rusqlite::params![
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    prepared_intent.as_str()
                ],
            )
            .unwrap();
    }
    forget_unprepared(&state, &session.session_id, &prepared_intent);
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !keep_tx.is_closed(),
        "forget_unprepared must not cancel background capture when a turns row already exists"
    );
    assert_eq!(workspace_marks(&state), 1);
    keep_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let saved: Option<String> = state
            .database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![session.session_id.as_str(), prepared_intent.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        if saved.is_none() {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_completing_while_background_baseline_in_flight_settles_incomplete_and_cancels_task() {
    let root = std::env::temp_dir().join(format!("sage-inflight-settle-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let canonical = root.canonicalize().unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&canonical).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &state,
        transition,
        &intent,
        &session.session_id,
        |_| None,
        |_| async move {
            let _ = release_rx.await;
            turn_workspace::BaselineCapture::Unsupported
        },
    )
    .await;
    let turn_id = sage_acp_protocol::contract::SageTurnId::parse("turn-inflight").unwrap();
    {
        let connection = state.database.connection();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                rusqlite::params![project_id.as_str(), chat_id.as_str(), session.session_id.as_str()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,1,0,?5,'running','correlated',1,1,NULL)",
                rusqlite::params![
                    turn_id.as_str(),
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    intent.as_str()
                ],
            )
            .unwrap();
        let shell_payload = r#"{"kind":"toolCall","payload":{"category":"execute","title":"Run command","presentation":{"summary":"echo hi > created.txt"}}}"#;
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES('item-shell',?1,?2,?3,?4,1,0,'primary',NULL,'toolCall','completed','completed',NULL,?5,?6,?7,1,1,2,2)",
                rusqlite::params![
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    turn_id.as_str(),
                    shell_payload,
                    shell_payload.len() as i64,
                    "0".repeat(64)
                ],
            )
            .unwrap();
    }
    let mutation = sage_acp_store::store::StoreMutation::ObserveSend {
        command: sage_acp_store::store::TurnMutationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session.session_id.clone(),
            turn_id: turn_id.clone(),
            runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch::new(1).unwrap(),
            expected_revision: sage_acp_protocol::contract::EntityRevision::ZERO,
            now_millis: 2,
        },
        observation: sage_acp_store::store::SendObservation::ProcessLost,
        terminal_reason: None,
    };
    turn_workspace::prepare_terminal(
        &state.database,
        &[mutation],
        std::time::Duration::from_secs(2),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !release_tx.is_closed() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        release_tx.is_closed(),
        "prepare_terminal must cancel orphaned in-flight background baseline capture"
    );
    {
        let mut connection = state.database.write_connection().unwrap();
        let tx = connection.transaction().unwrap();
        tx.execute(
            "UPDATE turns SET state='interrupted',terminal_at=2 WHERE id=?1",
            [turn_id.as_str()],
        )
        .unwrap();
        sage_acp_store::store::workspace_settle::settle_terminal(&tx, session.session_id.as_str())
            .unwrap();
        tx.commit().unwrap();
    }
    let response = get_acp_turn_workspace_changes_inner(
        &state,
        TurnWorkspaceChangesRequest {
            project_id,
            project_generation: ProjectGeneration::ZERO,
            chat_id,
            turn_id,
        },
    )
    .await
    .unwrap();
    assert!(!response.tracked);
    assert!(
        response.truncated,
        "in-flight baseline at turn completion must fail closed as incomplete, never untracked"
    );
    assert!(response.changes.is_empty());
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_activity_before_background_baseline_finishes_refuses_tainted_baseline() {
    let root = std::env::temp_dir().join(format!("sage-tainted-bg-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        assert!(
            sage_git::process::fixture_git()
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("base.txt"), "base").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-q",
        "-m",
        "Initial",
    ]);
    let canonical = root.canonicalize().unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&canonical).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let repo_for_capture = canonical.clone();
    mark_before_prompt_with(
        &state,
        transition,
        &intent,
        &session.session_id,
        |_| None,
        |_| async move {
            let _ = release_rx.await;
            turn_workspace::capture_uncached_baseline(&repo_for_capture).await
        },
    )
    .await;
    let turn_id = sage_acp_protocol::contract::SageTurnId::parse("turn-tainted").unwrap();
    {
        let connection = state.database.connection();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                rusqlite::params![project_id.as_str(), chat_id.as_str(), session.session_id.as_str()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,1,0,?5,'running','correlated',1,1,NULL)",
                rusqlite::params![
                    turn_id.as_str(),
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    intent.as_str()
                ],
            )
            .unwrap();
        let shell_payload = r#"{"kind":"toolCall","payload":{"category":"execute","title":"Run command","presentation":{"summary":"echo early > post-edit.txt"}}}"#;
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES('item-early-edit',?1,?2,?3,?4,1,0,'primary',NULL,'toolCall','completed','completed',NULL,?5,?6,?7,1,1,2,2)",
                rusqlite::params![
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    turn_id.as_str(),
                    shell_payload,
                    shell_payload.len() as i64,
                    "0".repeat(64)
                ],
            )
            .unwrap();
    }
    std::fs::write(canonical.join("post-edit.txt"), "edited before baseline").unwrap();
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let saved = loop {
        let json: Option<String> = state
            .database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![session.session_id.as_str(), intent.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        if json.as_deref() != Some(turn_workspace::PENDING_BASELINE_JSON) {
            break json;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        saved.as_deref(),
        Some(turn_workspace::FAILED_BASELINE_JSON),
        "late baseline capture after tool activity must be refused, not stored as clean baseline"
    );
    let mutation = sage_acp_store::store::StoreMutation::ObserveSend {
        command: sage_acp_store::store::TurnMutationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session.session_id.clone(),
            turn_id: turn_id.clone(),
            runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch::new(1).unwrap(),
            expected_revision: sage_acp_protocol::contract::EntityRevision::ZERO,
            now_millis: 2,
        },
        observation: sage_acp_store::store::SendObservation::ProcessLost,
        terminal_reason: None,
    };
    turn_workspace::prepare_terminal(
        &state.database,
        &[mutation],
        std::time::Duration::from_secs(2),
    )
    .unwrap();
    {
        let mut connection = state.database.write_connection().unwrap();
        let tx = connection.transaction().unwrap();
        tx.execute(
            "UPDATE turns SET state='interrupted',terminal_at=2 WHERE id=?1",
            [turn_id.as_str()],
        )
        .unwrap();
        sage_acp_store::store::workspace_settle::settle_terminal(&tx, session.session_id.as_str())
            .unwrap();
        tx.commit().unwrap();
    }
    let response = get_acp_turn_workspace_changes_inner(
        &state,
        TurnWorkspaceChangesRequest {
            project_id,
            project_generation: ProjectGeneration::ZERO,
            chat_id,
            turn_id,
        },
    )
    .await
    .unwrap();
    assert!(!response.tracked);
    assert!(
        response.truncated,
        "tainted baseline must settle as incomplete, never silent tracked=true with empty changes"
    );
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn dirty_41_file_repo_returns_identical_this_turn_and_turn_card_file_list() {
    let root = std::env::temp_dir().join(format!("sage-41-files-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        assert!(
            sage_git::process::fixture_git()
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("base.txt"), "base").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-q",
        "-m",
        "Initial",
    ]);
    for index in 0..40 {
        std::fs::write(root.join(format!("preexisting-{index:02}.txt")), "dirty").unwrap();
    }
    let canonical = root.canonicalize().unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&canonical).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(&project.id).unwrap();
    let chat_id = SageChatId::parse(snapshot.active_tab_id.unwrap()).unwrap();
    let session = start_session(
        &mut database.connection(),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "simulator").unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        },
    )
    .unwrap();
    let state = AppState::new(database);
    let transition = state
        .lock_active_project(&project_id, ProjectGeneration::ZERO)
        .await
        .unwrap();
    let intent = ClientIntentId::new();
    mark_before_prompt(&state, transition, &intent, &session.session_id).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let baseline: turn_workspace::WorkspaceMark = loop {
        let json: Option<String> = state
            .database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![session.session_id.as_str(), intent.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        if let Some(json) = json
            && json != turn_workspace::PENDING_BASELINE_JSON
        {
            assert_ne!(json, turn_workspace::FAILED_BASELINE_JSON);
            break serde_json::from_str(&json).unwrap();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "uncached background git baseline capture did not finish"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    std::fs::write(canonical.join("edited-in-turn.txt"), "turn edit").unwrap();
    let after = turn_workspace::capture_after(&canonical, &baseline)
        .await
        .expect("capture after turn edit");
    let diff = turn_workspace::diff_marks(&baseline, &after);
    assert!(diff.tracked);
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].relative_path, "edited-in-turn.txt");
    let diff_json = serde_json::to_string(&diff).unwrap();
    let turn_id = sage_acp_protocol::contract::SageTurnId::parse("turn-41").unwrap();
    {
        let connection = state.database.connection();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                rusqlite::params![
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,1,0,?5,'completed','correlated',1,2,2)",
                rusqlite::params![
                    turn_id.as_str(),
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    intent.as_str()
                ],
            )
            .unwrap();
        let shell_payload = r#"{"kind":"toolCall","payload":{"category":"execute","title":"Run command","presentation":{"summary":"echo turn edit > edited-in-turn.txt"}}}"#;
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES('item-shell',?1,?2,?3,?4,1,0,'primary',NULL,'toolCall','completed','completed',NULL,?5,?6,?7,1,1,2,2)",
                rusqlite::params![
                    project_id.as_str(),
                    chat_id.as_str(),
                    session.session_id.as_str(),
                    turn_id.as_str(),
                    shell_payload,
                    shell_payload.len() as i64,
                    "0".repeat(64)
                ],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE acp_turn_workspace_changes SET baseline_json=NULL,result_json=?3 WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![session.session_id.as_str(), intent.as_str(), diff_json],
            )
            .unwrap();
    }
    let this_turn_summary = get_acp_turn_workspace_changes_inner(
        &state,
        TurnWorkspaceChangesRequest {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: chat_id.clone(),
            turn_id: turn_id.clone(),
        },
    )
    .await
    .unwrap();
    let turn_edit_card = get_acp_turn_workspace_changes_inner(
        &state,
        TurnWorkspaceChangesRequest {
            project_id,
            project_generation: ProjectGeneration::ZERO,
            chat_id,
            turn_id,
        },
    )
    .await
    .unwrap();
    assert_eq!(this_turn_summary, turn_edit_card);
    assert!(this_turn_summary.tracked);
    assert!(!this_turn_summary.truncated);
    assert_eq!(this_turn_summary.changes.len(), 1);
    assert_eq!(
        this_turn_summary.changes[0].relative_path,
        "edited-in-turn.txt"
    );
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

fn turn_may_have_untracked_workspace_edits(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<bool, sage_acp_store::store::StoreError> {
    let inputs = sage_acp_store::store::workspace_queries::turn_edit_scope_inputs(
        connection, project_id, chat_id, session_id, turn_id,
    )?;
    Ok(turn_workspace::classify_edit_scope(inputs) != turn_workspace::TurnUntrackedEditScope::None)
}
