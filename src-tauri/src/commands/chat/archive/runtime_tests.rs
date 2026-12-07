use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_protocol::{
    contract::{ClientIntentId, RuntimeEpoch, SageChatId, SageProjectId},
    intent::BindingId,
    scheduler::RuntimeOwner,
};
use sage_acp_service::test_support::runtime::*;
use sage_acp_store::store::commands::PrepareTurnStore;
use sage_workbench_store::chat::archive::ChatArchiveStore;
use sage_workbench_store::chat::archive::delete::ArchivedChatDeleteStore;
use sage_workbench_store::chat::lifecycle::create::ChatCreateStore;
use sage_workbench_store::project_registry::ProjectRegistryStore;
use sage_workbench_store::project_registry::create::ProjectCreateStore;
use sage_workbench_store::side_chat_storage::SideChatStore;

fn app_with_idle_runtime(
    label: &str,
) -> (crate::state::AppState, RuntimeOwner, std::path::PathBuf) {
    app_with_runtime(label, true)
}

fn app_with_runtime(
    label: &str,
    parkable: bool,
) -> (crate::state::AppState, RuntimeOwner, std::path::PathBuf) {
    app_with_engine(label, parkable, TestRuntime::default())
}

fn app_with_engine(
    label: &str,
    parkable: bool,
    engine: TestRuntime,
) -> (crate::state::AppState, RuntimeOwner, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("sage-archive-runtime-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(&root.join("sage.db")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let bootstrap = database.bootstrap_snapshot().unwrap();
    let chat = bootstrap.active_tab_id.clone().unwrap();
    database
        .create_chat(&layout_of(&project.id, bootstrap))
        .unwrap();
    let state = crate::state::AppState::new(database);
    let owner = tauri::async_runtime::block_on(seat_ready_session(
        &state.acp,
        SageProjectId::parse(project.id).unwrap(),
        SageChatId::parse(chat).unwrap(),
        label,
    ));
    let host = Arc::new(
        if parkable {
            sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
                engine,
                Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
            )
        } else {
            sage_acp_runtime::RuntimeHost::start(engine)
        }
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    state.acp.install_runtime_for_test(owner.clone(), host);
    (state, owner, root)
}

#[test]
fn delete_refuses_a_park_that_cannot_settle_at_once_without_retrying() {
    let (state, owner, root) = app_with_runtime("unsettled-park", false);
    state
        .database
        .archive_chat(&archive_request(&state, &owner))
        .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let refused = runtime.block_on(crate::commands::chat::archive::delete_chat_inner(
        &state,
        delete_request(&owner),
        0,
    ));
    assert!(!refused.committed);
    assert_eq!(
        refused.recovery_error.as_deref(),
        Some("This Chat's agent is still shutting down; try deleting it again")
    );
    assert_eq!(
        state.acp.lane_busy_refusals_for_test(),
        0,
        "an unsettled park is not a busy lane"
    );
    assert!(state.acp.holds_lane_for_test(&owner), "the Chat is kept");
    let _ = state.acp.shutdown_blocking();
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

fn layout_of(
    project: &str,
    snapshot: sage_domain::project::BootstrapSnapshot,
) -> sage_domain::chat::ProjectLayoutRequest {
    sage_domain::chat::ProjectLayoutRequest {
        project_id: project.to_owned(),
        tabs: snapshot.tabs,
        active_tab_id: snapshot.active_tab_id,
        selected_root_id: snapshot.selected_root_id,
        selected_resource: snapshot.selected_resource,
    }
}

fn archive_request(
    state: &crate::state::AppState,
    owner: &RuntimeOwner,
) -> sage_domain::chat::ChatLifecycleRequest {
    sage_domain::chat::ChatLifecycleRequest {
        project_id: owner.project_id.as_str().to_owned(),
        chat_id: owner.chat_id.as_str().to_owned(),
        current_layout: layout_of(
            owner.project_id.as_str(),
            state.database.bootstrap_snapshot().unwrap(),
        ),
    }
}

fn delete_request(owner: &RuntimeOwner) -> sage_domain::chat::ChatDeleteRequest {
    sage_domain::chat::ChatDeleteRequest {
        project_id: owner.project_id.as_str().to_owned(),
        chat_id: owner.chat_id.as_str().to_owned(),
    }
}

fn live_epochs(state: &crate::state::AppState, owner: &RuntimeOwner) -> i64 {
    state
        .database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM session_runtime_epochs WHERE chat_id=?1
               AND state IN ('starting','running','terminating')",
            [owner.chat_id.as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

fn assert_archived_refusal(outcome: Result<(), sage_acp_service::ipc::AcpIpcError>) {
    assert!(
        matches!(
            &outcome,
            Err(sage_acp_service::ipc::AcpIpcError::InvalidRequest { message })
                if message.as_str() == "This Chat is archived. Restore it to continue."
        ),
        "{outcome:?}"
    );
}

fn finish_app(state: crate::state::AppState, root: std::path::PathBuf) {
    state.acp.shutdown_blocking().unwrap();
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn archiving_a_chat_after_its_turn_parks_its_runtime_and_it_then_deletes() {
    let (state, owner, root) = app_with_idle_runtime("archive-command");
    assert_eq!(live_epochs(&state, &owner), 1);
    let runtime = tokio::runtime::Runtime::new().unwrap();

    let archived = runtime.block_on(crate::commands::chat::archive::archive_chat_inner(
        &state,
        archive_request(&state, &owner),
        0,
    ));
    assert!(archived.committed, "{:?}", archived.recovery_error);
    assert_eq!(
        live_epochs(&state, &owner),
        1,
        "archive answers before its runtime is released"
    );
    runtime.block_on(crate::commands::chat::archive::release_archived_runtime(
        &state,
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
    ));
    assert_eq!(
        live_epochs(&state, &owner),
        0,
        "an archived Chat holds no runtime"
    );
    assert!(!state.acp.holds_lane_for_test(&owner));

    let revision = state
        .acp
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    let generation =
        sage_acp_protocol::contract::ProjectGeneration::new(archived.transition_epoch).unwrap();
    let started = runtime.block_on(crate::commands::acp::start_acp_session_inner(
        &state,
        sage_acp_service::ipc::StartAcpSessionRequest {
            project_id: owner.project_id.clone(),
            project_generation: generation,
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", "archive-command-recovery").unwrap(),
            model_id: None,
            effort: None,
            replace_head: false,
            carry_context: true,
        },
    ));
    assert_archived_refusal(started.map(|_| ()));
    let activated = runtime.block_on(crate::commands::acp::activate_acp_session_inner(
        &state,
        sage_acp_service::ipc::ActivateAcpSessionRequest {
            project_id: owner.project_id.clone(),
            project_generation: generation,
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(owner.runtime_epoch.get() + 1).unwrap(),
        },
    ));
    assert_archived_refusal(activated.map(|_| ()));
    assert_eq!(live_epochs(&state, &owner), 0);

    let deleted = runtime.block_on(crate::commands::chat::archive::delete_chat_inner(
        &state,
        delete_request(&owner),
        archived.transition_epoch,
    ));
    assert!(deleted.committed, "{:?}", deleted.recovery_error);
    finish_app(state, root);
}

#[test]
fn delete_waits_for_a_background_release_still_parking_the_runtime() {
    let (state, owner, root) = app_with_idle_runtime("delete-during-release");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let archived = runtime.block_on(crate::commands::chat::archive::archive_chat_inner(
        &state,
        archive_request(&state, &owner),
        0,
    ));
    assert!(archived.committed, "{:?}", archived.recovery_error);
    state.acp.hold_lane_until_busy_for_test(&owner);
    let deleted = runtime.block_on(crate::commands::chat::archive::delete_chat_inner(
        &state,
        delete_request(&owner),
        archived.transition_epoch,
    ));
    assert_eq!(
        state.acp.lane_busy_refusals_for_test(),
        1,
        "delete waited out the held lane"
    );
    assert!(deleted.committed, "{:?}", deleted.recovery_error);
    assert!(!state.acp.holds_lane_for_test(&owner));
    assert_eq!(live_epochs(&state, &owner), 0);
    finish_app(state, root);
}

#[test]
fn delete_waits_for_the_harness_to_answer_a_control_then_releases_the_runtime() {
    let pending = Arc::new(Mutex::new(None));
    let engine = TestRuntime {
        pending_native: Some(Arc::clone(&pending)),
        ..TestRuntime::default()
    };
    let (state, owner, root) = app_with_engine("delete-during-control", true, engine);
    state
        .database
        .archive_chat(&archive_request(&state, &owner))
        .unwrap();
    let host = state.acp.host_for_test(&owner).unwrap();
    let control = {
        let owner = owner.clone();
        std::thread::spawn(move || {
            host.native_rpc(sage_acp_core::goal::NativeRpcIntent {
                owner,
                request: sage_acp_core::goal::NativeRpcRequest::UsageRead,
            })
        })
    };
    let started = Instant::now();
    while pending.lock().unwrap().is_none() {
        assert!(started.elapsed() < Duration::from_secs(1));
        std::thread::yield_now();
    }
    let state = Arc::new(state);
    let deleting = {
        let state = Arc::clone(&state);
        let owner = owner.clone();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(
                crate::commands::chat::archive::delete_chat_inner(
                    &state,
                    delete_request(&owner),
                    0,
                ),
            )
        })
    };
    while state.acp.control_running_refusals_for_test() == 0 {
        assert!(started.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    }
    let answer = pending.lock().unwrap().take().unwrap();
    answer.complete(Ok(sage_acp_core::goal::NativeRpcReply::UsageRead));
    assert!(control.join().unwrap().is_ok());
    let deleted = deleting.join().unwrap();
    assert!(deleted.committed, "{:?}", deleted.recovery_error);
    assert!(!state.acp.holds_lane_for_test(&owner));
    let state = Arc::into_inner(state).expect("the delete let go of the app");
    finish_app(state, root);
}

#[test]
fn deleting_an_archived_chat_releases_a_runtime_it_still_holds() {
    let (state, owner, root) = app_with_idle_runtime("delete-command");
    state
        .database
        .archive_chat(&archive_request(&state, &owner))
        .unwrap();
    assert_eq!(live_epochs(&state, &owner), 1);
    let runtime = tokio::runtime::Runtime::new().unwrap();

    let deleted = runtime.block_on(crate::commands::chat::archive::delete_chat_inner(
        &state,
        delete_request(&owner),
        0,
    ));
    assert!(deleted.committed, "{:?}", deleted.recovery_error);
    assert!(!state.acp.holds_lane_for_test(&owner));
    finish_app(state, root);
}

#[test]
fn archive_refuses_a_running_turn_and_an_archived_chat_takes_no_prompt() {
    let (state, owner, root) = app_with_idle_runtime("archive-refusal");
    let mut prompt = prepare_turn(&owner);
    prompt.expected_projection_revision = state
        .acp
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    state.database.acp_prepare_turn(prompt).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();

    let refused = runtime.block_on(crate::commands::chat::archive::archive_chat_inner(
        &state,
        archive_request(&state, &owner),
        0,
    ));
    assert!(!refused.committed);
    assert_eq!(
        refused.recovery_error.as_deref(),
        Some("Stop this Chat's running turn before archiving it")
    );
    assert_eq!(
        live_epochs(&state, &owner),
        1,
        "a refused archive keeps the runtime"
    );

    finish_app(state, root);

    let (state, owner, root) = app_with_idle_runtime("archived-prompt");
    state
        .database
        .archive_chat(&archive_request(&state, &owner))
        .unwrap();
    let page = state
        .acp
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap();
    let refused = runtime.block_on(crate::commands::acp::send_acp_turn_inner(
        &state,
        sage_acp_service::ipc::SendAcpTurnRequest::Session {
            project_id: owner.project_id.clone(),
            project_generation: sage_acp_protocol::contract::ProjectGeneration::ZERO,
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            prompt: sage_acp_service::transcript_quote::Prompt::new("prompt", "archived").unwrap(),
            attached_context: Default::default(),
            staged: None,
        },
    ));
    let failure = refused.expect_err("an archived Chat takes no prompt");
    assert_eq!(
        failure.prompt_dispatch,
        sage_acp_service::ipc::PromptDispatch::NotStarted
    );
    assert!(
        matches!(
            &failure.failure,
            sage_acp_service::ipc::AcpIpcError::InvalidRequest { message }
                if message.as_str() == "This Chat is archived. Restore it to continue."
        ),
        "{:?}",
        failure.failure
    );
    assert!(
        state
            .acp
            .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
            .unwrap()
            .turns
            .as_slice()
            .is_empty(),
        "the refused prompt minted no Turn"
    );
    finish_app(state, root);
}

#[test]
fn temporary_disposal_retries_supervisor_shutdown_without_protocol_close() {
    let (service, owner) = tauri::async_runtime::block_on(ready_runtime_fixture("side-disposal"));
    let attempts = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(RetryingShutdownRecovery {
                attempts: Arc::clone(&attempts),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    let mut command = prepare_turn(&owner);
    command.expected_projection_revision = service
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    service.database().acp_prepare_turn(command).unwrap();
    assert!(
        service
            .dispose_temporary_runtime(&owner.project_id, &owner.chat_id)
            .is_err()
    );
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    service
        .dispose_temporary_runtime(&owner.project_id, &owner.chat_id)
        .unwrap();
    assert_eq!(attempts.load(Ordering::Acquire), 2);
    assert!(!service.lane_active_for_test(0));
    assert_recovered_runtime_is_cold(&service, &owner);
    let page = service
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap();
    assert_eq!(page.turns.as_slice().len(), 1);
    assert!(matches!(
        page.turns.as_slice()[0].state,
        sage_acp_protocol::lifecycle::TurnState::Interrupted
            | sage_acp_protocol::lifecycle::TurnState::Cancelled
    ));
    service
        .database()
        .remove_side_chat(owner.project_id.as_str(), owner.chat_id.as_str())
        .unwrap();
    let usage: (i64, i64, i64, i64) = service.database().connection().query_row(
        "SELECT session_count,turn_count,item_count,fact_count FROM acp_store_usage WHERE singleton=1",
        [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
    ).unwrap();
    assert_eq!(usage, (0, 0, 0, 0));
    assert!(
        service
            .database()
            .project_list()
            .unwrap()
            .iter()
            .all(|project| project
                .rail_chats
                .iter()
                .all(|chat| chat.id != owner.chat_id.as_str()))
    );
    service.shutdown_blocking().unwrap();
}

#[test]
fn releasing_a_chat_parks_only_its_idle_runtime_and_frees_the_lane() {
    let (service, owner) = tauri::async_runtime::block_on(ready_runtime_fixture("release-chat"));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    let other = SageChatId::parse("chat-other").unwrap();

    assert_eq!(
        service.release_chat_runtime(
            &owner.project_id,
            &other,
            sage_acp_service::service::explicit_close_deadline(),
            || true
        ),
        Ok(())
    );
    assert!(service.lane_active_for_test(0));

    let layout = |snapshot: sage_domain::project::BootstrapSnapshot| {
        sage_domain::chat::ProjectLayoutRequest {
            project_id: owner.project_id.as_str().to_owned(),
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_root_id: snapshot.selected_root_id,
            selected_resource: snapshot.selected_resource,
        }
    };
    service
        .database()
        .create_chat(&layout(service.database().bootstrap_snapshot().unwrap()))
        .unwrap();
    service
        .database()
        .archive_chat(&sage_domain::chat::ChatLifecycleRequest {
            project_id: owner.project_id.as_str().to_owned(),
            chat_id: owner.chat_id.as_str().to_owned(),
            current_layout: layout(service.database().bootstrap_snapshot().unwrap()),
        })
        .unwrap();
    let delete = sage_domain::chat::ChatDeleteRequest {
        project_id: owner.project_id.as_str().to_owned(),
        chat_id: owner.chat_id.as_str().to_owned(),
    };
    let refused = service
        .database()
        .delete_archived_chat(&delete)
        .unwrap_err();
    assert!(
        refused.public_message().contains("shutting down"),
        "{refused}"
    );

    assert_eq!(
        service.release_chat_runtime(
            &owner.project_id,
            &owner.chat_id,
            sage_acp_service::service::explicit_close_deadline(),
            || false,
        ),
        Ok(())
    );
    assert!(service.lane_active_for_test(0));
    service.release_lane_activation_for_test(&owner);

    assert_eq!(
        service.release_chat_runtime(
            &owner.project_id,
            &owner.chat_id,
            sage_acp_service::service::explicit_close_deadline(),
            || true
        ),
        Ok(())
    );
    assert!(!service.lane_active_for_test(0));
    assert!(service.lane_recovery_empty_for_test(0));
    assert!(!service.holds_lane_for_test(&owner));
    let live: bool = service
        .database()
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_runtime_epochs WHERE chat_id=?1
               AND state IN ('starting','running','terminating'))",
            [owner.chat_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!live, "the parked runtime epoch is no longer live");
    assert_eq!(
        service.release_chat_runtime(
            &owner.project_id,
            &owner.chat_id,
            sage_acp_service::service::explicit_close_deadline(),
            || true
        ),
        Ok(())
    );
    service.database().delete_archived_chat(&delete).unwrap();
    assert!(
        service
            .database()
            .bootstrap_snapshot()
            .unwrap()
            .archived_chats
            .is_empty()
    );
    service.shutdown_blocking().unwrap();
}
