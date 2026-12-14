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
    use sage_domain::repository::{FileChange, RootRepositoryStatus};
    use sage_domain::resource::ResourceRef;
    use sage_gpui::agent::file_preview_has_changes;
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
        ("Browse".to_owned(), RightPaneLens::File)
    );

    // S-138: "Show changes" shows only when the exact root+path has a Git diff.
    let mut root = RootRepositoryStatus::unavailable("root-b", "");
    root.changes.push(FileChange {
        resource: ResourceRef {
            root_id: "root-b".into(),
            relative_path: "Cargo.toml".into(),
        },
        original_resource: None,
        index_status: " ".into(),
        worktree_status: "M".into(),
        additions: Some(2),
        deletions: Some(1),
        blob_hash: None,
    });
    let roots = vec![root];
    assert!(!file_preview_has_changes(
        &roots,
        &ResourceRef {
            root_id: "root-a".into(),
            relative_path: "Cargo.toml".into(),
        }
    ));
    assert!(file_preview_has_changes(
        &roots,
        &ResourceRef {
            root_id: "root-b".into(),
            relative_path: "Cargo.toml".into(),
        }
    ));
}
