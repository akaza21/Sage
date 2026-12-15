//! Contract tests for Z4: `list` never forces a workspace diff, and `create`/`delete`
//! follow `edit` (skip when structured diff exists, snapshot only their own path otherwise).

use std::collections::HashSet;

use sage_acp_runtime::turn_workspace::{TurnUntrackedEditScope, classify_edit_scope};
use sage_acp_store::TurnEditScopeInputs;

#[test]
fn edit_scope_treats_list_as_read_only_and_scopes_create_and_delete() {
    let row = |cat: &str, sum: &str, lbl: &str, path: &str| {
        (
            cat.to_owned(),
            sum.to_owned(),
            lbl.to_owned(),
            path.to_owned(),
        )
    };
    assert_eq!(
        classify_edit_scope(TurnEditScopeInputs {
            has_structured_diff: false,
            tool_rows: vec![row("list", "Get-ChildItem", "List files", "")],
        }),
        TurnUntrackedEditScope::None
    );
    for cat in ["create", "delete"] {
        assert_eq!(
            classify_edit_scope(TurnEditScopeInputs {
                has_structured_diff: true,
                tool_rows: vec![row(cat, "", "File change", "src/new.rs")],
            }),
            TurnUntrackedEditScope::None,
            "{cat} with structured diff must not trigger WorkspaceDiff"
        );
        assert_eq!(
            classify_edit_scope(TurnEditScopeInputs {
                has_structured_diff: false,
                tool_rows: vec![row(cat, "", "File change", "src/new.rs")],
            }),
            TurnUntrackedEditScope::EditPaths(HashSet::from(["src/new.rs".to_owned()])),
            "{cat} without structured diff must snapshot only its own path"
        );
    }
    assert_eq!(
        classify_edit_scope(TurnEditScopeInputs {
            has_structured_diff: false,
            tool_rows: vec![row("execute", "del foo.txt | Select-String x", "Shell", "")],
        }),
        TurnUntrackedEditScope::WorkspaceDiff
    );
    // V6: a Codex shell execution stored with display category "read" and a wrapped powershell.exe
    // command still routes through shell_command_may_mutate -> WorkspaceDiff in edit_scope.
    let dir = std::env::temp_dir().join(format!("sage-edit-scope-v6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let db = sage_acp_store::open_migrated_database(
        &dir.join("sage.db"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_secs(5),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("migrated acp db");
    let payload = serde_json::json!({"payload":{"category":"read","label":"Read sample.py","inputSummary":"\"C:\\\\WINDOWS\\\\powershell.exe\" -Command \"Get-Content sample.py\"","execution":{"exitCode":0}}}).to_string();
    db.connection()
        .execute_batch("PRAGMA foreign_keys = OFF;")
        .expect("fk off");
    db.connection()
        .execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at) VALUES('i1','p','c','s','t',1,0,'primary','toolCall','completed','completed','e1',?1,?2,?3,1,1,1,1)",
            rusqlite::params![payload, payload.len() as i64, "a".repeat(64)],
        )
        .expect("seed shell read item");
    assert_eq!(
        sage_acp_runtime::turn_workspace::turn_untracked_edit_scope(&db, "p", "c", "s", "t")
            .expect("edit scope"),
        TurnUntrackedEditScope::WorkspaceDiff
    );
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
