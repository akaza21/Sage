mod chat_turns;
mod project_with_chat;

use project_with_chat::ProjectWithChat;
use sage_acp_core::{CommandSource, GoalCommand};
use sage_acp_protocol::contract::{BoundedVec, RequiredText, SafeText, SageRootId};
use sage_acp_protocol::intent::{PermissionOptionKind, SafeResourceLocation, SafeResourceRef};
use sage_acp_protocol::lifecycle::{ToolState, TurnState};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{
    FileChangeProjection, FileOperation, FilePairState, ItemContent, ToolPresentation,
};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_gpui::agent::build_approval_options;
use sage_gpui::agent::transcript_display_prefs::latest_working_item_preview;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::chat_edited_files;

#[test]
fn a_request_offers_only_the_answers_the_agent_accepts() {
    use PermissionDecision as Decision;
    for (accepted, offered) in [
        (
            None,
            vec![Decision::AllowOnce, Decision::ALLOW_ALWAYS, Decision::DENY],
        ),
        (Some(vec![]), vec![Decision::DENY]),
        (
            Some(vec![PermissionOptionKind::AllowOnce]),
            vec![Decision::AllowOnce, Decision::DENY],
        ),
    ] {
        let options = build_approval_options(accepted.as_deref()).into_iter();
        let decisions: Vec<_> = options.map(|option| option.decision).collect();
        assert_eq!(decisions, offered, "{accepted:?}");
    }
}

#[test]
fn a_goal_is_sent_as_a_command_of_the_agent() {
    let prompt = BackendRuntime::build_goal_command_prompt(&GoalCommand {
        name: RequiredText::new("name", "goal").unwrap(),
        input: RequiredText::new("input", "pause").unwrap(),
        revision: 42,
    })
    .unwrap();
    assert_eq!(prompt.as_str(), "/goal pause");
    assert_eq!(prompt.command_revision, Some(42));
    assert_eq!(prompt.command.unwrap().source, CommandSource::Builtin);
}

fn file(path: &str) -> SafeResourceLocation {
    SafeResourceLocation::Resource {
        resource: SafeResourceRef {
            root_id: SageRootId::parse("root").unwrap(),
            relative_path: SafeText::new("path", path).unwrap(),
        },
    }
}

fn edit_call(path: &str, additions: u64, deletions: u64) -> ItemContent {
    ItemContent::ToolCall {
        presentation: ToolPresentation::Edit {
            label: SafeText::new("label", format!("Edited {path}")).unwrap(),
            resources: BoundedVec::new("resources", vec![file(path)]).unwrap(),
            additions: Some(additions),
            deletions: Some(deletions),
            preview_hunk: None,
        },
        input_summary: None,
        output_summary: None,
    }
}

fn file_diff(path: &str, additions: u32, deletions: u32) -> ItemContent {
    let change = FileChangeProjection {
        resource: file(path),
        operation: FileOperation::Updated,
        by_command: false,
        original_resource: None,
        summary: SafeText::new("summary", "changed").unwrap(),
        additions: Some(additions),
        deletions: Some(deletions),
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

#[test]
fn only_edits_that_were_written_are_listed_and_each_counts_once() {
    let ProjectWithChat {
        folder: _folder,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let page = runtime.load_chat_page(&project.id, &chat).unwrap();
    let contents = [
        (ToolState::Failed, edit_call("failed.rs", 4, 1)),
        (ToolState::WaitingForApproval, edit_call("waiting.rs", 9, 2)),
        (ToolState::Cancelled, edit_call("cancelled.rs", 1, 1)),
        (ToolState::WaitingForApproval, file_diff("asked.rs", 5, 1)),
        (ToolState::Declined, file_diff("declined.rs", 3, 2)),
        (ToolState::Completed, edit_call("kept.rs", 3, 1)),
        (ToolState::Completed, file_diff("kept.rs", 3, 1)),
        (ToolState::Cancelled, file_diff("written.rs", 2, 1)),
        (ToolState::Completed, edit_call("twice.rs", 2, 1)),
        (ToolState::Completed, edit_call("twice.rs", 3, 4)),
    ]
    .map(|(state, content)| (Some(state), content));
    let turn = chat_turns::turn(&page, 1, TurnState::Completed, contents.into());
    let loaded = chat_turns::loaded(page, vec![turn]);
    let listed = |git: &[FileChange]| -> Vec<_> {
        chat_edited_files(&project.id, &loaded, false, git)
            .into_iter()
            .map(|file| {
                let path = file.resource.relative_path;
                (path, file.additions.unwrap(), file.deletions.unwrap())
            })
            .collect()
    };
    assert_eq!(
        listed(&[]),
        [
            ("kept.rs".to_owned(), 3, 1),
            ("written.rs".to_owned(), 2, 1),
            ("twice.rs".to_owned(), 5, 5),
        ]
    );
    let in_git = FileChange {
        resource: ResourceRef {
            root_id: "root".into(),
            relative_path: "kept.rs".into(),
        },
        original_resource: None,
        index_status: "unchanged".into(),
        worktree_status: "modified".into(),
        additions: Some(10),
        deletions: Some(2),
        blob_hash: None,
        by_command: false,
    };
    assert_eq!(
        listed(std::slice::from_ref(&in_git))[0],
        ("kept.rs".to_owned(), 10, 2)
    );
    let untracked_again = [
        FileChange {
            index_status: "deleted".into(),
            ..in_git.clone()
        },
        FileChange {
            worktree_status: "untracked".into(),
            ..in_git
        },
    ];
    assert_eq!(listed(&untracked_again)[0], ("kept.rs".to_owned(), 3, 1));
}

#[test]
fn an_edit_that_waits_or_was_refused_is_not_reported_as_done() {
    let ProjectWithChat {
        folder: _folder,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let page = runtime.load_chat_page(&project.id, &chat).unwrap();
    for (state, line) in [
        (ToolState::WaitingForApproval, "Wants to edit lines.txt"),
        (ToolState::Declined, "Edit lines.txt · declined"),
        (ToolState::Completed, "Edited lines.txt"),
    ] {
        let contents = vec![(Some(state), edit_call("lines.txt", 1, 0))];
        let turn = chat_turns::turn(&page, 1, TurnState::Running, contents);
        let edit = &turn.items.as_slice()[0];
        let shown = latest_working_item_preview(&[edit], Default::default());
        assert_eq!(shown.as_deref(), Some(line));
    }
}
