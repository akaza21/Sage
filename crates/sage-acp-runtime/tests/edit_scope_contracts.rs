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
}
