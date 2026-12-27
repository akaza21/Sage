use serde_json::json;

use super::{
    watch::{authenticate_workspace_notify_root, deliver_workspace_notify_action},
    *,
};

fn watch_of(project_id: &str) -> Value {
    json!({
        "stamp": { "projectId": project_id, "projectGeneration": 3, "transitionEpoch": 7 },
        "roots": [{ "rootId": "root-a" }]
    })
}

fn code<T: std::fmt::Debug>(result: Result<T, WorkspaceNotifyError>) -> &'static str {
    result.unwrap_err().code()
}

#[test]
fn bind_and_classify_validate_schema_bounds_and_actions() {
    let stamp = &watch_of("project-a")["stamp"];
    for bad in [
        json!({}),
        json!({ "stamp": stamp, "roots": [] }),
        json!({ "stamp": stamp, "roots": [{ "rootId": "a" }, { "rootId": "a" }] }),
        json!({ "stamp": stamp, "roots": [{ "rootId": "a\0b" }] }),
        json!({ "stamp": { "projectId": "p" }, "roots": [{ "rootId": "r" }] }),
    ] {
        assert_eq!(code(bind_workspace_notify(&bad)), "schema-invalid", "{bad}");
    }

    let session = bind_workspace_notify(&watch_of("project-a")).unwrap();
    let kind = |root: &str, path: &str, action: u32| {
        session
            .classify(root, path, action)
            .map(|notice| notice.map(|notice| notice.kind))
    };
    for (action, expected) in [
        (1, Some("created")),
        (2, Some("deleted")),
        (3, Some("changed")),
        (4, Some("deleted")),
        (5, Some("created")),
        (IGNORED_BELOW_NOTIFY_ACTION, Some("ignored")),
        (OVERFLOW_NOTIFY_ACTION, Some("resync")),
        (99, None),
    ] {
        let found = kind("root-a", "src/main.ts", action).unwrap();
        assert_eq!(found.as_deref(), expected, "action {action}");
    }
    assert_eq!(kind("root-b", "src/main.ts", 3).unwrap(), None);
    assert_eq!(code(kind("root-a", "src/../x.ts", 3)), "schema-invalid");
    assert_eq!(
        relative_from_notify_name("src\\main.ts").unwrap(),
        "src/main.ts"
    );
    assert_eq!(
        code(relative_from_notify_name("src\\..\\x.ts")),
        "schema-invalid"
    );
}

#[test]
fn watch_lifecycle_generations_delivery_and_overflow_contract() {
    let watch = |project: &str| apply_watch_workspace_notify(&watch_of(project));
    let unwatch = || apply_unwatch_workspace_notify(&json!({ "projectId": "project-a" }));
    let deliver = |generation| {
        deliver_workspace_notify_action("project-a", generation, "root-a", "src/a.ts", 1)
    };
    assert_eq!(watch("project-a").unwrap(), 1);
    assert_eq!(watch("project-a").unwrap(), 2);

    assert!(deliver(1).unwrap().is_none(), "a replaced watch is silent");
    assert_eq!(deliver(2).unwrap().unwrap().kind, "created");
    apply_unwatch_if_generation("project-a", 1).unwrap();
    assert!(deliver(2).unwrap().is_some(), "a stale unwatch is ignored");

    unwatch().unwrap();
    assert_eq!(code(deliver(2)), "notify-substituted");
    assert_eq!(watch("project-a").unwrap(), 3, "generations never restart");
    unwatch().unwrap();

    for index in 0..MAX_WATCHES {
        watch(&format!("project-{index}")).unwrap();
    }
    assert_eq!(code(watch("project-a")), "notify-overflow");
}

#[test]
fn a_root_of_another_project_or_a_missing_root_is_refused() {
    let existing = std::env::temp_dir();
    let missing = existing.join("sage-notify-missing-root");
    for (owner, path) in [("project-b", existing), ("project-a", missing)] {
        let root = authenticate_workspace_notify_root("project-a", "root-a", owner, &path);
        assert_eq!(code(root), "notify-substituted", "{owner}");
    }
}

#[test]
fn relevance_admits_worktree_metadata_and_tags_while_ignoring_worktree_index_and_folder() {
    use crate::relevance::{NoticeRelevance, Relevance};
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-relevance-wt");
    let mut relevance = NoticeRelevance::new(&dir);
    for (path, expected) in [
        (".git/refs/tags/v1.0.0", Relevance::GitRefs),
        (".git/worktrees/wt1/gitdir", Relevance::GitRefs),
        (".git/worktrees/wt1/HEAD", Relevance::GitRefs),
        (".git/worktrees/wt1/locked", Relevance::GitRefs),
        (".git/worktrees/wt1/index", Relevance::Drop),
        (".git/worktrees/wt1", Relevance::Drop),
    ] {
        assert_eq!(relevance.classify(path, 3), expected, "{path}");
    }
}
