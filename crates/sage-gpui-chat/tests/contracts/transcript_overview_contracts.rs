use crate::chat_turns;

use crate::project_with_chat::ProjectWithChat;
use sage_acp_core::{CommandSource, GoalCommand};
use sage_acp_protocol::contract::{BoundedVec, RequiredText, SafeText, SageRootId};
use sage_acp_protocol::intent::{
    FileChangeOperation, PermissionOptionKind, SafeResourceLocation, SafeResourceRef,
    UnavailableResourceReason,
};
use sage_acp_protocol::lifecycle::{ToolState, TurnState};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{
    FileChangeProjection, FileOperation, FilePairState, ItemContent, ToolPresentation,
};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_gpui_chat::agent::build_approval_options;
use sage_gpui_chat::agent::transcript_display_prefs::latest_working_item_preview;
use sage_gpui_chat::agent::transcript_format::{changed_file_name, collect_turn_file_changes};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::chat_edited_files;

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
    diff_of(file(path), "changed", additions, deletions)
}

fn diff_of(
    resource: SafeResourceLocation,
    summary: &str,
    additions: u32,
    deletions: u32,
) -> ItemContent {
    let change = FileChangeProjection {
        resource,
        operation: FileOperation::Updated,
        by_command: false,
        original_resource: None,
        summary: SafeText::new("summary", summary).unwrap(),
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

#[test]
fn files_outside_the_project_keep_their_own_names_and_counts() {
    use UnavailableResourceReason::{Foreign, Missing, Noncanonical};
    let ProjectWithChat {
        folder: _folder,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let page = runtime.load_chat_page(&project.id, &chat).unwrap();
    let edited = |reason, path: &str, additions| {
        let resource = SafeResourceLocation::unavailable(reason);
        let summary = match path {
            "" => "Edited file".to_owned(),
            path => FileChangeOperation::Updated.summary(&resource, path),
        };
        let change = diff_of(resource, &summary, additions, 0);
        (Some(ToolState::Completed), change)
    };
    let long_deleted_rel = format!("{}deleted.md", "nested/".repeat(75));
    let long_deleted_ref =
        SafeResourceRef::new(SageRootId::parse("root").unwrap(), &long_deleted_rel).unwrap();
    let long_deleted_res =
        SafeResourceLocation::unavailable_with_display(Missing, long_deleted_ref);
    let long_deleted_summary =
        FileChangeOperation::Deleted.summary(&long_deleted_res, &long_deleted_rel);
    let contents = vec![
        edited(Missing, "/tmp/a/new.md", 3),
        edited(Foreign, "/tmp/b/old.md", 5),
        edited(Foreign, "/tmp/c/old.md", 1),
        edited(Foreign, "/tmp/b/old.md", 2),
        edited(Foreign, "", 7),
        edited(Foreign, "", 8),
        edited(Noncanonical, "/tmp/link/linked.md", 4),
        (
            Some(ToolState::Completed),
            diff_of(long_deleted_res, &long_deleted_summary, 0, 2),
        ),
    ];
    let turn = chat_turns::turn(&page, 1, TurnState::Completed, contents);

    let (changes, _) = collect_turn_file_changes(turn.items.as_slice());
    let rows: Vec<_> = changes
        .iter()
        .map(|change| (changed_file_name(change), change.additions))
        .collect();
    let outside = Some("outside the project");
    let unnamed = ("File outside the project", None);
    assert_eq!(
        rows,
        [
            (("new.md", outside), Some(3)),
            (("old.md", outside), Some(7)),
            (("old.md", outside), Some(1)),
            (unnamed, Some(7)),
            (unnamed, Some(8)),
            (("linked.md", Some("cannot be opened here")), Some(4)),
            (("deleted.md", Some("cannot be opened here")), Some(0)),
        ]
    );
}
