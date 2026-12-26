//! Black-box contract tests for Wave 9 backend runtime fixes.
//!
//! Contracts locked in:
//! 1. S-57: Lowering a chat's access mode from `FullAccess -> ReadOnly` while a session/subagent
//!    is active immediately makes `resolve_harness_turn_access` resolve `ReadOnly` (both via
//!    `BackendRuntime::set_chat_access_mode` and via direct `SettingsStore::set_chat_access`).
//! 2. S-61: `BackendRuntime::load_chat_page_with_cursor` loads chat pages with an explicit cursor.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{StartSessionCommand, start_session};
use sage_gpui::runtime::BackendRuntime;
use sage_workbench_store::{ChatCreateStore, WorkbenchStore};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w9-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn lowering_chat_access_mode_immediately_governs_harness_started_turns_and_cursor_loads() {
    let profile = temp_dir("s57-profile");
    let repo = temp_dir("s57-repo");
    fs::write(repo.join("sample.txt"), "needle line one\n").unwrap();

    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = rt.create_project(&repo).expect("create project");
    let project_id = snap.project.expect("project").id;
    let chat_id = rt.create_chat(&project_id).expect("create chat");

    let page = rt
        .load_chat_page_with_cursor(&project_id, &chat_id, None)
        .expect("load_chat_page_with_cursor");
    assert!(page.turns.as_slice().is_empty());

    let proj = SageProjectId::parse(&project_id).unwrap();
    let chat = SageChatId::parse(&chat_id).unwrap();
    let started = {
        let mut conn = rt.engine().database().write_connection().unwrap();
        start_session(
            &mut conn,
            StartSessionCommand {
                project_id: proj.clone(),
                chat_id: chat.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                binding_id: sage_acp_protocol::intent::BindingId::new(
                    "bindingId",
                    "claude-code-sdk",
                )
                .unwrap(),
                binding_digest: "a".repeat(64),
                harness_version: None,
                model_id: None,
                now_millis: 100,
            },
        )
        .expect("start durable session")
    };
    let session_id: SageAgentSessionId = started.session_id;
    let owner = RuntimeOwner {
        project_id: proj,
        chat_id: chat,
        session_id: session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };

    // Simulate an active turn authorized at FullAccess, then user lowers to ReadOnly while
    // background subagents are still running.
    rt.set_chat_access_mode(
        &project_id,
        &chat_id,
        Some("claude-code-sdk"),
        SessionAccessMode::FullAccess,
    )
    .expect("grant full access");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::FullAccess, Some("bypassPermissions")))
    );

    rt.settings()
        .set_chat_access(session_id.as_str(), SessionAccessMode::Ask, 200)
        .expect("persist ask");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::Ask, Some("default"))),
        "a stricter saved choice limits the turn at once"
    );

    rt.set_chat_access_mode(&project_id, &chat_id, None, SessionAccessMode::ReadOnly)
        .expect("lower to read-only");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::ReadOnly, None))
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

fn seed_delegated_subthread(
    db: &sage_db::database::Database,
    project_id: &str,
    parent: &str,
    title: &str,
    binding: &str,
    wait: Option<sage_workbench_store::WaitReason>,
    to: Option<sage_workbench_store::SubthreadState>,
) -> String {
    let cid = match sage_workbench_store::create_delegated_subthread(
        db,
        sage_workbench_store::CreateSubthreadInput {
            project_id,
            parent_chat_id: parent,
            parent_turn_id: None,
            title,
            role: "review",
            binding_id: Some(binding),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
            wake_mode: sage_workbench_store::WakeMode::Never,
            wait_reason: wait,
            initial_prompt: "Audit",
            client_request: None,
        },
        |_| "{}".to_owned(),
    )
    .expect("create subthread")
    {
        sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
        sage_workbench_store::CreateSubthreadOutcome::Replayed(_) => panic!("replay"),
    };
    if let Some(state) = to {
        sage_workbench_store::transition_subthread_state(
            db,
            sage_workbench_store::TransitionRequest {
                project_id,
                child_chat_id: &cid,
                allowed_from: &[sage_workbench_store::SubthreadState::Queued],
                to_state: state,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: state.is_settled(),
                progress_at_ms: None,
            },
        )
        .expect("transition subthread");
    }
    cid
}

#[test]
fn overlapping_project_changes_leave_agents_on_the_newest_project() {
    use sage_workbench_store::ProjectRegistryStore;
    let profile = temp_dir("overlap-profile");
    let repos = [temp_dir("overlap-a"), temp_dir("overlap-b")];
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let projects = repos
        .each_ref()
        .map(|repo| rt.create_project(repo).unwrap().project.unwrap().id);
    for project in projects.iter().cycle().take(400) {
        std::thread::scope(|scope| {
            for _ in 0..24 {
                scope.spawn(|| rt.sync_active_project_to_acp());
            }
            scope.spawn(|| rt.switch_project(project).unwrap());
        });
        assert_eq!(
            rt.synced_acp_project_id(),
            ProjectRegistryStore::active_project_id(rt.engine().database()).unwrap()
        );
    }
    for dir in repos.into_iter().chain([profile]) {
        let _ = fs::remove_dir_all(dir);
    }
}

fn poll_until(desc: &str, mut cond: impl FnMut() -> bool) {
    let dl = Instant::now() + std::time::Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < dl, "timed out waiting for {desc}");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn seed_parent_session(rt: &BackendRuntime, project_id: &str, chat_id: &str, binding_id: &str) {
    let page = rt
        .load_chat_page_with_cursor(project_id, chat_id, None)
        .expect("load parent page");
    let mut conn = rt.engine().database().write_connection().unwrap();
    start_session(
        &mut conn,
        StartSessionCommand {
            project_id: SageProjectId::parse(project_id).unwrap(),
            chat_id: SageChatId::parse(chat_id).unwrap(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
            binding_id: sage_acp_protocol::intent::BindingId::new("bindingId", binding_id).unwrap(),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 100,
        },
    )
    .expect("start parent session");
}

#[test]
fn startup_reconcile_before_discovery_does_not_orphan_delegated_subthreads() {
    use sage_acp_service::{ChatQueueStore as _, DurableQueuedPrompt, QueuedPromptStatus};
    use sage_workbench_store::{SubthreadState, WaitReason};

    let profile = temp_dir("reconcile-profile");
    let repo = temp_dir("reconcile-repo");
    fs::write(repo.join("sample.txt"), "ok\n").unwrap();

    let (project_id, parent_id, child_id, sentinel_id, missing_parent_id, missing_child_id) = {
        let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
        let snap = rt.create_project(&repo).expect("create project");
        let project_id = snap.project.expect("project").id;
        let parent_id = rt.create_chat(&project_id).expect("create parent chat");
        // TS4: bind valid parent to non-curated custom id so test is 100% CLI-independent.
        seed_parent_session(&rt, &project_id, &parent_id, "custom-acp-valid");
        let child_id = seed_delegated_subthread(
            rt.engine().database(),
            &project_id,
            &parent_id,
            "Neon Audit",
            "antigravity-acp",
            None,
            Some(SubthreadState::Completed),
        );
        // TS5: Running sentinel with no live turn lets us observe pure SQLite startup reconcile
        // (`Running -> Failed("appClosed")`) without triggering runner heal or discovery.
        let sentinel_id = seed_delegated_subthread(
            rt.engine().database(),
            &project_id,
            &parent_id,
            "Crash Sentinel",
            "antigravity-acp",
            None,
            Some(SubthreadState::Running),
        );
        rt.settings()
            .set_harness_override(
                "opencode",
                Some(repo.join("missing-opencode-bin").to_string_lossy().as_ref()),
                None,
            )
            .expect("override missing opencode bin");
        let missing_parent_id = rt.create_chat(&project_id).expect("create missing parent");
        seed_parent_session(&rt, &project_id, &missing_parent_id, "opencode-acp");
        let missing_child = seed_delegated_subthread(
            rt.engine().database(),
            &project_id,
            &missing_parent_id,
            "Pi Worker",
            "pi-rpc",
            None,
            Some(SubthreadState::Completed),
        );
        rt.engine()
            .database()
            .append_chat_queued_prompt(
                &project_id,
                &missing_child,
                DurableQueuedPrompt {
                    id: "rc2-follow".into(),
                    text: "Follow-up cleared on orphan".into(),
                    attached_context: Default::default(),
                    binding_id: "opencode-acp".into(),
                    model_id: None,
                    status: QueuedPromptStatus::Queued,
                },
            )
            .expect("seed queued follow-up");
        (
            project_id,
            parent_id,
            child_id,
            sentinel_id,
            missing_parent_id,
            missing_child,
        )
    };

    // 1. Pre-discovery & post-discovery checks (TS4/TS5/RC1/RC2): DB has ZERO Queued children,
    // so startup reconcile only transitions `sentinel_id` (`Running -> Failed("appClosed")`) in
    // SQLite and NEVER triggers binding heal or discovery.
    let rc3_queued_child = {
        let rt_pre = BackendRuntime::open_in(profile.clone()).expect("open pre-discovery runtime");
        poll_until("startup reconcile sentinel -> Failed/appClosed", || {
            rt_pre
                .list_delegated_subthreads(&project_id, &parent_id)
                .iter()
                .any(|r| {
                    r.subthread_id == sentinel_id
                        && r.state == SubthreadState::Failed
                        && r.state_reason.as_deref() == Some("appClosed")
                })
        });
        let pre_vc = rt_pre
            .list_delegated_subthreads(&project_id, &parent_id)
            .into_iter()
            .find(|r| r.subthread_id == child_id)
            .expect("valid child before discovery");
        assert_eq!(pre_vc.state, SubthreadState::Completed);
        let pre_missing = rt_pre.list_delegated_subthreads(&project_id, &missing_parent_id);
        assert_eq!(pre_missing.len(), 1);
        assert_eq!(
            (pre_missing[0].subthread_id.as_str(), pre_missing[0].state),
            (missing_child_id.as_str(), SubthreadState::Completed)
        );

        // Explicit first discovery runs the one-time orphan pass (`RC2`/`TS4`).
        rt_pre.rediscover_harnesses_blocking();
        poll_until(
            "missing-parent child -> Orphaned/bindingMissing + cleared queue",
            || {
                let mrows = rt_pre.list_delegated_subthreads(&project_id, &missing_parent_id);
                let orphaned = mrows.len() == 1
                    && mrows[0].subthread_id == missing_child_id
                    && mrows[0].state == SubthreadState::Orphaned
                    && mrows[0].state_reason.as_deref() == Some("bindingMissing");
                let queue_cleared = !rt_pre
                    .engine()
                    .database()
                    .project_chat_queued_prompts(&project_id)
                    .unwrap()
                    .contains_key(&missing_child_id);
                orphaned && queue_cleared
            },
        );
        let post_vc = rt_pre
            .list_delegated_subthreads(&project_id, &parent_id)
            .into_iter()
            .find(|r| r.subthread_id == child_id)
            .expect("valid child after discovery");
        assert_eq!(post_vc.state, SubthreadState::Completed);
        assert_ne!(post_vc.state_reason.as_deref(), Some("bindingMissing"));

        // Mid-session rediscovery (RC1) MUST NOT cancel pending F1 approvals or Starting children.
        let approval_child = seed_delegated_subthread(
            rt_pre.engine().database(),
            &project_id,
            &parent_id,
            "Pending Approval",
            "antigravity-acp",
            Some(WaitReason::SpawnApproval),
            None,
        );
        let starting_child = seed_delegated_subthread(
            rt_pre.engine().database(),
            &project_id,
            &parent_id,
            "In-Flight Starting",
            "antigravity-acp",
            None,
            Some(SubthreadState::Starting),
        );
        rt_pre.rediscover_harnesses_blocking();
        let live_rows = rt_pre.list_delegated_subthreads(&project_id, &parent_id);
        let approval_view = live_rows
            .iter()
            .find(|r| r.subthread_id == approval_child)
            .expect("approval row");
        assert_eq!(
            (approval_view.state, approval_view.wait_reason),
            (SubthreadState::Queued, Some(WaitReason::SpawnApproval))
        );
        let starting_view = live_rows
            .iter()
            .find(|r| r.subthread_id == starting_child)
            .expect("starting row");
        assert_eq!(starting_view.state, SubthreadState::Starting);

        // Seed an approved Queued child under the non-curated valid parent right before dropping
        // `rt_pre` (its one-time discovery pass already ran, so this row stays Queued until `rt2`).
        let rc3 = seed_delegated_subthread(
            rt_pre.engine().database(),
            &project_id,
            &parent_id,
            "RC3 Race Child",
            "opencode-acp",
            None,
            None,
        );
        assert_eq!(
            rt_pre
                .list_delegated_subthreads(&project_id, &parent_id)
                .iter()
                .find(|r| r.subthread_id == rc3)
                .expect("rc3 seeded")
                .state,
            SubthreadState::Queued
        );
        rc3
    };

    // 2. Concurrent discovery + startup re-dispatch (RC3): reopen in a clean runtime and race
    // `rediscover_harnesses_blocking()` against startup re-dispatch of `rc3_queued_child`. Must
    // never deadlock AND `rc3_queued_child` must deterministically settle to `Failed/harnessExited`
    // (proving re-dispatch + binding heal actually executed).
    let rt2 = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let rt_disc = rt2.clone();
    std::thread::spawn(move || {
        rt_disc.rediscover_harnesses_blocking();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("RC3: first discovery must not deadlock with startup reconcile re-dispatch");

    poll_until("RC3 child re-dispatch -> Failed/harnessExited", || {
        rt2.list_delegated_subthreads(&project_id, &parent_id)
            .iter()
            .any(|r| {
                r.subthread_id == rc3_queued_child
                    && r.state == SubthreadState::Failed
                    && r.state_reason.as_deref() == Some("harnessExited")
            })
    });

    // 3. Delegated child access mode maps ReadOnly onto safe Plan mode on native-mode bindings
    // (Claude SDK, Antigravity ACP) while keeping ReadOnly on Codex/Pi, and parent wakes (None)
    // preserve the parent session's saved access mode.
    for (binding, req_mode, expected) in [
        (
            "claude-code-sdk",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::Plan,
        ),
        (
            "antigravity-acp",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::Plan,
        ),
        (
            "codex-app-server",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::ReadOnly,
        ),
        (
            "pi-rpc",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::ReadOnly,
        ),
        (
            "codex-app-server",
            Some(SessionAccessMode::Plan),
            SessionAccessMode::Plan,
        ),
        (
            "pi-rpc",
            Some(SessionAccessMode::Plan),
            SessionAccessMode::ReadOnly,
        ),
        (
            "opencode-acp",
            Some(SessionAccessMode::Plan),
            SessionAccessMode::ReadOnly,
        ),
    ] {
        assert_eq!(
            rt2.resolve_delegated_access_mode(&project_id, &child_id, binding, req_mode)
                .unwrap(),
            expected,
            "binding={binding}"
        );
    }
    for refused in [SessionAccessMode::AcceptEdits, SessionAccessMode::Auto] {
        assert!(
            rt2.resolve_delegated_access_mode(
                &project_id,
                &child_id,
                "codex-app-server",
                Some(refused)
            )
            .is_err()
        );
    }
    rt2.set_chat_access_mode(
        &project_id,
        &parent_id,
        Some("claude-code-sdk"),
        SessionAccessMode::Auto,
    )
    .expect("set parent auto");
    assert_eq!(
        rt2.resolve_delegated_access_mode(&project_id, &parent_id, "claude-code-sdk", None)
            .unwrap(),
        SessionAccessMode::Auto
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

fn attached_chats(rt: &BackendRuntime) -> i64 {
    let conn = rt.engine().database().write_connection().unwrap();
    conn.query_row("SELECT COUNT(*) FROM chat_tabs", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn creating_a_chat_never_archives_the_others_when_saved_state_is_damaged() {
    let (profile, repo) = (temp_dir("layout-profile"), temp_dir("layout-repo"));
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let chat = rt.create_chat(&project).unwrap();
    let open = attached_chats(&rt);
    seed_parent_session(&rt, &project, &chat, "claude-code-sdk");
    let damage = |sql: &str| {
        let conn = rt.engine().database().write_connection().unwrap();
        conn.execute(sql, [&chat]).unwrap();
    };

    damage("UPDATE chats SET projection_revision=projection_revision+1 WHERE id=?1");
    assert!(rt.bootstrap().is_err());
    rt.create_chat(&project).unwrap();
    assert_eq!(attached_chats(&rt), open + 1);

    damage("UPDATE workbench_tabs SET metadata_json='{\"resource\":1}' WHERE id=?1");
    rt.create_chat(&project).unwrap_err();
    assert_eq!(attached_chats(&rt), open + 1);
    for dir in [profile, repo] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn a_project_with_a_damaged_tab_list_can_still_be_left() {
    let (profile, repo) = (temp_dir("leave-profile"), temp_dir("leave-repo"));
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let other = rt.create_project(&repo).unwrap().project.unwrap().id;
    let damaged = rt.create_project(&profile).unwrap().project.unwrap().id;
    rt.create_chat(&damaged).unwrap();
    let damage = "UPDATE workbench_tabs SET metadata_json='{\"resource\":1}' WHERE project_id=?1";
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute(damage, [&damaged]).unwrap();
    drop(conn);
    let open = attached_chats(&rt);

    let left = rt.switch_project(&other).unwrap();
    assert_eq!(left.project.unwrap().id, other);
    rt.switch_project(&damaged).unwrap_err();
    rt.create_private_chat().unwrap();
    assert_eq!(attached_chats(&rt), open + 1);
    for dir in [profile, repo] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn opening_the_folder_of_a_project_again_opens_that_project() {
    let (profile, repo) = (temp_dir("again-profile"), temp_dir("again-repo"));
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let first = rt.create_project(&repo).unwrap().project.unwrap().id;
    let other = rt.create_project(&profile).unwrap().project.unwrap().id;
    assert_ne!(other, first);
    let name = repo.file_name().unwrap();
    let other_spelling = if cfg!(windows) {
        PathBuf::from(repo.to_string_lossy().to_uppercase())
    } else {
        repo.join("..").join(name).join("")
    };
    for folder in [repo.clone(), other_spelling] {
        let opened = rt.create_project(&folder).unwrap();
        assert_eq!(opened.project.unwrap().id, first);
        assert_eq!(opened.projects.len(), 2);
    }
    for dir in [profile, repo] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn quitting_leaves_a_database_that_opens_again_at_once() {
    let profile = temp_dir("quit-profile");
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    rt.create_private_chat().unwrap();
    rt.shutdown_background_workers();
    assert!(!profile.join("sage.db-wal").exists());
    let reopened = BackendRuntime::open_in(profile.clone()).unwrap();
    assert_eq!(attached_chats(&reopened), 1);
    drop((rt, reopened));
    let _ = fs::remove_dir_all(profile);
}

#[test]
fn creating_a_chat_keeps_one_that_appeared_after_the_last_refresh() {
    let (profile, repo) = (temp_dir("stale-profile"), temp_dir("stale-repo"));
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let open = attached_chats(&rt);
    let layout = rt.engine().database().project_layout(&project).unwrap();
    rt.engine()
        .database()
        .create_chat_with_parent(&project, &layout, None)
        .unwrap();
    rt.create_chat(&project).unwrap();
    assert_eq!(attached_chats(&rt), open + 2);
    for dir in [profile, repo] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn quitting_does_not_wait_for_an_open_read() {
    let profile = temp_dir("busy-quit-profile");
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let reader = rt.engine().database().read_connection();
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
    drop(reader);
    drop(rt);
    let _ = fs::remove_dir_all(profile);
}

#[test]
fn chats_created_at_the_same_moment_are_all_kept() {
    let (profile, repo) = (temp_dir("burst-profile"), temp_dir("burst-repo"));
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let open = attached_chats(&rt);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| rt.create_chat(&project).unwrap());
        }
    });
    assert_eq!(attached_chats(&rt), open + 8);
    for dir in [profile, repo] {
        let _ = fs::remove_dir_all(dir);
    }
}
