//! Black-box contract tests for Transcript approvals & native Goal command dispatch.
//!
//! Contracts locked in:
//! 1. `build_approval_options(None)` offers `AllowOnce`, `ALLOW_ALWAYS`, and `DENY` (Browser / unspecified option kinds), while `Some(&[])` offers `DENY` only and `Some(&[AllowOnce])` offers `AllowOnce` + `DENY`.
//! 2. `BackendRuntime::build_goal_command_prompt` translates a `GoalCommand` into a protocol `Prompt` preserving `command_revision` and builtin `CommandMark`.

use sage_acp_core::{CommandSource, GoalCommand};
use sage_acp_protocol::contract::RequiredText;
use sage_acp_protocol::intent::PermissionOptionKind;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_gpui::agent::build_approval_options;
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
