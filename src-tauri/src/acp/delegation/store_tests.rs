use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_service::delegation::{
    WorkspaceMode,
    store::{
        CreateSubthreadInput, active_descendant_chat_ids, chat_delegation_depth,
        create_delegated_subthread, ensure_subthread_tab_open, list_delegated_subthreads,
        verify_parent_owns_child,
    },
};
use sage_workbench_store::project_registry::create::ProjectCreateStore;

fn seed_project_chat() -> (sage_db::database::Database, String, String) {
    let root = std::env::temp_dir().join(format!("sage-deleg-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let chat_id = database
        .bootstrap_snapshot()
        .unwrap()
        .active_tab_id
        .unwrap();
    (database, project.id, chat_id)
}

#[test]
fn delegated_subthreads_enforce_depth_cap_stay_out_of_tabs_and_open_on_demand() {
    let (database, project_id, parent_id) = seed_project_chat();
    let mut conn = database.write_connection().unwrap();

    let child = create_delegated_subthread(
        &mut conn,
        CreateSubthreadInput {
            project_id: &project_id,
            parent_chat_id: &parent_id,
            parent_turn_id: None,
            title: "Audit security",
            role: "reviewer",
            binding_id: Some("claude-code-sdk"),
            model_id: Some("opus-5.5"),
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
        },
    )
    .unwrap();
    assert_eq!(child.depth, 1);
    assert_eq!(child.root_chat_id, parent_id);
    assert_eq!(chat_delegation_depth(&conn, &project_id, &parent_id), 0);
    assert_eq!(
        chat_delegation_depth(&conn, &project_id, &child.child_chat_id),
        1
    );

    // Sub-threads stay out of workbench_tabs until opened.
    let in_tabs: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE id=?1)",
            [&child.child_chat_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!in_tabs);

    // Depth 2 (grandchild) succeeds, depth 3 is rejected.
    let grandchild = create_delegated_subthread(
        &mut conn,
        CreateSubthreadInput {
            project_id: &project_id,
            parent_chat_id: &child.child_chat_id,
            parent_turn_id: None,
            title: "Check headers",
            role: "scanner",
            binding_id: Some("codex-app-server"),
            model_id: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
        },
    )
    .unwrap();
    assert_eq!(grandchild.depth, 2);
    assert_eq!(grandchild.root_chat_id, parent_id);

    let too_deep = create_delegated_subthread(
        &mut conn,
        CreateSubthreadInput {
            project_id: &project_id,
            parent_chat_id: &grandchild.child_chat_id,
            parent_turn_id: None,
            title: "Too deep",
            role: "",
            binding_id: None,
            model_id: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
        },
    );
    assert!(too_deep.is_err());

    // Parent isolation check.
    assert!(
        verify_parent_owns_child(&conn, &project_id, &parent_id, &child.child_chat_id).unwrap()
    );
    assert!(
        !verify_parent_owns_child(&conn, &project_id, &parent_id, &grandchild.child_chat_id)
            .unwrap()
    );

    // Listing for parent returns child; opening attaches to workbench_tabs.
    let listed = list_delegated_subthreads(&conn, &project_id, Some(&parent_id)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Audit security");
    assert_eq!(listed[0].role, "reviewer");
    assert_eq!(listed[0].binding_id.as_deref(), Some("claude-code-sdk"));

    let (opened_parent, _) =
        ensure_subthread_tab_open(&mut conn, &project_id, &child.child_chat_id).unwrap();
    assert_eq!(opened_parent, parent_id);
    let in_tabs_after: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE id=?1)",
            [&child.child_chat_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(in_tabs_after);

    // Descendant lookup includes both child and grandchild for root cancellation cascade.
    let descendants = active_descendant_chat_ids(&conn, &project_id, &parent_id);
    assert_eq!(descendants.len(), 2);
}
