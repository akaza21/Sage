//! Strictly chat-scoped edited-file extraction from ACP turn projections.

use std::collections::HashSet;

use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{ItemContent, ToolPresentation};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use super::LoadedChat;

/// Extracts file changes strictly edited by `loaded`'s turns (never repo-wide).
pub fn chat_edited_files(
    _project_id: &str,
    loaded: &LoadedChat,
    last_turn_only: bool,
    repo_changes: &[FileChange],
) -> Vec<FileChange> {
    let turns = loaded.page.turns.as_slice();
    let slice = if last_turn_only {
        turns.last().map(std::slice::from_ref).unwrap_or(&[])
    } else {
        turns
    };
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for turn in slice {
        for item in turn.items.as_slice() {
            let ItemContent::ToolCall { presentation, .. } = &item.content else {
                continue;
            };
            let (status, resources) = match presentation {
                ToolPresentation::Edit { resources, .. } => ("M", resources.as_slice()),
                ToolPresentation::Delete { resources, .. } => ("D", resources.as_slice()),
                ToolPresentation::Move { resources, .. } => ("R", resources.as_slice()),
                _ => continue,
            };
            for loc in resources {
                let SafeResourceLocation::Resource { resource } = loc else {
                    continue;
                };
                let root_id = resource.root_id.as_str().to_owned();
                let rel = resource.relative_path.as_str().to_owned();
                if !seen.insert((root_id.clone(), rel.clone())) {
                    continue;
                }
                if let Some(existing) = repo_changes
                    .iter()
                    .find(|c| c.resource.root_id == root_id && c.resource.relative_path == rel)
                {
                    out.push(existing.clone());
                } else {
                    out.push(FileChange {
                        resource: ResourceRef {
                            root_id,
                            relative_path: rel,
                        },
                        original_resource: None,
                        index_status: " ".into(),
                        worktree_status: status.into(),
                        additions: None,
                        deletions: None,
                        blob_hash: None,
                    });
                }
            }
        }
    }
    out
}
