//! Black-box contract tests for Transcript approvals, tool-call presentation formatting, and Goal dispatch.
//!
//! Contracts locked in:
//! 1. `build_approval_options(None)` offers `AllowOnce`, `ALLOW_ALWAYS`, and `DENY`, while `Some(&[])` offers `DENY` only and `Some(&[AllowOnce])` offers `AllowOnce` + `DENY`.
//! 2. `BackendRuntime::build_goal_command_prompt` translates a `GoalCommand` into a protocol `Prompt` preserving `command_revision` and builtin `CommandMark`.
//! 3. MCP-labeled tool calls classify into `ToolFamily::Mcp` without `$ ` shell prefixes, and generic `"Read file"` rows resolve concise targets from unavailable locations or `input_summary`.

use sage_acp_core::{CommandSource, GoalCommand};
use sage_acp_protocol::contract::{BoundedVec, RequiredText, SafeText};
use sage_acp_protocol::intent::{
    PermissionOptionKind, SafeResourceLocation, UnavailableResourceReason,
};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::ToolPresentation;
use sage_gpui::agent::build_approval_options;
use sage_gpui::agent::transcript_format::{
    ToolFamily, format_file_tool_display, format_shell_header_line, is_mcp_tool_label, tool_family,
};
use sage_gpui::runtime::BackendRuntime;

#[test]
fn approval_options_none_and_explicit_contracts() {
    let none_opts = build_approval_options(None);
    assert_eq!(none_opts.len(), 3);
    assert_eq!(
        (none_opts[0].num, &none_opts[0].decision),
        ("1", &PermissionDecision::AllowOnce)
    );
    assert_eq!(
        (none_opts[1].num, &none_opts[1].decision),
        ("2", &PermissionDecision::ALLOW_ALWAYS)
    );
    assert_eq!(
        (none_opts[2].num, &none_opts[2].decision),
        ("3", &PermissionDecision::DENY)
    );

    let empty_opts = build_approval_options(Some(&[]));
    assert_eq!(empty_opts.len(), 1);
    assert_eq!(
        (empty_opts[0].num, &empty_opts[0].decision),
        ("1", &PermissionDecision::DENY)
    );

    let once_opts = build_approval_options(Some(&[PermissionOptionKind::AllowOnce]));
    assert_eq!(once_opts.len(), 2);
    assert_eq!(once_opts[0].decision, PermissionDecision::AllowOnce);
    assert_eq!(once_opts[1].decision, PermissionDecision::DENY);
}

#[test]
fn goal_command_prompt_dispatch_contract() {
    let pause_cmd = GoalCommand {
        name: RequiredText::new("name", "goal").unwrap(),
        input: RequiredText::new("input", "pause").unwrap(),
        revision: 42,
    };
    let prompt = BackendRuntime::build_goal_command_prompt(&pause_cmd).unwrap();
    assert_eq!(prompt.as_str(), "/goal pause");
    assert_eq!(prompt.command_revision, Some(42));
    let mark = prompt.command.expect("builtin command mark required");
    assert_eq!(mark.name, "goal");
    assert_eq!(mark.source, CommandSource::Builtin);
}

#[test]
fn mcp_and_file_tool_display_contracts() {
    let mcp_exec = ToolPresentation::Execute {
        label: SafeText::new("label", "MCP Tool sage_list_artifacts").unwrap(),
        display_command: None,
        cwd: None,
        exit_code: None,
        output_tail: None,
        output_truncated: false,
        output_head: None,
        output_total_bytes: None,
        output_omitted_bytes: None,
        output_omitted_lines: None,
        output_spill: None,
        resources: BoundedVec::new("resources", vec![]).unwrap(),
        activity: Default::default(),
    };
    assert!(is_mcp_tool_label("MCP Tool sage_list_artifacts"));
    assert_eq!(tool_family(&mcp_exec), ToolFamily::Mcp);
    assert_eq!(
        format_shell_header_line("MCP Tool desktop_version", true),
        ("desktop_version".to_owned(), false)
    );
    assert_eq!(
        format_shell_header_line("$ git status", false),
        ("git status".to_owned(), false)
    );

    let unavailable = vec![SafeResourceLocation::Unavailable {
        reason: UnavailableResourceReason::Foreign,
        label: SafeText::new("label", r"C:\Users\Pragyash\notes\plan.md").unwrap(),
        display_resource: None,
    }];
    assert_eq!(
        format_file_tool_display("Read file", "Read", &unavailable, None),
        "Read …/Pragyash/notes/plan.md"
    );
    assert_eq!(
        format_file_tool_display(
            "Read file",
            "Read",
            &[],
            Some(r#"{"path":"apps/sage-gpui/src/main.rs"}"#),
        ),
        "Read apps/sage-gpui/src/main.rs"
    );
    assert_eq!(
        format_file_tool_display(
            "Read file",
            "Reading",
            &[],
            Some("TargetFile=src/lib.rs, limit=50"),
        ),
        "Reading src/lib.rs"
    );
}

#[test]
fn s125_s126_s138_overview_tasks_files_and_file_preview_diff_gate_contracts() {
    use sage_acp_store::{PlanEntry, PlanEntryState};
    use sage_gpui::shell::{format_overview_tasks_pill, overview_files_surface_action};
    use sage_gpui::state::RightPaneLens;

    // S-125: a dead turn with step 1 InProgress renders Stopped, never active "1 of 4".
    let step = |label: &str, state: PlanEntryState| PlanEntry {
        label: SafeText::new("planStep", label).expect("plan label"),
        state,
    };
    let steps = vec![
        step("Inspect", PlanEntryState::InProgress),
        step("Edit", PlanEntryState::Pending),
        step("Verify", PlanEntryState::Pending),
        step("Summarize", PlanEntryState::Pending),
    ];
    assert_eq!(format_overview_tasks_pill(&steps, false), "1 of 4");
    assert_eq!(format_overview_tasks_pill(&steps, true), "0 of 4 · Stopped");

    // S-126: Overview Files labels changed files ("N changed") and opens Changes (not empty Home).
    assert_eq!(
        overview_files_surface_action(3),
        ("3 changed".to_owned(), RightPaneLens::Changes)
    );
    assert_eq!(
        overview_files_surface_action(0),
        ("Browse".to_owned(), RightPaneLens::Files)
    );

    // X3 / U3 / S-126: single documented rule — only FileChangeDiff items and Completed (or
    // legacy None) edit ToolCalls appear in Overview/Changes. Pending/WaitingForApproval/Failed/
    // Cancelled tool calls without a FileChangeDiff are excluded even when carrying proposed counts,
    // while multi-edit completed files sum their fallback counts.
    {
        use sage_acp_protocol::contract::{
            BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageItemId, SageRootId,
            SageTurnId,
        };
        use sage_acp_protocol::intent::{SafeResourceLocation, SafeResourceRef};
        use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
        use sage_acp_store::{
            FileChangeProjection, FileOperation, FilePairState, ItemContent, ItemOrigin,
            ItemProjection, ToolPresentation, TurnProjection,
        };
        use sage_domain::repository::FileChange;
        use sage_domain::resource::ResourceRef;
        use sage_gpui::runtime::BackendRuntime;
        use sage_gpui::state::{LoadedChat, chat_edited_files};
        use sage_ui_model::ChatViewModelCache;

        let base = std::env::temp_dir().join(format!("sage-u3-{}", uuid::Uuid::new_v4()));
        let (profile, repo) = (base.join("profile"), base.join("repo"));
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let rt = BackendRuntime::open_in(profile).expect("open runtime");
        let proj = rt.create_project(&repo).unwrap().project.unwrap();
        let chat_id = rt.create_chat(&proj.id).unwrap();
        let mut page = rt.load_chat_page(&proj.id, &chat_id).unwrap();
        let (pid, cid) = (page.project_id.clone(), page.chat_id.clone());
        let sid = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
        let tid = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
        let mk_item =
            |ord: u64, lc: ItemLifecycle, state: Option<ToolState>, content: ItemContent| {
                ItemProjection {
                    id: SageItemId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
                    project_id: pid.clone(),
                    chat_id: cid.clone(),
                    session_id: sid.clone(),
                    turn_id: tid.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: ord,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: lc,
                    tool_state: state,
                    revision: EntityRevision::new(1).unwrap(),
                    created_at: 10,
                    updated_at: 20,
                    terminal_at: (lc == ItemLifecycle::Completed).then_some(20),
                    content,
                }
            };
        let res_loc = |rel: &str| SafeResourceLocation::Resource {
            resource: SafeResourceRef {
                root_id: SageRootId::parse("root-a").unwrap(),
                relative_path: SafeText::new("rel", rel).unwrap(),
            },
        };
        let make_edit =
            |ord: u64, state: ToolState, rel: &str, counts: (Option<u64>, Option<u64>)| {
                mk_item(
                    ord,
                    ItemLifecycle::Completed,
                    Some(state),
                    ItemContent::ToolCall {
                        presentation: ToolPresentation::Edit {
                            label: SafeText::new("label", format!("Edited {rel}")).unwrap(),
                            resources: BoundedVec::new("res", vec![res_loc(rel)]).unwrap(),
                            additions: counts.0,
                            deletions: counts.1,
                            preview_hunk: None,
                        },
                        input_summary: None,
                        output_summary: None,
                    },
                )
            };
        let make_diff =
            |ord: u64, lc: ItemLifecycle, state: Option<ToolState>, rel: &str, a: u32, d: u32| {
                mk_item(
                    ord,
                    lc,
                    state,
                    ItemContent::FileChangeDiff {
                        changes: BoundedVec::new(
                            "chs",
                            vec![FileChangeProjection {
                                resource: res_loc(rel),
                                operation: FileOperation::Updated,
                                original_resource: None,
                                summary: SafeText::new("sum", format!("+{a} -{d}")).unwrap(),
                                additions: Some(a),
                                deletions: Some(d),
                                pair_state: FilePairState::Unavailable,
                                snapshot_revision: 0,
                                old_bytes: None,
                                new_bytes: None,
                                content_digest: None,
                            }],
                        )
                        .unwrap(),
                        truncated: false,
                    },
                )
            };
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: tid.clone(),
            session_id: sid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 10,
            updated_at: 20,
            terminal_at: Some(20),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new(
                "items",
                vec![
                    make_edit(1, ToolState::Failed, "src/rejected.rs", (Some(4), Some(1))),
                    make_edit(
                        2,
                        ToolState::WaitingForApproval,
                        "src/pending_approval.rs",
                        (Some(9), Some(2)),
                    ),
                    make_edit(3, ToolState::Cancelled, "src/cancelled.rs", (None, None)),
                    // Y2: Codex pending-approval and declined FileChangeDiffs must be excluded.
                    make_diff(
                        4,
                        ItemLifecycle::Started,
                        Some(ToolState::WaitingForApproval),
                        "src/codex_pending.rs",
                        5,
                        1,
                    ),
                    make_diff(
                        5,
                        ItemLifecycle::Completed,
                        Some(ToolState::Declined),
                        "src/codex_declined.rs",
                        3,
                        2,
                    ),
                    make_diff(
                        9,
                        ItemLifecycle::Completed,
                        Some(ToolState::Failed),
                        "src/failed_diff.rs",
                        4,
                        1,
                    ),
                    // Y2: completed Edit tool + matching FileChangeDiff in same turn must NOT double-count.
                    make_edit(6, ToolState::Completed, "src/kept.rs", (Some(3), Some(1))),
                    make_diff(
                        7,
                        ItemLifecycle::Completed,
                        Some(ToolState::Completed),
                        "src/kept.rs",
                        3,
                        1,
                    ),
                    make_diff(
                        8,
                        ItemLifecycle::Completed,
                        Some(ToolState::Cancelled),
                        "src/written_cancel.rs",
                        2,
                        1,
                    ),
                    // Y2 P3-5: two distinct completed edits without diffs accumulate counts.
                    make_edit(10, ToolState::Completed, "src/multi.rs", (Some(2), Some(1))),
                    make_edit(11, ToolState::Completed, "src/multi.rs", (Some(3), Some(4))),
                ],
            )
            .unwrap(),
            activities: BoundedVec::new("acts", Vec::new()).unwrap(),
            browser_operations: BoundedVec::new("ops", Vec::new()).unwrap(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        };
        page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
        let mut cache = ChatViewModelCache::new();
        let view = cache.apply_page(&page).clone();
        let loaded = LoadedChat { page, cache, view };
        let listed = chat_edited_files(&proj.id, &loaded, false, &[]);
        assert_eq!(
            listed.len(),
            3,
            "only completed writes + written diffs appear (pending/declined/failed excluded)"
        );
        assert_eq!(listed[0].resource.relative_path, "src/kept.rs");
        assert_eq!(
            (listed[0].additions, listed[0].deletions),
            (Some(3), Some(1)),
            "Y2: tool + matching diff in same turn must not double-count"
        );
        assert_eq!(listed[1].resource.relative_path, "src/written_cancel.rs");
        assert_eq!(listed[2].resource.relative_path, "src/multi.rs");
        assert_eq!(
            (listed[2].additions, listed[2].deletions),
            (Some(5), Some(5)),
            "Y2: two distinct completed edits to the same file accumulate counts"
        );
        assert_eq!(
            overview_files_surface_action(listed.len()),
            ("3 changed".to_owned(), RightPaneLens::Changes)
        );
        // With authoritative Git counts present, Git counts win without summing duplicates.
        let repo_git = [FileChange {
            resource: ResourceRef {
                root_id: "root-a".into(),
                relative_path: "src/kept.rs".into(),
            },
            original_resource: None,
            index_status: "unchanged".into(),
            worktree_status: "modified".into(),
            additions: Some(10),
            deletions: Some(2),
            blob_hash: None,
        }];
        let with_git = chat_edited_files(&proj.id, &loaded, false, &repo_git);
        assert_eq!(
            (with_git[0].additions, with_git[0].deletions),
            (Some(10), Some(2))
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn a_tool_call_that_waits_or_was_refused_is_not_reported_as_done() {
    use sage_acp_protocol::contract::{
        EntityRevision, RuntimeEpoch, SageAgentSessionId, SageItemId, SageTurnId,
    };
    use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState};
    use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection};
    use sage_gpui::agent::transcript_display_prefs::{
        group_summary_label, latest_working_item_preview,
    };
    use sage_gpui::agent::transcript_format::{file_tool_line, group_tool_runs};
    use sage_workbench_store::TranscriptDisplayPrefs;

    let base = std::env::temp_dir().join(format!("sage-refused-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(base.join("repo")).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let project = rt
        .create_project(&base.join("repo"))
        .unwrap()
        .project
        .unwrap();
    let chat = rt.create_chat(&project.id).unwrap();
    let page = rt.load_chat_page(&project.id, &chat).unwrap();
    let id = || uuid::Uuid::new_v4().to_string();
    let edit = ToolPresentation::Edit {
        label: SafeText::new("label", "Edited u/lines.txt").unwrap(),
        resources: BoundedVec::default(),
        additions: None,
        deletions: None,
        preview_hunk: None,
    };
    let run = ToolPresentation::Think {
        label: SafeText::new("label", "cargo test").unwrap(),
    };
    let item = |presentation: &ToolPresentation, state| ItemProjection {
        id: SageItemId::parse(id()).unwrap(),
        project_id: page.project_id.clone(),
        chat_id: page.chat_id.clone(),
        session_id: SageAgentSessionId::parse(id()).unwrap(),
        turn_id: SageTurnId::parse(id()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Streaming,
        tool_state: Some(state),
        revision: EntityRevision::new(1).unwrap(),
        created_at: 10,
        updated_at: 20,
        terminal_at: None,
        content: ItemContent::ToolCall {
            presentation: presentation.clone(),
            input_summary: None,
            output_summary: None,
        },
    };
    let preview = |presentation, state| {
        latest_working_item_preview(
            &[&item(presentation, state)],
            TranscriptDisplayPrefs::default(),
        )
        .unwrap()
    };
    for (state, row, edit_line, run_line) in [
        (
            ToolState::WaitingForApproval,
            "Wants to edit u/lines.txt",
            "Wants to edit u/lines.txt",
            "cargo test · waiting for approval",
        ),
        (
            ToolState::Declined,
            "Edit u/lines.txt",
            "Edit u/lines.txt · declined",
            "cargo test · declined",
        ),
        (
            ToolState::InProgress,
            "Editing u/lines.txt",
            "Editing u/lines.txt",
            "cargo test",
        ),
        (
            ToolState::Completed,
            "Edited u/lines.txt",
            "Edited u/lines.txt",
            "cargo test",
        ),
    ] {
        assert_eq!(
            file_tool_line(&edit, Some(state), None).as_deref(),
            Some(row)
        );
        assert_eq!(preview(&edit, state), edit_line);
        assert_eq!(preview(&run, state), run_line);
    }
    let group = |states: [ToolState; 2]| {
        let items = states.map(|state| item(&edit, state));
        group_summary_label(&group_tool_runs(&items.each_ref())[0], false)
    };
    assert_eq!(
        group([ToolState::Completed, ToolState::Declined]),
        "Edited 1 file, 1 declined"
    );
    assert_eq!(
        group([ToolState::Declined, ToolState::Declined]),
        "2 requests declined"
    );
    drop(rt);
    let _ = std::fs::remove_dir_all(base);
}
