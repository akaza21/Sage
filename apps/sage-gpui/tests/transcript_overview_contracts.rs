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
        summary: None,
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
