mod project_with_chat;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use project_with_chat::ProjectWithChat;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{ChatQueueStore as _, DurableQueuedPrompt, QueuedPromptStatus};
use sage_acp_store::{StartSessionCommand, start_session};
use sage_gpui::runtime::BackendRuntime;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    ChatCreateStore, CreateSubthreadInput, CreateSubthreadOutcome, ProjectRegistryStore,
    SubthreadState, TransitionRequest, WaitReason, WakeMode, WorkbenchStore, WorkspaceMode,
    create_delegated_subthread, transition_subthread_state,
};

fn start_agent_session(
    rt: &BackendRuntime,
    project: &str,
    chat: &str,
    binding: &str,
) -> SageAgentSessionId {
    let page = rt.load_chat_page(project, chat).unwrap();
    let mut conn = rt.database().write_connection().unwrap();
    let command = StartSessionCommand {
        project_id: page.project_id,
        chat_id: page.chat_id,
        expected_projection_revision: page.projection_revision,
        client_intent_id: ClientIntentId::new(),
        binding_id: BindingId::new("bindingId", binding).unwrap(),
        binding_digest: "a".repeat(64),
        harness_version: None,
        model_id: None,
        now_millis: 100,
    };
    start_session(&mut conn, command).unwrap().session_id
}

#[test]
fn a_stricter_access_choice_limits_a_running_turn_at_once() {
    use SessionAccessMode::{Ask, FullAccess, ReadOnly};

    let created = ProjectWithChat::new();
    let (rt, project, chat) = (&created.runtime, &created.project.id, &created.chat);
    let session_id = start_agent_session(rt, project, chat, "claude-code-sdk");
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse(project).unwrap(),
        chat_id: SageChatId::parse(chat).unwrap(),
        session_id: session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let access = || rt.resolve_harness_turn_access(&owner);
    rt.set_chat_access_mode(project, chat, Some("claude-code-sdk"), FullAccess)
        .unwrap();
    assert_eq!(access(), Some((FullAccess, Some("bypassPermissions"))));
    rt.settings()
        .set_chat_access(session_id.as_str(), Ask, 200)
        .unwrap();
    assert_eq!(access(), Some((Ask, Some("default"))));
    rt.set_chat_access_mode(project, chat, None, ReadOnly)
        .unwrap();
    assert_eq!(access(), Some((ReadOnly, None)));
}

#[test]
fn overlapping_project_changes_leave_agents_on_the_newest_project() {
    let created = ProjectWithChat::new();
    let rt = &created.runtime;
    let other = rt.create_project(&created.folder).unwrap().project.unwrap();
    for project in [&created.project.id, &other.id]
        .into_iter()
        .cycle()
        .take(400)
    {
        std::thread::scope(|scope| {
            for _ in 0..24 {
                scope.spawn(|| rt.sync_active_project_to_acp());
            }
            scope.spawn(|| rt.switch_project(project).unwrap());
        });
        assert_eq!(
            rt.synced_acp_project_id(),
            ProjectRegistryStore::active_project_id(rt.database()).unwrap()
        );
    }
}

struct Subthreads<'a> {
    rt: BackendRuntime,
    project: &'a str,
}

impl Subthreads<'_> {
    fn add(
        &self,
        parent: &str,
        binding: &str,
        wait_reason: Option<WaitReason>,
        state: SubthreadState,
    ) -> String {
        let input = CreateSubthreadInput {
            project_id: self.project,
            parent_chat_id: parent,
            parent_turn_id: None,
            title: "Audit",
            role: "review",
            binding_id: Some(binding),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Never,
            wait_reason,
            initial_prompt: "Audit",
            client_request: None,
        };
        let created = create_delegated_subthread(self.rt.database(), input, |_| "{}".to_owned());
        let Ok(CreateSubthreadOutcome::Created(created)) = created else {
            panic!("not created");
        };
        if state != SubthreadState::Queued {
            let request = TransitionRequest {
                project_id: self.project,
                child_chat_id: &created.child_chat_id,
                allowed_from: &[SubthreadState::Queued],
                to_state: state,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: state.is_settled(),
                progress_at_ms: None,
            };
            transition_subthread_state(self.rt.database(), request).unwrap();
        }
        created.child_chat_id
    }

    fn state(&self, parent: &str, child: &str) -> (SubthreadState, Option<String>) {
        let rows = self.rt.list_delegated_subthreads(self.project, parent);
        let row = rows.into_iter().find(|row| row.subthread_id == child);
        let row = row.unwrap();
        (row.state, row.state_reason)
    }

    fn wait_for(&self, parent: &str, child: &str, state: SubthreadState, reason: &str) {
        let expected = (state, Some(reason.to_owned()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.state(parent, child) != expected {
            assert!(Instant::now() < deadline, "{:?}", self.state(parent, child));
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[test]
fn a_restart_ends_only_the_delegated_work_that_cannot_go_on() {
    let ProjectWithChat {
        folder,
        runtime: rt,
        project,
        chat: parent,
    } = ProjectWithChat::new();
    let lost_parent = rt.create_chat(&project.id).unwrap();
    start_agent_session(&rt, &project.id, &parent, "custom-acp-valid");
    start_agent_session(&rt, &project.id, &lost_parent, "opencode-acp");
    let missing_program = folder.join("missing").to_string_lossy().into_owned();
    rt.settings()
        .set_harness_override("opencode", Some(&missing_program), None)
        .unwrap();
    let before = Subthreads {
        rt,
        project: &project.id,
    };
    let finished = before.add(&parent, "antigravity-acp", None, SubthreadState::Completed);
    let running = before.add(&parent, "antigravity-acp", None, SubthreadState::Running);
    let lost = before.add(&lost_parent, "pi-rpc", None, SubthreadState::Completed);
    let follow_up = DurableQueuedPrompt {
        id: "follow-up".into(),
        text: "Go on".into(),
        attached_context: Default::default(),
        binding_id: "opencode-acp".into(),
        model_id: None,
        status: QueuedPromptStatus::Queued,
    };
    before
        .rt
        .database()
        .append_chat_queued_prompt(&project.id, &lost, follow_up)
        .unwrap();
    before.rt.shutdown_background_workers();
    drop(before);

    let reopen = || Subthreads {
        rt: BackendRuntime::open_in(folder.join("profile")).unwrap(),
        project: &project.id,
    };
    let restarted = reopen();
    restarted.wait_for(&parent, &running, SubthreadState::Failed, "appClosed");
    assert_eq!(
        restarted.state(&lost_parent, &lost).0,
        SubthreadState::Completed
    );
    restarted.rt.rediscover_harnesses_blocking();
    restarted.wait_for(
        &lost_parent,
        &lost,
        SubthreadState::Orphaned,
        "bindingMissing",
    );
    let is_follow_up_kept = || {
        let database = restarted.rt.database();
        let prompts = database.project_chat_queued_prompts(&project.id).unwrap();
        prompts.contains_key(&lost)
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_follow_up_kept() {
        assert!(Instant::now() < deadline, "the follow-up is dropped");
        std::thread::sleep(Duration::from_millis(25));
    }

    let approval = Some(WaitReason::SpawnApproval);
    let asking = restarted.add(&parent, "antigravity-acp", approval, SubthreadState::Queued);
    let starting = restarted.add(&parent, "antigravity-acp", None, SubthreadState::Starting);
    restarted.rt.rediscover_harnesses_blocking();
    for (child, state) in [
        (&finished, SubthreadState::Completed),
        (&asking, SubthreadState::Queued),
        (&starting, SubthreadState::Starting),
    ] {
        assert_eq!(restarted.state(&parent, child).0, state);
    }

    let queued = restarted.add(&parent, "opencode-acp", None, SubthreadState::Queued);
    restarted.rt.shutdown_background_workers();
    drop(restarted);
    let restarted = reopen();
    let (done, finished_discovery) = std::sync::mpsc::channel();
    let discovering = restarted.rt.clone();
    std::thread::spawn(move || {
        discovering.rediscover_harnesses_blocking();
        let _ = done.send(());
    });
    finished_discovery
        .recv_timeout(Duration::from_secs(20))
        .expect("discovery and the restart of queued work must not wait for each other");
    restarted.wait_for(&parent, &queued, SubthreadState::Failed, "harnessExited");
}

#[test]
fn delegated_work_never_gets_more_access_than_asked() {
    use SessionAccessMode::{AcceptEdits, Auto, Plan, ReadOnly};

    let created = ProjectWithChat::new();
    let (rt, project, chat) = (&created.runtime, &created.project.id, &created.chat);
    let access = |binding, asked| rt.resolve_delegated_access_mode(project, chat, binding, asked);
    for (binding, asked, given) in [
        ("claude-code-sdk", ReadOnly, Plan),
        ("antigravity-acp", ReadOnly, Plan),
        ("codex-app-server", ReadOnly, ReadOnly),
        ("pi-rpc", ReadOnly, ReadOnly),
        ("codex-app-server", Plan, Plan),
        ("pi-rpc", Plan, ReadOnly),
        ("opencode-acp", Plan, ReadOnly),
    ] {
        assert_eq!(access(binding, Some(asked)).unwrap(), given, "{binding}");
    }
    for refused in [AcceptEdits, Auto] {
        assert!(access("codex-app-server", Some(refused)).is_err());
    }
    rt.set_chat_access_mode(project, chat, Some("claude-code-sdk"), Auto)
        .unwrap();
    assert_eq!(access("claude-code-sdk", None).unwrap(), Auto);
}

fn attached_chats(rt: &BackendRuntime) -> i64 {
    let conn = rt.database().write_connection().unwrap();
    conn.query_row("SELECT COUNT(*) FROM chat_tabs", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn creating_a_chat_never_archives_the_others_when_saved_state_is_damaged() {
    let created = ProjectWithChat::new();
    let (rt, project, chat) = (&created.runtime, &created.project.id, &created.chat);
    let open = attached_chats(rt);
    start_agent_session(rt, project, chat, "claude-code-sdk");
    let damage = |sql: &str| {
        let conn = rt.database().write_connection().unwrap();
        conn.execute(sql, [chat]).unwrap();
    };

    damage("UPDATE chats SET projection_revision=projection_revision+1 WHERE id=?1");
    assert!(rt.bootstrap().is_err());
    rt.create_chat(project).unwrap();
    assert_eq!(attached_chats(rt), open + 1);

    damage("UPDATE workbench_tabs SET metadata_json='{\"resource\":1}' WHERE id=?1");
    rt.create_chat(project).unwrap_err();
    assert_eq!(attached_chats(rt), open + 1);
}

#[test]
fn a_project_with_a_damaged_tab_list_can_still_be_left() {
    let created = ProjectWithChat::new();
    let rt = &created.runtime;
    let other = rt.create_project(&created.folder).unwrap().project.unwrap();
    rt.switch_project(&created.project.id).unwrap();
    let damage = "UPDATE workbench_tabs SET metadata_json='{\"resource\":1}' WHERE project_id=?1";
    let conn = rt.database().write_connection().unwrap();
    conn.execute(damage, [&created.project.id]).unwrap();
    drop(conn);
    let open = attached_chats(rt);

    let left = rt.switch_project(&other.id).unwrap();
    assert_eq!(left.project.unwrap().id, other.id);
    rt.switch_project(&created.project.id).unwrap_err();
    rt.create_private_chat().unwrap();
    assert_eq!(attached_chats(rt), open + 1);
}

#[test]
fn opening_the_folder_of_a_project_again_opens_that_project() {
    let created = ProjectWithChat::new();
    let rt = &created.runtime;
    rt.create_project(&created.folder).unwrap();
    let repo = created.folder.join("repo");
    let other_spelling = if cfg!(windows) {
        PathBuf::from(repo.to_string_lossy().to_uppercase())
    } else {
        repo.join("../repo").join("")
    };
    for folder in [repo, other_spelling] {
        let opened = rt.create_project(&folder).unwrap();
        assert_eq!(opened.project.unwrap().id, created.project.id);
        assert_eq!(opened.projects.len(), 2);
    }
}

#[test]
fn chats_created_elsewhere_or_at_the_same_moment_are_all_kept() {
    let created = ProjectWithChat::new();
    let (rt, project) = (&created.runtime, &created.project.id);
    let open = attached_chats(rt);
    let layout = rt.database().project_layout(project).unwrap();
    rt.database()
        .create_chat_with_parent(project, &layout, None)
        .unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| rt.create_chat(project).unwrap());
        }
    });
    assert_eq!(attached_chats(rt), open + 9);
}

#[test]
fn quitting_leaves_a_database_that_opens_again_at_once() {
    let profile = TestTempDir::new("sage-quit");
    let rt = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    rt.create_private_chat().unwrap();
    rt.shutdown_background_workers();
    assert!(!profile.join("sage.db-wal").exists());
    let reopened = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    assert_eq!(attached_chats(&reopened), 1);
}

#[test]
fn quitting_does_not_wait_for_an_open_read() {
    let profile = TestTempDir::new("sage-quit");
    let rt = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let reader = rt.database().read_connection();
    reader.execute_batch("BEGIN").unwrap();
    let count = "SELECT COUNT(*) FROM chat_tabs";
    let _: i64 = reader.query_row(count, [], |row| row.get(0)).unwrap();
    rt.create_private_chat().unwrap();
    let quit = Instant::now();
    rt.shutdown_background_workers();
    assert!(
        quit.elapsed() < Duration::from_secs(4),
        "{:?}",
        quit.elapsed()
    );
}
