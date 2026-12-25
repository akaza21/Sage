//! Black-box contract tests for `sage-ui-model`.
//!
//! Contracts locked in:
//! 1. `project_access_mode` truncates candidates to `MAX_ACCESS_MODES` and surfaces loud downgrades.
//! 2. `reduce_agent_chat_split` enforces max-2 persistent pairs, clamps `30..=70`, mirrors swap, rejects stale close, and returns survivor.
//! 3. `project_chat_rail_status` derives rail status, attention, live flag, and label.
//! 4. `project_chat_page` + `ChatViewModelCache` enforce G10 `editing_fallback`, adjacent tool rollups (cap 64),
//!    one row per `SwitchMode` (`H5`), and atomic `apply_delta` validation.
//! 5. `project_composer_view` enforces disabled-reason priority, transient-wait flags, 100 KB byte cap, send/queue/steer gating, and harness status.
//! 6. `reduce_editor_review` deduplicates and caps files at 300, tracks `active_resource` by full
//!    `(root_id, relative_path)` without cross-root collisions, syncs live files, and restores popover mode.
//! 7. `ItemContent::UserPrompt` projects initial prompts into `prompt_item_ids`, mid-turn steers into `working_item_ids`, and never blocks `final_answer_id`.
//! 8. `project_chat_page` and `ChatViewModelCache` treat `turns[0]` (newest-first) as latest, not `turns.last()`.

use sage_acp_core::{AccessDowngradeReason, GoalState, Unavailable, admitted_modes};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{ReadOnly, WorkspaceWrite},
    contract::{
        BoundedVec, EntityRevision, ProjectionRevision, RequiredText, RuntimeEpoch, SafeText,
        SageActivityId, SageAgentSessionId, SageChatId, SageItemId, SageProjectId, SageTurnId,
        SchemaVersionV1,
    },
    intent::{CapabilitySnapshotV1, RewindCapability},
    lifecycle::{ItemLifecycle as L, Residency, SessionState, ToolState as TS, TurnState as T},
};
use sage_acp_store::{
    AcpChatPage, ItemContent as IC, ItemOrigin, ItemProjection, ProjectionDeltaV1,
    ProjectionItemAppendV1, SessionProjection, SubagentPresentationOrigin, TextRole,
    ToolPresentation as TP, TurnProjection, TurnStatus,
};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    AgentChatSplitIntent as I, ChatViewModelCache, ComposerAvailabilityInput as CI,
    ComposerHarnessDiscoveryPhase as Phase, DeltaMismatch as DM, EditorChatPopoverMode as Pop,
    EditorReviewFile, EditorReviewIntent as RevI, EditorReviewScope as Scope, EditorReviewState,
    EnterEditorReviewPayload, ExpandedPopoverMode, MAX_ACCESS_MODES, MAX_EDITOR_REVIEW_FILES,
    MAX_EFFECTIVE_PROMPT_BYTES, MAX_TOOL_ROLLUP_ITEMS, RailAttention as A, RailSessionStatus as S,
    SESSION_PROMPT_REFUSAL, SubagentUiState, ToolRollupFamily, project_access_mode,
    project_chat_page, project_chat_rail_status, project_composer_view, reduce_agent_chat_split,
    reduce_editor_review, transcript_subagents,
};

fn rev(n: u64) -> EntityRevision {
    EntityRevision::new(n).unwrap()
}
fn lbl(s: &str) -> SafeText<512> {
    SafeText::new("l", s).unwrap()
}
fn ep1() -> RuntimeEpoch {
    RuntimeEpoch::new(1).unwrap()
}

fn item(id: &str, ord: u64, lc: L, ts: Option<TS>, content: IC) -> ItemProjection {
    ItemProjection {
        id: SageItemId::parse(id).unwrap(),
        project_id: SageProjectId::parse("p1").unwrap(),
        chat_id: SageChatId::parse("c1").unwrap(),
        session_id: SageAgentSessionId::parse("s1").unwrap(),
        turn_id: SageTurnId::parse("t1").unwrap(),
        runtime_epoch: ep1(),
        ordinal: ord,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: lc,
        revision: rev(1),
        created_at: 1,
        updated_at: 1,
        terminal_at: None,
        tool_state: ts,
        content,
    }
}

fn tool(id: &str, ord: u64, lc: L, st: TS, presentation: TP) -> ItemProjection {
    let c = IC::ToolCall {
        presentation,
        input_summary: None,
        output_summary: None,
    };
    item(id, ord, lc, Some(st), c)
}

fn asst(id: &str, ord: u64, lc: L, s: &str) -> ItemProjection {
    let text = SafeText::new("t", s).unwrap();
    item(
        id,
        ord,
        lc,
        None,
        IC::Text {
            role: TextRole::Assistant,
            text,
            phase: None,
        },
    )
}

fn page(state: T, items: Vec<ItemProjection>) -> AcpChatPage {
    let caps = CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("v", "1").unwrap(),
        new_session: true,
        resume_session: false,
        load_session: false,
        close_session: true,
        prompt: true,
        prompt_resources: false,
        prompt_images: false,
        cancel: true,
        rewind: RewindCapability::default(),
        native_session_compact: true,
        native_session_import: false,
        native_review: true,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: true,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: false,
        model_change_during_turn: false,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        config_count: 0,
    };
    let sid = SageAgentSessionId::parse("s1").unwrap();
    let sess = SessionProjection {
        id: sid.clone(),
        ordinal: 0,
        binding_id: RequiredText::new("b", "codex").unwrap(),
        model_id: None,
        state: SessionState::Active,
        residency: Residency::Hot,
        runtime_epoch: Some(ep1()),
        next_runtime_epoch: None,
        capabilities: caps,
        permission_requests: true,
        revision: rev(1),
        projection_revision: ProjectionRevision::new(1).unwrap(),
        legacy: false,
    };
    let turn = TurnProjection {
        conversation_target: false,
        attached_context: vec![],
        session_action: None,
        command: None,
        id: SageTurnId::parse("t1").unwrap(),
        session_id: sid.clone(),
        runtime_epoch: ep1(),
        ordinal: 0,
        state,
        revision: rev(1),
        created_at: 1,
        updated_at: 1,
        terminal_at: None,
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: vec![],
    };
    AcpChatPage {
        session_config: None,
        restored_session_config: None,
        session_config_notice: None,
        goal: GoalState::Unavailable,
        usage: false,
        session_surface: None,
        project_id: SageProjectId::parse("p1").unwrap(),
        chat_id: SageChatId::parse("c1").unwrap(),
        title: SafeText::new("t", "Chat").unwrap(),
        projection_revision: ProjectionRevision::new(1).unwrap(),
        current_session_id: Some(sid),
        sessions: BoundedVec::new("sessions", vec![sess]).unwrap(),
        turns: BoundedVec::new("turns", vec![turn]).unwrap(),
        next_cursor: None,
        forked_from: None,
        forked_from_turn_id: None,
        imported_history: false,
        child_projection_epoch: 0,
        session_notices: vec![],
    }
}

fn delta(offset: usize, txt: &str, r: u64) -> ProjectionDeltaV1 {
    ProjectionDeltaV1 {
        project_id: SageProjectId::parse("p1").unwrap(),
        chat_id: SageChatId::parse("c1").unwrap(),
        session_id: SageAgentSessionId::parse("s1").unwrap(),
        projection_revision: ProjectionRevision::new(2).unwrap(),
        turn_id: SageTurnId::parse("t1").unwrap(),
        turn_revision: Some(rev(2)),
        items: vec![],
        item_appends: vec![ProjectionItemAppendV1 {
            item_id: SageItemId::parse("txt").unwrap(),
            revision: rev(r),
            field: "text",
            offset,
            append_text: txt.into(),
            updated_at: 2,
        }],
    }
}

#[test]
fn access_split_and_rail_status_contracts() {
    let ro = admitted_modes("pi-rpc", false, Err(Unavailable::Missing));
    let many: Vec<_> = std::iter::repeat_n(ro[0].clone(), MAX_ACCESS_MODES + 2).collect();
    let vm = project_access_mode(&many, Some(WorkspaceWrite), Some(ReadOnly));
    assert_eq!(vm.effective, Some(ReadOnly));
    assert_eq!(vm.candidates.as_slice().len(), MAX_ACCESS_MODES);
    assert_eq!(
        vm.downgrade.unwrap().reason,
        AccessDowngradeReason::NotAdmittedByHarness
    );

    let run = |cur, i| reduce_agent_chat_split("p", cur, i);
    let side = |a: &str, b: &str| I::OpenToSide {
        focused_chat_id: a.into(),
        target_chat_id: b.into(),
    };
    for (a, b) in [("a", "a"), ("a", "side-1"), ("sub-1", "b")] {
        assert!(!run(None, side(a, b)).changed);
    }
    let open = run(None, side("a", "b")).pair.unwrap();
    let res = run(Some(&open), I::SetPercent { split_percent: 95 })
        .pair
        .unwrap();
    let sw = run(Some(&res), I::SwapPanes).pair.unwrap();
    assert_eq!(
        (
            &*sw.primary_chat_id,
            &*sw.secondary_chat_id,
            sw.split_percent
        ),
        ("b", "a", 30)
    );
    let stale = I::CloseSlot {
        closing_chat_id: "x".into(),
    };
    assert!(!run(Some(&sw), stale).changed);
    let cl = run(
        Some(&sw),
        I::CloseSlot {
            closing_chat_id: "b".into(),
        },
    );
    assert_eq!((cl.pair, cl.survivor.as_deref()), (None, Some("a")));

    for (t, exp) in [
        (None, (S::Idle, None, "", false)),
        (
            Some((T::Completed, false, true, false)),
            (S::Working, None, "Working…", true),
        ),
        (
            Some((T::WaitingApproval, false, false, false)),
            (S::Waiting, Some(A::Approval), "Needs input", true),
        ),
        (
            Some((T::WaitingUser, false, false, false)),
            (S::Waiting, Some(A::Input), "Needs input", true),
        ),
        (
            Some((T::Failed, true, false, false)),
            (S::Failed, Some(A::SignIn), "Sign in", false),
        ),
        (
            Some((T::DeliveryUnknown, false, false, false)),
            (S::Failed, None, "Failed", false),
        ),
        (
            Some((T::Cancelled, false, false, false)),
            (S::Idle, None, "", false),
        ),
        (
            Some((T::Interrupted, false, false, false)),
            (S::Interrupted, None, "Interrupted", false),
        ),
        (
            Some((T::Failed, false, false, true)),
            (S::Interrupted, None, "Interrupted", false),
        ),
    ] {
        let ts = t.map(
            |(state, sign_in, background, interrupted_on_close)| TurnStatus {
                state,
                updated_at: 1,
                created_at: 1,
                terminal_at: None,
                sign_in,
                background,
                interrupted_on_close,
                terminal_reason: None,
            },
        );
        let r = project_chat_rail_status(ts.as_ref());
        assert_eq!((r.status, r.attention, r.label, r.live), exp);
        assert_eq!(r.with_open_request(None), r);
        let asked = r.with_open_request(Some(A::Input));
        assert_eq!(
            (asked.status, asked.attention, asked.label, asked.live),
            (S::Waiting, Some(A::Input), "Needs input", true)
        );
    }
}

#[test]
fn chat_turn_composer_and_editor_review_contracts() {
    let diff = item(
        "d",
        1,
        L::Streaming,
        None,
        IC::FileChangeDiff {
            changes: BoundedVec::default(),
            truncated: false,
        },
    );
    assert!(project_chat_page(&page(T::Running, vec![diff.clone()])).turns[0].editing_fallback);
    for st in [TS::Pending, TS::InProgress, TS::WaitingForApproval] {
        let ep = TP::Edit {
            label: lbl("Edit"),
            resources: BoundedVec::default(),
            additions: None,
            deletions: None,
            preview_hunk: None,
        };
        let vm = project_chat_page(&page(
            T::Running,
            vec![diff.clone(), tool("e", 2, L::Started, st, ep)],
        ));
        assert!(!vm.turns[0].editing_fallback && !vm.compact_available && !vm.review_available);
        assert_eq!(
            vm.cancellable_turn_id.as_ref().map(|x| x.as_str()),
            Some("t1")
        );
    }

    let rp = || TP::Read {
        label: lbl("Read"),
        resources: BoundedVec::default(),
        line_start: None,
        line_end: None,
    };
    let mut reads: Vec<_> = (0..(MAX_TOOL_ROLLUP_ITEMS + 2))
        .map(|i| {
            tool(
                &format!("r{i}"),
                i as u64 + 1,
                L::Completed,
                TS::Completed,
                rp(),
            )
        })
        .collect();
    reads.push(asst("ans", 200, L::Completed, "ok"));
    let settled = project_chat_page(&page(T::Completed, reads));
    let t0 = &settled.turns[0];
    assert!(
        settled.compact_available
            && settled.review_available
            && settled.cancellable_turn_id.is_none()
    );
    assert_eq!(t0.final_answer_id.as_ref().map(|x| x.as_str()), Some("ans"));
    assert_eq!(
        (t0.item_count as usize, t0.first_item_ordinal),
        (MAX_TOOL_ROLLUP_ITEMS + 3, Some(1))
    );
    let r0 = &t0.tool_rollups[0];
    assert_eq!(
        (
            t0.tool_rollups.len(),
            r0.family,
            r0.label.as_str(),
            r0.item_ids.len()
        ),
        (
            2,
            ToolRollupFamily::Explore,
            "Explored files",
            MAX_TOOL_ROLLUP_ITEMS
        )
    );

    // H5: consecutive mode switches stay separate mode-change rows, never one folded group.
    let mode = |id: &str, ord: u64, label: &str| {
        let switch = TP::SwitchMode {
            label: lbl(label),
            mode_id: None,
            mode_label: None,
            plan_markdown: None,
        };
        tool(id, ord, L::Completed, TS::Completed, switch)
    };
    let modes = vec![
        mode("m1", 1, "Enter plan mode"),
        mode("m2", 2, "Ready to code?"),
    ];
    let rollups = &project_chat_page(&page(T::Completed, modes)).turns[0].tool_rollups;
    let rows: Vec<_> = rollups
        .iter()
        .map(|r| (r.label.as_str(), r.item_ids.len()))
        .collect();
    assert_eq!(rows, [("Enter plan mode", 1), ("Ready to code?", 1)]);

    let read = |id: &str, ord: u64| tool(id, ord, L::Completed, TS::Completed, rp());
    let plan = IC::Plan {
        entries: BoundedVec::default(),
        markdown: Some(SafeText::new("plan", "# Plan").unwrap()),
    };
    let around_a_plan = vec![
        read("before", 1),
        item("plan", 2, L::Completed, None, plan),
        read("after", 3),
        asst("ans", 4, L::Completed, "ok"),
    ];
    let planned = project_chat_page(&page(T::Completed, around_a_plan));
    let groups: Vec<_> = (planned.turns[0].tool_rollups.iter())
        .map(|group| {
            group
                .item_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(groups, [["before"], ["after"]], "a plan ends the group");

    let mut p = page(T::Running, vec![asst("txt", 1, L::Streaming, "hi ")]);
    let mut cache = ChatViewModelCache::new();
    let v0 = cache.apply_page(&p);
    assert!(v0.turns[0].tool_rollups.is_empty());
    // Live tool-call item appended while `turn.revision` is unchanged must invalidate cache.
    let p_with_tool = page(
        T::Running,
        vec![
            asst("txt", 1, L::Streaming, "hi "),
            tool("t-live", 2, L::Started, TS::InProgress, rp()),
        ],
    );
    let v1 = cache.apply_page(&p_with_tool);
    assert_eq!(v1.turns[0].tool_rollups.len(), 1);
    assert!(v1.turns[0].tool_rollups[0].live);
    let _ = cache.apply_page(&p);
    let ok = cache.apply_delta(&mut p, &delta(3, "there", 2)).unwrap();
    assert_eq!(ok.turns[0].revision, rev(2));
    let mut bad = delta(8, "x", 3);
    bad.chat_id = SageChatId::parse("other").unwrap();
    for (d, err) in [
        (delta(0, "x", 3), DM::OffsetMismatch),
        (delta(8, "x", 1), DM::RevisionRegression),
        (delta(8, &"a".repeat(262_140), 3), DM::AppendTooLarge),
        (bad, DM::OwnerMismatch),
    ] {
        assert_eq!(cache.apply_delta(&mut p, &d).unwrap_err(), err);
    }

    let base = CI {
        available_binding: true,
        harness_available: true,
        harness_discovery_phase: Phase::Ready,
        selected_harness_name: Some("Codex".into()),
        use_native_acp: true,
        session_state: Some(SessionState::Active),
        session_can_steer: true,
        effective_prompt_bytes: 12,
        ..Default::default()
    };
    let ready = project_composer_view(&base);
    assert!(ready.disabled_reason.is_none() && ready.can_send && ready.harness_status == "Live");
    let act = project_composer_view(&CI {
        active_turn: true,
        ..base.clone()
    });
    assert!(act.is_transient_wait && !act.can_send && act.can_queue && act.can_steer);
    let big = CI {
        effective_prompt_bytes: MAX_EFFECTIVE_PROMPT_BYTES + 1,
        ..base.clone()
    };
    assert!(
        project_composer_view(&big)
            .disabled_reason
            .unwrap()
            .contains("101 of 100 KB")
    );
    let no_p = CI {
        session_can_prompt: false,
        ..base
    };
    assert_eq!(
        project_composer_view(&no_p).disabled_reason.as_deref(),
        Some(SESSION_PROMPT_REFUSAL)
    );

    let mk_f = |p: &str| {
        EditorReviewFile::from(ResourceRef {
            root_id: "r1".into(),
            relative_path: p.into(),
        })
    };
    let mut files: Vec<_> = (0..(MAX_EDITOR_REVIEW_FILES + 5))
        .map(|i| mk_f(&format!("f{i}.rs")))
        .collect();
    files.insert(1, mk_f("f0.rs"));
    let enter = EnterEditorReviewPayload {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        scope: Some(Scope::ThisChat),
        files,
        popover_mode: Some(Pop::Docked),
        ..Default::default()
    };
    let s1 = reduce_editor_review(&EditorReviewState::default(), RevI::Enter(Box::new(enter)));
    let sess = s1.session.as_ref().unwrap();
    let wire = serde_json::to_string(&s1).unwrap();
    let r1_f0 = ResourceRef {
        root_id: "r1".into(),
        relative_path: "f0.rs".into(),
    };
    let r2_f0 = ResourceRef {
        root_id: "r2".into(),
        relative_path: "f0.rs".into(),
    };
    assert!(wire.contains("\"additions\":null") && wire.contains("\"deletions\":null"));
    assert_eq!(
        (sess.files.len(), sess.active_resource.as_ref()),
        (MAX_EDITOR_REVIEW_FILES, Some(&r1_f0))
    );
    let s1b = reduce_editor_review(
        &s1,
        RevI::SetActiveResource {
            active_resource: Some(r2_f0.clone()),
        },
    );
    assert_eq!(
        s1b.session.as_ref().unwrap().active_resource.as_ref(),
        Some(&r2_f0)
    );
    let sync = RevI::SyncFiles {
        turn_id: Some("t2".into()),
        turn_files: vec![EditorReviewFile::from(r2_f0.clone())],
        chat_files: vec![mk_f("f0.rs"), EditorReviewFile::from(r2_f0)],
    };
    let synced = reduce_editor_review(&s1b, sync);
    let ss = synced.session.as_ref().unwrap();
    assert_eq!(
        (
            ss.turn_id.as_deref(),
            ss.files.len(),
            ss.chat_files.as_ref().map(Vec::len),
            ss.scope
        ),
        (Some("t2"), 1, Some(2), Scope::ThisChat)
    );
    assert_eq!(s1.last_expanded_popover_mode, ExpandedPopoverMode::Docked);
    let show_as = |popover_mode| RevI::SetPopoverMode { popover_mode };
    let s2 = reduce_editor_review(&s1, show_as(Pop::Pill));
    assert_eq!(s2.session.as_ref().unwrap().popover_mode, Pop::Pill);
    assert_eq!(s2.last_expanded_popover_mode, ExpandedPopoverMode::Docked);
    assert!(reduce_editor_review(&s2, RevI::Clear).session.is_none());
}

#[test]
fn user_prompt_projection_and_newest_first_is_latest_contracts() {
    let user_prompt = |id: &str, ord: u64, text: &str| {
        item(
            id,
            ord,
            L::Completed,
            None,
            IC::UserPrompt {
                text: SafeText::new("text", text).unwrap(),
            },
        )
    };
    let turn_items = vec![
        user_prompt("up-init", 1, "Initial task"),
        asst("a1", 2, L::Completed, "Working reply"),
        user_prompt("up-steer", 3, "Also check edge case"),
    ];
    let vm = project_chat_page(&page(T::Completed, turn_items));
    let t0 = &vm.turns[0];
    assert_eq!(
        t0.prompt_item_ids
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>(),
        vec!["up-init"]
    );
    assert_eq!(
        t0.working_item_ids
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>(),
        vec!["up-steer"]
    );
    assert_eq!(
        t0.final_answer_id.as_ref().map(|id| id.as_str()),
        Some("a1")
    );

    // Multi-turn newest-first page: `turns[0]` is newest (gets `is_latest` -> `has_footer`),
    // while older non-terminal `turns[1]` with no final text/fallback does not.
    let mut multi = page(T::Running, vec![]);
    let mut older_turn = multi.turns.as_slice()[0].clone();
    older_turn.id = SageTurnId::parse("t0").unwrap();
    older_turn.ordinal = 0;
    let mut newest_turn = multi.turns.as_slice()[0].clone();
    newest_turn.id = SageTurnId::parse("t2").unwrap();
    newest_turn.ordinal = 1;
    multi.turns = BoundedVec::new("turns", vec![newest_turn, older_turn]).unwrap();

    let direct = project_chat_page(&multi);
    assert!(
        direct.turns[0].has_footer,
        "newest turn (index 0) must be latest"
    );
    assert!(
        !direct.turns[1].has_footer,
        "older turn (index 1) must not be latest"
    );

    let mut cache = ChatViewModelCache::new();
    let cached = cache.apply_page(&multi);
    assert!(
        cached.turns[0].has_footer,
        "cached newest turn (index 0) must be latest"
    );
    assert!(
        !cached.turns[1].has_footer,
        "cached older turn (index 1) must not be latest"
    );
}

#[test]
fn codex_steps_become_one_named_subagent_per_child_with_its_newest_state() {
    let text = |value: &str| SafeText::new("t", value).unwrap();
    let step = |ord: u64, name: &str, operation: &str, activity: Option<&str>, states: &[_]| {
        let states: Vec<(&str, &str, &str)> = states.to_vec();
        let keys = states.iter().map(|(child, _, _)| lbl(child)).collect();
        let names = states.iter().map(|(_, name, _)| lbl(name)).collect();
        let states = states.iter().map(|(child, _, s)| (lbl(child), text(s)));
        let content = IC::Collaboration {
            activity_id: None,
            label: lbl(name),
            summary: SafeText::new("s", "").unwrap(),
            receiver_labels: BoundedVec::new("n", names).unwrap(),
            operation: Some(SafeText::new("o", operation).unwrap()),
            agent_key: activity.map(lbl),
            agent_keys: BoundedVec::new("k", keys).unwrap(),
            agent_states: BoundedVec::new("s", states.collect()).unwrap(),
            untimed_agents: Vec::new(),
            current_agents: Vec::new(),
            model: None,
            reasoning_effort: None,
        };
        let mut step = item(&format!("i{ord}"), ord, L::Completed, None, content);
        step.updated_at = ord as i64;
        step
    };
    let spawned = |child| [(child, "", "pendingInit")];
    let first = vec![
        step(1, "spawnAgent", "spawnAgent", None, &spawned("a")),
        step(2, "read_notes", "started", Some("a"), &[]),
        step(3, "spawnAgent", "spawnAgent", None, &spawned("b")),
        step(4, "listAgents", "listAgents", None, &[]),
        step(5, "check_links", "started", Some("c"), &[]),
    ];
    let waited = [("a", "read_notes", "completed"), ("b", "", "errored")];
    let second = vec![step(6, "wait", "wait", None, &waited)];
    let shown = |turns: &[&[ItemProjection]]| -> Vec<_> {
        transcript_subagents(turns.iter().copied(), Default::default())
            .into_iter()
            .map(|child| (child.item_id, child.label, child.state))
            .collect()
    };
    let row = |id: &str, name: &str, state| (id.to_owned(), name.to_owned(), state);
    assert_eq!(
        shown(&[&first]),
        [
            row("i2", "read_notes", SubagentUiState::Running),
            row("i3", "Subagent", SubagentUiState::Starting),
            row("i5", "check_links", SubagentUiState::Running),
        ]
    );
    let ended = [
        row("i2", "read_notes", SubagentUiState::Completed),
        row("i6", "Subagent", SubagentUiState::Failed),
        row("i5", "check_links", SubagentUiState::Running),
    ];
    assert_eq!(shown(&[&second, &first]), ended);
}

#[test]
fn a_sage_subagent_without_its_own_row_shows_what_its_start_says() {
    let shown = |state, child: Option<&str>| {
        let start = TP::Subagent {
            label: lbl("Reader"),
            activity_id: child.map(|id| SageActivityId::parse(id).unwrap()),
            task_lifecycle: None,
            origin: SubagentPresentationOrigin::SageRun,
        };
        let call = [tool("call", 1, L::Started, state, start)];
        transcript_subagents([&call[..]], Default::default())[0].state
    };
    assert_eq!(shown(TS::InProgress, None), SubagentUiState::Running);
    assert_eq!(
        shown(TS::WaitingForApproval, None),
        SubagentUiState::WaitingApproval
    );
    assert_eq!(shown(TS::Completed, None), SubagentUiState::Unknown);
    assert_eq!(shown(TS::InProgress, Some("r")), SubagentUiState::Unknown);
}

#[test]
fn a_child_agent_that_never_started_is_not_listed() {
    for (state, listed) in [
        (TS::Failed, false),
        (TS::Declined, false),
        (TS::Completed, true),
        (TS::InProgress, true),
    ] {
        let spawn = tool(
            "spawn",
            1,
            L::Completed,
            state,
            TP::Subagent {
                label: lbl("Count the files"),
                activity_id: None,
                task_lifecycle: None,
                origin: sage_acp_store::SubagentPresentationOrigin::SageRun,
            },
        );
        let row = SubagentUiState::of_sage_run_call(None, &spawn).label();
        assert_eq!(row != "Not started", listed, "{state:?}");
        let found = transcript_subagents([&[spawn][..]], Default::default());
        assert_eq!(found.len(), usize::from(listed), "{state:?}");
    }
}
