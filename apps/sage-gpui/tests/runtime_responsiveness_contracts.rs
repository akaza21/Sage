//! Black-box contract tests for Lane 1 runtime responsiveness and streaming stability.
//!
//! Contracts locked in:
//! 1. `BackendRuntime::open_in` synchronizes `ProjectionNotifier.active_project` on startup, and
//!    `ProjectionNotifier` invokes `observe_recovery_required` on `BootstrapRequired` so recovery
//!    never wedges live streaming; `coalesce_backend_events` deduplicates burst projection updates.
//! 2. `extract_github_pr_urls` canonicalizes suffixed PR links (`/files`, `#comment`, `?q`),
//!    deduplicates them and never links a known non-GitHub host.
//! 3. Replacing a focused chat in 2-chat split view persists `split_chats` across `reload_bootstrap`.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, TestAppContext};
use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, RuntimeEpoch, SafeText, SageAgentSessionId,
    SageChatId, SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
    ProjectionNotifier, PublishOutcome,
};
use sage_acp_store::{
    AcpChatPage, ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection,
};
use sage_gpui::runtime::{BackendEvent, BackendRuntime, coalesce_backend_events};
use sage_gpui::state::{WorkbenchState, extract_github_pr_urls};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-lane1-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct RecordingSink {
    recoveries: Mutex<Vec<NotificationRecovery>>,
}

impl NotificationSink for RecordingSink {
    fn observe_recovery_required(&self, reason: NotificationRecovery) {
        self.recoveries.lock().unwrap().push(reason);
    }

    fn publish<'a>(&'a self, _event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        Box::pin(async { Ok::<(), NotificationError>(()) })
    }
}

#[test]
fn startup_syncs_acp_active_project_and_notifier_signals_recovery() {
    let profile = temp_dir("startup-sync-profile");
    let repo = temp_dir("startup-sync-repo");

    let project_id = {
        let rt = BackendRuntime::open_in(profile.clone()).expect("open initial runtime");
        let snap = rt.create_project(&repo).expect("create project");
        let pid = snap.project.expect("active project").id;
        assert_eq!(rt.synced_acp_project_id().as_deref(), Some(pid.as_str()));
        pid
    };

    // Reopen fresh runtime against existing profile: startup MUST immediately sync active_project.
    let reopened = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    assert_eq!(
        reopened.synced_acp_project_id().as_deref(),
        Some(project_id.as_str()),
        "startup must sync active project to ACP notifier instead of leaving active_project = None"
    );

    // Verify ProjectionNotifier invokes observe_recovery_required on TupleContention.
    let sink = Arc::new(RecordingSink {
        recoveries: Mutex::new(Vec::new()),
    });
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio");
    tokio.block_on(async {
        let notifier = ProjectionNotifier::start_with(sink.clone(), tokio::spawn);
        let p1 = SageProjectId::parse("project-a").unwrap();
        let p2 = SageProjectId::parse("project-b").unwrap();
        let ev1 = ProjectionChangedV1 {
            project_id: p1,
            chat_id: SageChatId::parse("chat-1").unwrap(),
            session_id: SageAgentSessionId::parse("sess-1").unwrap(),
            projection_revision: ProjectionRevision::new(1).unwrap(),
            child_projection_epoch: 0,
        };
        let ev2 = ProjectionChangedV1 {
            project_id: p2,
            chat_id: SageChatId::parse("chat-2").unwrap(),
            session_id: SageAgentSessionId::parse("sess-2").unwrap(),
            projection_revision: ProjectionRevision::new(1).unwrap(),
            child_projection_epoch: 0,
        };
        assert_eq!(
            notifier.publish_committed(ev1).unwrap(),
            PublishOutcome::Scheduled
        );
        assert_eq!(
            notifier.publish_committed(ev2).unwrap(),
            PublishOutcome::BootstrapRequired
        );
        assert_eq!(
            sink.recoveries.lock().unwrap().as_slice(),
            &[NotificationRecovery::TupleContention]
        );
        let _ = notifier
            .shutdown_with_timeout(std::time::Duration::from_millis(50))
            .await;
    });

    // Verify burst event coalescing keeps one ProjectionChanged per (project_id, chat_id).
    let coalesced = coalesce_backend_events(vec![
        BackendEvent::ProjectionChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
        },
        BackendEvent::ProjectionChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
        },
        BackendEvent::Toast {
            message: "kept".into(),
            is_error: false,
        },
        BackendEvent::ProjectionChanged {
            project_id: "p1".into(),
            chat_id: "c2".into(),
        },
        BackendEvent::ProjectionChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
        },
    ]);
    assert_eq!(coalesced.len(), 3);
    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn pr_url_extraction_canonicalizes_suffixes_and_dedupes() {
    let pid = SageProjectId::parse("proj-pr").unwrap();
    let cid = SageChatId::parse("chat-pr").unwrap();
    let sid = SageAgentSessionId::parse("sess-pr").unwrap();
    let tid = SageTurnId::parse("turn-pr").unwrap();
    let text = concat!(
        "See https://github.com/octo/sage/pull/42/files, ",
        "https://github.com/octo/sage/pull/42#issuecomment-123, ",
        "(https://github.com/octo/sage/pull/42?w=1), ",
        "https://gitlab.com/octo/sage/pull/7 ",
        "and https://github.com/octo/sage/pull/99/commits."
    );
    let item = ItemProjection {
        id: SageItemId::parse("item-1").unwrap(),
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: sid.clone(),
        turn_id: tid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        tool_state: None,
        content: ItemContent::Text {
            role: TextRole::Assistant,
            text: SafeText::new("text", text).unwrap(),
            phase: None,
        },
    };
    let turn = TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid,
        session_id: sid,
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", vec![item]).unwrap(),
        activities: BoundedVec::new("activities", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("browserOperations", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    let page = AcpChatPage {
        session_config: None,
        restored_session_config: None,
        session_config_notice: None,
        goal: sage_acp_core::GoalState::NoGoal,
        usage: false,
        session_surface: None,
        project_id: pid,
        chat_id: cid,
        title: SafeText::new("title", "PR test").unwrap(),
        projection_revision: ProjectionRevision::new(1).unwrap(),
        current_session_id: None,
        sessions: BoundedVec::new("sessions", Vec::new()).unwrap(),
        turns: BoundedVec::new("turns", vec![turn]).unwrap(),
        next_cursor: None,
        forked_from: None,
        forked_from_turn_id: None,
        imported_history: false,
        child_projection_epoch: 0,
        session_notices: Vec::new(),
    };

    assert_eq!(
        extract_github_pr_urls(&page),
        vec![
            "https://github.com/octo/sage/pull/42".to_owned(),
            "https://github.com/octo/sage/pull/99".to_owned(),
        ]
    );

    // C4: scanning past 8 distinct PR URLs in one chat does not drop the 9th+.
    let many_text = (1..=10)
        .map(|n| format!("https://github.com/octo/sage/pull/{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut many_page = page;
    many_page.turns.as_mut_slice()[0].items.as_mut_slice()[0].content = ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", &many_text).unwrap(),
        phase: None,
    };
    let extracted = extract_github_pr_urls(&many_page);
    assert_eq!(extracted.len(), 10, "scan must not truncate at 8 URLs");
    assert_eq!(extracted[8], "https://github.com/octo/sage/pull/9");

    // R7-N1: real extract_github_pr_urls -> RepoStateService::link_chat_pull_requests -> SQLite
    // restart boundary on newest-turn-first 2-turn AcpChatPage (both 4-URL cold scan and 10-URL
    // C4 continuation across 2 rescans).
    let make_turn = |turn_id: &str, item_id: &str, ordinal: u64, body: &str| {
        let mut t = many_page.turns.as_slice()[0].clone();
        t.id = SageTurnId::parse(turn_id).unwrap();
        t.ordinal = ordinal;
        let item = &mut t.items.as_mut_slice()[0];
        item.id = SageItemId::parse(item_id).unwrap();
        item.turn_id = t.id.clone();
        item.content = ItemContent::Text {
            role: TextRole::Assistant,
            text: SafeText::new("text", body).unwrap(),
            phase: None,
        };
        t
    };
    let mut two_turn_page = many_page.clone();
    // AcpChatPage.turns is ordered newest-turn-first (history.rs ORDER BY ordinal DESC).
    two_turn_page.turns = BoundedVec::new(
        "turns",
        vec![
            make_turn(
                "turn-2",
                "item-2",
                2,
                "Latest turn mentions https://github.com/octo/sage/pull/9",
            ),
            make_turn(
                "turn-1",
                "item-1",
                1,
                "Earlier turn mentions https://github.com/octo/sage/pull/1 https://github.com/octo/sage/pull/2 https://github.com/octo/sage/pull/3",
            ),
        ],
    )
    .unwrap();
    let two_turn_urls = extract_github_pr_urls(&two_turn_page);
    assert_eq!(
        two_turn_urls,
        vec![
            "https://github.com/octo/sage/pull/9".to_owned(),
            "https://github.com/octo/sage/pull/1".to_owned(),
            "https://github.com/octo/sage/pull/2".to_owned(),
            "https://github.com/octo/sage/pull/3".to_owned(),
        ]
    );

    let mut ten_turn_page = many_page.clone();
    ten_turn_page.turns = BoundedVec::new(
        "turns",
        vec![
            make_turn(
                "turn-b",
                "item-b",
                2,
                "https://github.com/octo/sage/pull/10 https://github.com/octo/sage/pull/9 https://github.com/octo/sage/pull/8 https://github.com/octo/sage/pull/7 https://github.com/octo/sage/pull/6",
            ),
            make_turn(
                "turn-a",
                "item-a",
                1,
                "https://github.com/octo/sage/pull/5 https://github.com/octo/sage/pull/4 https://github.com/octo/sage/pull/3 https://github.com/octo/sage/pull/2 https://github.com/octo/sage/pull/1",
            ),
        ],
    )
    .unwrap();
    let ten_turn_urls = extract_github_pr_urls(&ten_turn_page);
    assert_eq!(ten_turn_urls.len(), 10);

    let pr_dir = temp_dir("r7-n1-pr-order");
    let settings =
        sage_workbench_store::SettingsStore::open(&pr_dir.join("settings.db")).expect("settings");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let make_svc = || {
        sage_repo_state::RepoStateService::new(sage_repo_state::RepoStateConfig {
            runtime: rt.handle().clone(),
            roots: Arc::new(|_| Ok(Vec::new())),
            settings: Some(settings.clone()),
            gh: sage_repo_state::GhConfig {
                program: PathBuf::from("sage-no-such-gh-binary"),
                env_overrides: Vec::new(),
                timeout: std::time::Duration::from_secs(5),
            },
            events: Arc::new(|_| {}),
        })
    };
    let svc = make_svc();
    assert!(svc.link_chat_pull_requests("two-turn", &two_turn_urls));
    let two_turn_live: Vec<u64> = svc
        .chat_pull_requests("two-turn")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        two_turn_live,
        vec![9, 1, 2, 3],
        "Turn 2 PR #9 must be first on a cold 2-turn scan"
    );

    assert!(svc.link_chat_pull_requests("ten-turn", &ten_turn_urls));
    assert!(svc.link_chat_pull_requests("ten-turn", &ten_turn_urls));
    let ten_turn_live: Vec<u64> = svc
        .chat_pull_requests("ten-turn")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        ten_turn_live,
        vec![10, 9, 8, 7, 6, 5, 4, 3, 2, 1],
        "2-turn 10-URL C4 rescan must keep newest turn's PRs at the front"
    );

    // R8-N1: re-mentioning an older PR in the newest turn BEFORE a newly opened PR must still
    // place the new PR at index 0 (ahead of older turns), both live and after a SQLite restart.
    let mut remention_t1 = many_page.clone();
    remention_t1.turns = BoundedVec::new(
        "turns",
        vec![make_turn(
            "turn-rm-1",
            "item-rm-1",
            1,
            "Initial PRs https://github.com/octo/sage/pull/1 https://github.com/octo/sage/pull/2 https://github.com/octo/sage/pull/3",
        )],
    )
    .unwrap();
    assert!(svc.link_chat_pull_requests("remention", &extract_github_pr_urls(&remention_t1)));
    let mut remention_t2 = many_page.clone();
    remention_t2.turns = BoundedVec::new(
        "turns",
        vec![
            make_turn(
                "turn-rm-2",
                "item-rm-2",
                2,
                "Is https://github.com/octo/sage/pull/3 merged? I opened https://github.com/octo/sage/pull/9",
            ),
            make_turn(
                "turn-rm-1",
                "item-rm-1",
                1,
                "Initial PRs https://github.com/octo/sage/pull/1 https://github.com/octo/sage/pull/2 https://github.com/octo/sage/pull/3",
            ),
        ],
    )
    .unwrap();
    let remention_urls = extract_github_pr_urls(&remention_t2);
    assert_eq!(
        remention_urls,
        vec![
            "https://github.com/octo/sage/pull/3".to_owned(),
            "https://github.com/octo/sage/pull/9".to_owned(),
            "https://github.com/octo/sage/pull/1".to_owned(),
            "https://github.com/octo/sage/pull/2".to_owned(),
        ]
    );
    assert!(svc.link_chat_pull_requests("remention", &remention_urls));
    let remention_live: Vec<u64> = svc
        .chat_pull_requests("remention")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        remention_live,
        vec![9, 1, 2, 3],
        "R8-N1: new PR #9 mentioned after re-mentioned #3 must land at index 0"
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if settings.list_chat_pull_requests("two-turn").unwrap().len() == 4
            && settings.list_chat_pull_requests("ten-turn").unwrap().len() == 10
            && settings.list_chat_pull_requests("remention").unwrap().len() == 4
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for R7-N1/R8-N1 links to persist"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }

    let restarted = make_svc();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let linked = restarted.linked_pull_requests();
        if linked.contains_key("two-turn")
            && linked.contains_key("ten-turn")
            && linked.contains_key("remention")
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for R7-N1/R8-N1 links to restore"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(
        restarted
            .chat_pull_requests("two-turn")
            .into_iter()
            .map(|r| r.number)
            .collect::<Vec<_>>(),
        two_turn_live,
        "restarted 2-turn PR order must match live order"
    );
    assert_eq!(
        restarted
            .chat_pull_requests("ten-turn")
            .into_iter()
            .map(|r| r.number)
            .collect::<Vec<_>>(),
        ten_turn_live,
        "restarted 2-turn 10-URL PR order must match live order"
    );
    assert_eq!(
        restarted
            .chat_pull_requests("remention")
            .into_iter()
            .map(|r| r.number)
            .collect::<Vec<_>>(),
        remention_live,
        "R8-N1: restarted re-mention order must match live order ([9, 1, 2, 3])"
    );
    drop(restarted);
    drop(svc);
    drop(rt);
    let _ = fs::remove_dir_all(&pr_dir);
}

#[gpui::test]
fn split_chats_persist_across_apply_chat_focus_and_resync_reload(cx: &mut TestAppContext) {
    let profile = temp_dir("split-persist-profile");
    let repo = temp_dir("split-persist-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let c1 = runtime.create_chat(&pid).expect("chat 1");
    let c2 = runtime.create_chat(&pid).expect("chat 2");
    let c3 = runtime.create_chat(&pid).expect("chat 3");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat(c1.clone(), cx);
        s.open_chat_to_side(c2.clone(), cx);
        // Focusing c3 while c1 is focused replaces the focused slot with c3 and MUST persist it.
        s.select_chat(c3.clone(), cx);
    });

    // Simulate BackendEvent::Resync reloading durable state from SQLite.
    state.update(cx, |s, _| s.reload_bootstrap());
    state.read_with(cx, |s, _| {
        let pair = s
            .split_chats
            .as_ref()
            .expect("split pair must survive reload");
        assert!(
            pair.primary_chat_id == c3 || pair.secondary_chat_id == c3,
            "replaced split slot {c3} must survive reload_bootstrap, got {pair:?}"
        );
        assert!(
            pair.primary_chat_id == c2 || pair.secondary_chat_id == c2,
            "unfocused split slot {c2} must survive reload_bootstrap, got {pair:?}"
        );
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn wave44_loading_isolation_refresh_toasts_and_active_chat_persist_contracts(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use gpui::{Context, IntoElement, ParentElement as _, Render, Window, div};
    use sage_gpui::loading::{SpinnerSize, render_skeleton, render_spinner};
    use sage_gpui::theme::SagePalette;

    // P2-5: isolated cached animation views never bust cached sibling views, tick on their
    // throttled 600 ms (skeleton) / 50 ms (spinner) cadences, and stop completely when visible=false.
    struct HeavySibling {
        renders: Arc<AtomicUsize>,
    }
    impl Render for HeavySibling {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.fetch_add(1, Ordering::SeqCst);
            div()
        }
    }
    struct Host {
        renders: Arc<AtomicUsize>,
        sibling: gpui::Entity<HeavySibling>,
        show_spinner: bool,
        visible: bool,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.fetch_add(1, Ordering::SeqCst);
            let p = SagePalette::dark();
            let mut root = div()
                .child(
                    gpui::AnyView::from(self.sibling.clone())
                        .cached(gpui::StyleRefinement::default()),
                )
                .child(render_skeleton(
                    "p2-7-sk",
                    gpui::px(80.0),
                    gpui::px(12.0),
                    gpui::px(4.0),
                    &p,
                    self.visible,
                ));
            if self.show_spinner {
                root = root
                    .child(render_spinner(
                        "p2-7-spin-primary",
                        SpinnerSize::Sm,
                        p.text_muted,
                        self.visible,
                    ))
                    .child(render_spinner(
                        "p2-7-spin-secondary",
                        SpinnerSize::Sm,
                        p.text_muted,
                        self.visible,
                    ));
            }
            root
        }
    }
    let renders = Arc::new(AtomicUsize::new(0));
    let sibling_renders = Arc::new(AtomicUsize::new(0));
    let r_clone = renders.clone();
    let sr_clone = sibling_renders.clone();
    let (host, vcx) = cx.add_window_view(|_, cx| {
        let sibling = cx.new(|_| HeavySibling { renders: sr_clone });
        Host {
            renders: r_clone,
            sibling,
            show_spinner: false,
            visible: true,
        }
    });
    vcx.run_until_parked();
    let before_sk = renders.load(Ordering::SeqCst);
    let sibling_before = sibling_renders.load(Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_millis(500));
    vcx.run_until_parked();
    assert_eq!(
        renders.load(Ordering::SeqCst),
        before_sk,
        "P2-5: 600 ms skeleton must not tick inside 500 ms"
    );
    vcx.executor().advance_clock(Duration::from_millis(750));
    vcx.run_until_parked();
    assert_eq!(
        sibling_renders.load(Ordering::SeqCst),
        sibling_before,
        "P2-5: isolated skeleton timer ticks must NEVER bust cached sibling views"
    );
    host.update(vcx, |h, cx| {
        h.show_spinner = true;
        cx.notify();
    });
    vcx.run_until_parked();
    let sibling_before_spin = sibling_renders.load(Ordering::SeqCst);
    let t0 = std::time::Instant::now();
    for _ in 0..5 {
        vcx.executor().advance_clock(Duration::from_millis(50));
        vcx.run_until_parked();
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        elapsed_ms < 2000.0,
        "P2-5: 5 isolated spinner ticks must stay cheap (took {elapsed_ms:.1} ms)"
    );
    assert_eq!(
        sibling_renders.load(Ordering::SeqCst),
        sibling_before_spin,
        "P2-5: isolated 20 fps split-pane spinner ticks must NEVER bust cached sibling views"
    );
    host.update(vcx, |h, cx| {
        h.visible = false;
        cx.notify();
    });
    vcx.run_until_parked();
    let before_hidden = renders.load(Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_millis(1000));
    vcx.run_until_parked();
    assert_eq!(
        renders.load(Ordering::SeqCst),
        before_hidden,
        "P2-5: visible=false must schedule zero repaints"
    );

    // P2-6 & P3-4: dedicated completion/error events finish refresh toasts (never intermediate
    // HarnessesUpdated / QuotaUpdated), repeat clicks reuse one toast slot, and rapid
    // persist_active_chat_id switches end with the newest chat persisted.
    let profile = temp_dir("w44-toasts-profile");
    let repo = temp_dir("w44-toasts-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let pid = runtime.create_project(&repo).unwrap().project.unwrap().id;
    let c1 = runtime.create_chat(&pid).unwrap();
    let c2 = runtime.create_chat(&pid).unwrap();
    let c3 = runtime.create_chat(&pid).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
        let in_prog_1 = s.toasts.iter().filter(|t| t.in_progress).count();
        s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
        assert_eq!(
            s.toasts.iter().filter(|t| t.in_progress).count(),
            in_prog_1,
            "P2-6: repeat refresh click must reuse existing progress toast slot"
        );
        s.handle_backend_event(BackendEvent::HarnessesUpdated, cx);
        assert_eq!(
            s.toasts.iter().filter(|t| t.in_progress).count(),
            in_prog_1,
            "P2-6: intermediate HarnessesUpdated must NOT prematurely finish refresh toast"
        );
        s.handle_backend_event(BackendEvent::HarnessRefreshFinished { error: None }, cx);
        assert_eq!(s.toasts.iter().filter(|t| t.in_progress).count(), 0);
        assert!(
            s.toasts
                .iter()
                .any(|t| !t.in_progress && !t.is_error && t.message == "Harnesses updated.")
        );

        s.start_quota_refresh_with_toast(cx);
        assert_eq!(s.toasts.iter().filter(|t| t.in_progress).count(), 1);
        s.handle_backend_event(
            BackendEvent::QuotaProbeFinished {
                summary: None,
                error: Some("probe failed".into()),
            },
            cx,
        );
        assert_eq!(s.toasts.iter().filter(|t| t.in_progress).count(), 0);
        assert!(
            s.toasts
                .iter()
                .any(|t| t.is_error && !t.in_progress && t.message == "probe failed"),
            "P2-6: quota failure must settle progress toast into an error toast"
        );

        // P3-4: c3 is already active from create_chat; switching c3 -> c1 -> c2 proves the async
        // active-tab writer actually commits the final selected chat (c2), not the initial c3.
        s.select_chat(c3.clone(), cx);
        s.select_chat(c1.clone(), cx);
        s.select_chat(c2.clone(), cx);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let snap = runtime.bootstrap().expect("bootstrap");
        if snap.active_tab_id.as_deref() == Some(c2.as_str()) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "P3-4: expected persisted active_tab_id == {c2}, got {:?}",
            snap.active_tab_id
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
