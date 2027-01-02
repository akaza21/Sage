//! Black-box contract tests for universal rewind/fork UI parity across continuation chains.
//!
//! Contracts locked in:
//! 1. Capability-only actions (`resolve_turn_message_actions`): cold resumable sessions and Git
//!    checkpoints (`turn_has_file_checkpoint` on tool & command edits) behave strictly from
//!    capability without harness-name branching, and conflict messages classify accurately.
//! 2. Intra-chat continuation chains (`RemovedByRewind::for_chronological_turns`): `resumes_session_id`
//!    hops (`S1 -> S2 -> S3`) aggregate removed turn counts, edits, and `next_turn_has_target`
//!    while keeping unrelated parent-fork sessions isolated.
//! 3. Rendered continuation rewind & conflict warning (`ChatPane`): a command-edited turn in a
//!    closed ancestor session under a cold head exposes `Restore files` via its Git checkpoint,
//!    and a user-edit conflict renders within narrow/desktop bounds until dismissed.

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, RuntimeEpoch, SafeText, SageAgentSessionId,
    SageRootId,
};
use sage_acp_protocol::intent::{
    BindingId, CapabilitySnapshotV1, RewindCapability, RewindEffects, RewindTargets,
    SafeResourceLocation, SafeResourceRef,
};
use sage_acp_protocol::lifecycle::{Residency, SessionState, TurnState};
use sage_acp_store::{
    FileChangeProjection, FileOperation, FilePairState, ItemContent, PENDING_CAPABILITIES_JSON,
    SessionProjection, TextRole, TurnProjection,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessDefinition;
use sage_gpui_chat::agent::{RemovedByRewind, TurnActionInput, resolve_turn_message_actions};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_shell::shell::WorkbenchView;

use crate::chat_turns::{loaded, turn};
use crate::project_with_chat::ProjectWithChat;

const FORK_REBIND: RewindCapability = RewindCapability {
    effects: RewindEffects {
        conversation: true,
        files: false,
        file_preview: false,
    },
    targets: RewindTargets::AnyTurn,
    fork_at: true,
    on_resume: false,
    runtime_checkpoint: false,
    fork_latest: false,
    fork_rebind: true,
};

fn session(id: &str, ord: u64, resumes: Option<&str>, ready: bool) -> SessionProjection {
    let mut capabilities: CapabilitySnapshotV1 =
        serde_json::from_str(PENDING_CAPABILITIES_JSON).unwrap();
    capabilities.resume_session = true;
    capabilities.rewind = FORK_REBIND;
    SessionProjection {
        id: SageAgentSessionId::parse(id).unwrap(),
        ordinal: ord,
        binding_id: BindingId::new("binding", "antigravity-acp").unwrap(),
        model_id: None,
        state: if ready {
            SessionState::Ready
        } else {
            SessionState::Closed
        },
        residency: Residency::Cold,
        runtime_epoch: None,
        next_runtime_epoch: ready.then(|| RuntimeEpoch::new(1).unwrap()),
        capabilities,
        permission_requests: false,
        revision: EntityRevision::ZERO,
        projection_revision: ProjectionRevision::ZERO,
        legacy: false,
        resumes_session_id: resumes.map(|r| SageAgentSessionId::parse(r).unwrap()),
    }
}

fn diff_item(root: &SageRootId, path: &str, by_command: bool) -> ItemContent {
    let change = FileChangeProjection {
        resource: SafeResourceLocation::Resource {
            resource: SafeResourceRef::new(root.clone(), path).unwrap(),
        },
        operation: FileOperation::Updated,
        original_resource: None,
        by_command,
        summary: SafeText::new("summary", format!("Updated {path}")).unwrap(),
        additions: Some(1),
        deletions: Some(0),
        pair_state: FilePairState::Unavailable,
        snapshot_revision: 0,
        old_bytes: None,
        new_bytes: None,
        content_digest: None,
    };
    ItemContent::FileChangeDiff {
        changes: BoundedVec::new("changes", vec![change]).unwrap(),
        truncated: false,
    }
}

fn in_session(mut t: TurnProjection, sid: &str, checkpoint: bool) -> TurnProjection {
    let sid = SageAgentSessionId::parse(sid).unwrap();
    t.session_id = sid.clone();
    t.has_file_checkpoint = checkpoint;
    for item in t.items.as_mut_slice() {
        item.session_id = sid.clone();
    }
    t
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

#[test]
fn capability_and_checkpoint_parity_without_harness_branching() {
    let base = TurnActionInput {
        rewind: FORK_REBIND,
        turn_state: TurnState::Completed,
        turn_is_latest: false,
        turn_has_target: true,
        next_turn_has_target: true,
        turn_in_current_session: true,
        turn_has_file_changes: false,
        turn_has_command_changes: false,
        turn_has_file_checkpoint: false,
        turns_removed: 2,
        session_is_hot: false,
        session_can_resume: true,
        harness_available: true,
        parent_chat_exists: true,
        in_flight: false,
        read_only: false,
        chat_running: false,
    };
    type Patch = fn(&mut TurnActionInput);
    let cases: [(&str, Patch, [bool; 4]); 7] = [
        ("cold resumable", |_| {}, [true, true, false, false]),
        (
            "cold non-resumable",
            |i| i.session_can_resume = false,
            [false, false, false, false],
        ),
        (
            "AnyTurn without native target",
            |i| {
                i.turn_is_latest = true;
                i.turn_has_target = false;
                i.next_turn_has_target = false;
            },
            [true, false, false, false],
        ),
        (
            "checkpoint tool edits",
            |i| {
                i.turn_has_file_changes = true;
                i.turn_has_file_checkpoint = true;
            },
            [true, true, true, false],
        ),
        (
            "checkpoint cmd edits",
            |i| {
                i.turn_has_command_changes = true;
                i.turn_has_file_checkpoint = true;
            },
            [true, true, true, false],
        ),
        (
            "cmd edits without checkpoint",
            |i| i.turn_has_command_changes = true,
            [true, true, false, true],
        ),
        (
            "checkpoint no-edit turn",
            |i| i.turn_has_file_checkpoint = true,
            [true, true, false, false],
        ),
    ];
    for (label, patch, expected) in cases {
        let mut input = base;
        patch(&mut input);
        let a = resolve_turn_message_actions(input);
        let got = [
            a.can_fork,
            a.can_rewind_conversation,
            a.can_rewind_files,
            a.files_stay_changed,
        ];
        assert_eq!(got, expected, "{label}");
    }
    for (msg, expected) in [
        (
            "“a.rs” changed since the agent's last edit. Rewind the conversation only.",
            true,
        ),
        (
            "Sage can't verify “a.rs”. Rewind the conversation only.",
            true,
        ),
        (
            "Another chat is currently modifying files in this workspace.",
            true,
        ),
        ("Session not found.", false),
    ] {
        assert_eq!(
            WorkbenchState::is_rewind_file_conflict_message(msg),
            expected,
            "{msg}"
        );
    }
}

#[test]
fn continuation_chain_aggregates_rewind_impact_and_isolates_parent_fork() {
    let saved = ProjectWithChat::new();
    let page = saved
        .runtime
        .load_chat_page(&saved.project.id, &saved.chat)
        .unwrap();
    let root = SageRootId::parse(&saved.project.roots[0].id).unwrap();
    let (sp, s1, s2, s3) = (
        session("s-parent", 1, None, false),
        session("s-1", 2, None, false),
        session("s-2", 3, Some("s-1"), false),
        session("s-3", 4, Some("s-2"), true),
    );
    let mk = |ord, sid, items| in_session(turn(&page, ord, TurnState::Completed, items), sid, true);
    let turns = [
        mk(1, "s-parent", Vec::new()),
        mk(2, "s-1", Vec::new()),
        mk(3, "s-1", vec![(None, diff_item(&root, "a.rs", false))]),
        mk(4, "s-2", vec![(None, diff_item(&root, "b.rs", true))]),
        mk(5, "s-3", Vec::new()),
    ];
    let refs: Vec<_> = turns.iter().collect();
    let got: Vec<_> = RemovedByRewind::for_chronological_turns(&refs, &[&sp, &s1, &s2, &s3])
        .into_iter()
        .map(|r| {
            (
                r.turns,
                r.has_file_changes,
                r.has_command_changes,
                r.next_turn_has_target,
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (1, false, false, false),
            (4, true, true, true),
            (3, true, true, true),
            (2, false, true, true),
            (1, false, false, false),
        ]
    );
}

#[gpui::test]
fn rendered_continuation_chain_offers_checkpoint_restore_and_conflict_warning(
    cx: &mut TestAppContext,
) {
    let saved = ProjectWithChat::new();
    let mut page = saved
        .runtime
        .load_chat_page(&saved.project.id, &saved.chat)
        .unwrap();
    let root = SageRootId::parse(&saved.project.roots[0].id).unwrap();
    let (s1, s2) = (
        session("s-1", 1, None, false),
        session("s-2", 2, Some("s-1"), true),
    );
    let prompt = |s: &str| ItemContent::UserPrompt {
        text: SafeText::new("text", s).unwrap(),
    };
    let reply = |s: &str| ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", s).unwrap(),
        phase: None,
    };
    let t1 = in_session(
        turn(
            &page,
            1,
            TurnState::Completed,
            vec![
                (None, prompt("Run script")),
                (None, diff_item(&root, "src/lib.rs", true)),
                (None, reply("Done")),
            ],
        ),
        "s-1",
        true,
    );
    let t2 = in_session(
        turn(
            &page,
            2,
            TurnState::Completed,
            vec![(None, prompt("Next")), (None, reply("Ok"))],
        ),
        "s-2",
        false,
    );
    page.current_session_id = Some(s2.id.clone());
    page.sessions = BoundedVec::new("sessions", vec![s1, s2]).unwrap();
    let turns = vec![t2, t1];

    let chat = saved.chat.clone();
    let harness: HarnessDefinition = serde_json::from_value(serde_json::json!({
        "id": "antigravity", "name": "Antigravity", "description": "", "installState": "available",
        "source": "curated", "transport": "acp", "bindingId": "antigravity-acp",
        "accountModelDiscovery": false, "accessModes": [], "versionChecking": false
    }))
    .unwrap();
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(saved.runtime);
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(chat.clone());
        s.sidebar_collapsed = true;
        s.overview_open = false;
        s.harnesses = vec![harness];
        s.chat_pages.insert(chat.clone(), loaded(page, turns));
        s
    });
    let shown = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| {
        let view = cx.new(|cx| WorkbenchView::new(shown, w, cx));
        gpui_component::Root::new(view, w, cx)
    });
    vcx.update(|_, cx| sage_gpui_shell::shell::register_keybindings(cx));
    settle(vcx);

    let trigger = vcx
        .debug_bounds("rewind-u-primary-turn-1")
        .expect("ancestor S1 rewind");
    vcx.simulate_click(trigger.center(), Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("rewind-choice-conv-primary-turn-1")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("rewind-choice-files-primary-turn-1")
            .is_some()
    );

    let conflict =
        "“src/lib.rs” changed since the agent's last edit. Rewind the conversation only.";
    state.update(vcx, |s, cx| {
        let entry = Some(("turn-1", conflict.into()));
        WorkbenchState::set_rewind_file_conflict(cx.entity_id(), &chat, entry);
        let page = std::sync::Arc::make_mut(&mut s.chat_pages.get_mut(&chat).unwrap().page);
        page.projection_revision = ProjectionRevision::new(2).unwrap();
        cx.notify();
    });
    settle(vcx);
    for width in [360.0, 720.0] {
        vcx.simulate_resize(gpui::size(px(width), px(760.0)));
        settle(vcx);
        let pane = vcx.debug_bounds("chat-pane-primary").unwrap();
        for selector in [
            "rewind-conflict-primary-turn-1",
            "rewind-conflict-conv-primary-turn-1",
        ] {
            let bounds = vcx.debug_bounds(selector).expect(selector);
            assert!(
                pane.contains(&bounds.origin) && pane.contains(&bounds.bottom_right()),
                "{width}: {selector} {bounds:?} outside {pane:?}"
            );
        }
    }
    let dismiss = vcx
        .debug_bounds("rewind-conflict-dismiss-primary-turn-1")
        .unwrap();
    vcx.simulate_click(dismiss.center(), Modifiers::default());
    settle(vcx);
    assert!(vcx.debug_bounds("rewind-conflict-primary-turn-1").is_none());
}
