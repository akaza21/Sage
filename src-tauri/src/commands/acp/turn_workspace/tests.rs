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

struct BackgroundTurnFixture {
    _root: sage_test_support::TestTempDir,
    canonical: std::path::PathBuf,
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: sage_acp_protocol::contract::SageAgentSessionId,
    state: AppState,
}

impl BackgroundTurnFixture {
    fn new(prefix: &str, init_git: bool, preexisting_dirty_files: usize) -> Self {
        let root = sage_test_support::TestTempDir::new(prefix);
        if init_git {
            let git = |args: &[&str]| {
                assert!(
                    sage_git::process::fixture_git()
                        .args(args)
                        .current_dir(root.path())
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
            for index in 0..preexisting_dirty_files {
                std::fs::write(root.join(format!("preexisting-{index:02}.txt")), "dirty").unwrap();
            }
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
        Self {
            _root: root,
            canonical,
            project_id,
            chat_id,
            session_id: session.session_id,
            state: AppState::new(database),
        }
    }

    async fn lock_project(&self) -> crate::state::ActiveProjectContext<'_> {
        self.state
            .lock_active_project(&self.project_id, ProjectGeneration::ZERO)
            .await
            .unwrap()
    }

    fn baseline_json(&self, intent: &ClientIntentId) -> Option<String> {
        self.state
            .database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2",
                rusqlite::params![self.session_id.as_str(), intent.as_str()],
                |row| row.get(0),
            )
            .unwrap()
    }

    async fn wait_baseline(
        &self,
        intent: &ClientIntentId,
        timeout: std::time::Duration,
        poll_ms: u64,
        msg: &str,
        predicate: impl Fn(Option<&str>) -> bool,
    ) -> Option<String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let saved = self.baseline_json(intent);
            if predicate(saved.as_deref()) {
                return saved;
            }
            assert!(std::time::Instant::now() < deadline, "{msg}");
            tokio::time::sleep(std::time::Duration::from_millis(poll_ms)).await;
        }
    }

    fn insert_turn(
        &self,
        turn_id: &str,
        intent: &ClientIntentId,
        turn_state: &str,
        terminal_at: Option<i64>,
        shell_item: Option<(&str, &str)>,
    ) -> sage_acp_protocol::contract::SageTurnId {
        let parsed = sage_acp_protocol::contract::SageTurnId::parse(turn_id).unwrap();
        let connection = self.state.database.connection();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                rusqlite::params![
                    self.project_id.as_str(),
                    self.chat_id.as_str(),
                    self.session_id.as_str()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,1,0,?5,?6,'correlated',1,?7,?8)",
                rusqlite::params![
                    parsed.as_str(),
                    self.project_id.as_str(),
                    self.chat_id.as_str(),
                    self.session_id.as_str(),
                    intent.as_str(),
                    turn_state,
                    terminal_at.unwrap_or(1),
                    terminal_at
                ],
            )
            .unwrap();
        if let Some((item_id, summary)) = shell_item {
            let payload = format!(
                r#"{{"kind":"toolCall","payload":{{"category":"execute","title":"Run command","presentation":{{"summary":"{summary}"}}}}}}"#
            );
            connection
                .execute(
                    "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                     VALUES(?1,?2,?3,?4,?5,1,0,'primary',NULL,'toolCall','completed','completed',NULL,?6,?7,?8,1,1,2,2)",
                    rusqlite::params![
                        item_id,
                        self.project_id.as_str(),
                        self.chat_id.as_str(),
                        self.session_id.as_str(),
                        parsed.as_str(),
                        payload,
                        payload.len() as i64,
                        "0".repeat(64)
                    ],
                )
                .unwrap();
        }
        parsed
    }

    fn prepare_terminal_process_lost(&self, turn_id: &sage_acp_protocol::contract::SageTurnId) {
        let mutation = sage_acp_store::store::StoreMutation::ObserveSend {
            command: sage_acp_store::store::TurnMutationCommand {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                session_id: self.session_id.clone(),
                turn_id: turn_id.clone(),
                runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch::new(1).unwrap(),
                expected_revision: sage_acp_protocol::contract::EntityRevision::ZERO,
                now_millis: 2,
            },
            observation: sage_acp_store::store::SendObservation::ProcessLost,
            terminal_reason: None,
        };
        turn_workspace::prepare_terminal(
            &self.state.database,
            &[mutation],
            std::time::Duration::from_secs(2),
        )
        .unwrap();
    }

    fn settle_interrupted(&self, turn_id: &sage_acp_protocol::contract::SageTurnId) {
        let mut connection = self.state.database.write_connection().unwrap();
        let tx = connection.transaction().unwrap();
        tx.execute(
            "UPDATE turns SET state='interrupted',terminal_at=2 WHERE id=?1",
            [turn_id.as_str()],
        )
        .unwrap();
        sage_acp_store::store::workspace_settle::settle_terminal(&tx, self.session_id.as_str())
            .unwrap();
        tx.commit().unwrap();
    }

    async fn turn_changes(
        &self,
        turn_id: &sage_acp_protocol::contract::SageTurnId,
    ) -> TurnWorkspaceChangesResponse {
        get_acp_turn_workspace_changes_inner(
            &self.state,
            TurnWorkspaceChangesRequest {
                project_id: self.project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: self.chat_id.clone(),
                turn_id: turn_id.clone(),
            },
        )
        .await
        .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn send_never_awaits_uncached_baseline_capture_and_cancels_only_unprepared_on_forget() {
    let fixture = BackgroundTurnFixture::new("sage-send-bg", false, 0);
    let transition = fixture.lock_project().await;
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let started = std::time::Instant::now();
    mark_before_prompt_with(
        &fixture.state,
        transition,
        &intent,
        &fixture.session_id,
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
    assert_eq!(workspace_marks(&fixture.state), 1);
    assert_eq!(
        fixture.baseline_json(&intent).as_deref(),
        Some(turn_workspace::PENDING_BASELINE_JSON)
    );
    release_tx.send(()).unwrap();
    fixture
        .wait_baseline(
            &intent,
            std::time::Duration::from_secs(2),
            10,
            "background baseline capture should publish asynchronously",
            |saved| saved == Some(turn_workspace::FAILED_BASELINE_JSON),
        )
        .await;
    forget_unprepared(&fixture.state, &fixture.session_id, &intent);
    assert_eq!(workspace_marks(&fixture.state), 0);

    let transition = fixture.lock_project().await;
    let cancelled_intent = ClientIntentId::new();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &fixture.state,
        transition,
        &cancelled_intent,
        &fixture.session_id,
        |_| None,
        |_| async move {
            let _ = cancel_rx.await;
            turn_workspace::BaselineCapture::Failed
        },
    )
    .await;
    forget_unprepared(&fixture.state, &fixture.session_id, &cancelled_intent);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !cancel_tx.is_closed() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        cancel_tx.is_closed(),
        "forget_unprepared must cancel and drop in-flight background baseline capture when unprepared"
    );
    assert_eq!(workspace_marks(&fixture.state), 0);

    let transition = fixture.lock_project().await;
    let prepared_intent = ClientIntentId::new();
    let (keep_tx, keep_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &fixture.state,
        transition,
        &prepared_intent,
        &fixture.session_id,
        |_| None,
        |_| async move {
            let _ = keep_rx.await;
            turn_workspace::BaselineCapture::Unsupported
        },
    )
    .await;
    fixture.insert_turn("turn-prepared", &prepared_intent, "running", None, None);
    forget_unprepared(&fixture.state, &fixture.session_id, &prepared_intent);
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !keep_tx.is_closed(),
        "forget_unprepared must not cancel background capture when a turns row already exists"
    );
    assert_eq!(workspace_marks(&fixture.state), 1);
    keep_tx.send(()).unwrap();
    fixture
        .wait_baseline(
            &prepared_intent,
            std::time::Duration::from_secs(2),
            10,
            "unsupported baseline capture should clear baseline_json",
            |saved| saved.is_none(),
        )
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turn_completing_while_background_baseline_in_flight_settles_incomplete_and_cancels_task() {
    let fixture = BackgroundTurnFixture::new("sage-inflight-settle", false, 0);
    let transition = fixture.lock_project().await;
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    mark_before_prompt_with(
        &fixture.state,
        transition,
        &intent,
        &fixture.session_id,
        |_| None,
        |_| async move {
            let _ = release_rx.await;
            turn_workspace::BaselineCapture::Unsupported
        },
    )
    .await;
    let turn_id = fixture.insert_turn(
        "turn-inflight",
        &intent,
        "running",
        None,
        Some(("item-shell", "echo hi > created.txt")),
    );
    fixture.prepare_terminal_process_lost(&turn_id);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !release_tx.is_closed() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        release_tx.is_closed(),
        "prepare_terminal must cancel orphaned in-flight background baseline capture"
    );
    fixture.settle_interrupted(&turn_id);
    let response = fixture.turn_changes(&turn_id).await;
    assert!(!response.tracked);
    assert!(
        response.truncated,
        "in-flight baseline at turn completion must fail closed as incomplete, never untracked"
    );
    assert!(response.changes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_activity_before_background_baseline_finishes_refuses_tainted_baseline() {
    let fixture = BackgroundTurnFixture::new("sage-tainted-bg", true, 0);
    let transition = fixture.lock_project().await;
    let intent = ClientIntentId::new();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let repo_for_capture = fixture.canonical.clone();
    mark_before_prompt_with(
        &fixture.state,
        transition,
        &intent,
        &fixture.session_id,
        |_| None,
        |_| async move {
            let _ = release_rx.await;
            turn_workspace::capture_uncached_baseline(&repo_for_capture).await
        },
    )
    .await;
    let turn_id = fixture.insert_turn(
        "turn-tainted",
        &intent,
        "running",
        None,
        Some(("item-early-edit", "echo early > post-edit.txt")),
    );
    std::fs::write(
        fixture.canonical.join("post-edit.txt"),
        "edited before baseline",
    )
    .unwrap();
    release_tx.send(()).unwrap();
    let saved = fixture
        .wait_baseline(
            &intent,
            std::time::Duration::from_secs(5),
            20,
            "late baseline capture should resolve",
            |json| json != Some(turn_workspace::PENDING_BASELINE_JSON),
        )
        .await;
    assert_eq!(
        saved.as_deref(),
        Some(turn_workspace::FAILED_BASELINE_JSON),
        "late baseline capture after tool activity must be refused, not stored as clean baseline"
    );
    fixture.prepare_terminal_process_lost(&turn_id);
    fixture.settle_interrupted(&turn_id);
    let response = fixture.turn_changes(&turn_id).await;
    assert!(!response.tracked);
    assert!(
        response.truncated,
        "tainted baseline must settle as incomplete, never silent tracked=true with empty changes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dirty_41_file_repo_returns_identical_this_turn_and_turn_card_file_list() {
    let fixture = BackgroundTurnFixture::new("sage-41-files", true, 40);
    let transition = fixture.lock_project().await;
    let intent = ClientIntentId::new();
    mark_before_prompt(&fixture.state, transition, &intent, &fixture.session_id).await;
    let json = fixture
        .wait_baseline(
            &intent,
            std::time::Duration::from_secs(5),
            20,
            "uncached background git baseline capture did not finish",
            |json| matches!(json, Some(raw) if raw != turn_workspace::PENDING_BASELINE_JSON),
        )
        .await
        .unwrap();
    assert_ne!(json, turn_workspace::FAILED_BASELINE_JSON);
    let baseline: turn_workspace::WorkspaceMark = serde_json::from_str(&json).unwrap();
    std::fs::write(fixture.canonical.join("edited-in-turn.txt"), "turn edit").unwrap();
    let after = turn_workspace::capture_after(&fixture.canonical, &baseline)
        .await
        .expect("capture after turn edit");
    let diff = turn_workspace::diff_marks(&baseline, &after);
    assert!(diff.tracked);
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].relative_path, "edited-in-turn.txt");
    let diff_json = serde_json::to_string(&diff).unwrap();
    let turn_id = fixture.insert_turn(
        "turn-41",
        &intent,
        "completed",
        Some(2),
        Some(("item-shell", "echo turn edit > edited-in-turn.txt")),
    );
    fixture
        .state
        .database
        .connection()
        .execute(
            "UPDATE acp_turn_workspace_changes SET baseline_json=NULL,result_json=?3 WHERE session_id=?1 AND client_intent_id=?2",
            rusqlite::params![fixture.session_id.as_str(), intent.as_str(), diff_json],
        )
        .unwrap();
    let this_turn_summary = fixture.turn_changes(&turn_id).await;
    let turn_edit_card = fixture.turn_changes(&turn_id).await;
    assert_eq!(this_turn_summary, turn_edit_card);
    assert!(this_turn_summary.tracked);
    assert!(!this_turn_summary.truncated);
    assert_eq!(this_turn_summary.changes.len(), 1);
    assert_eq!(
        this_turn_summary.changes[0].relative_path,
        "edited-in-turn.txt"
    );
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
