use sage_core::error::{AppError, AppResult};
use sage_domain::{file_operations::TrashProjectResourceRequest, resource::ResourceRef};
use sage_workspace::resource_trash::TRASH_NAME;

pub(super) fn same_or_descendant(candidate: &ResourceRef, source: &ResourceRef) -> bool {
    candidate.root_id == source.root_id
        && (candidate.relative_path == source.relative_path
            || candidate
                .relative_path
                .strip_prefix(&source.relative_path)
                .is_some_and(|suffix| suffix.starts_with('/')))
}

pub(super) fn ensure_request_resource_closed(
    request: &TrashProjectResourceRequest,
) -> AppResult<()> {
    let has_reference = request.current_layout.tabs.iter().any(|tab| {
        matches!(tab.kind.as_str(), "file" | "diff")
            && tab
                .resource
                .as_ref()
                .is_some_and(|resource| same_or_descendant(resource, &request.source))
    });
    if has_reference {
        return Err(AppError::InvalidRequest(format!(
            "close File and Diff tabs for the resource and its descendants before moving it to the {TRASH_NAME}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendant_matching_is_segment_aware_and_root_exact() {
        let source = ResourceRef {
            root_id: "root-a".into(),
            relative_path: "src/app".into(),
        };
        for path in ["src/app", "src/app/main.rs"] {
            assert!(same_or_descendant(
                &ResourceRef {
                    root_id: "root-a".into(),
                    relative_path: path.into(),
                },
                &source
            ));
        }
        for (root, path) in [("root-a", "src/apple.rs"), ("root-b", "src/app/main.rs")] {
            assert!(!same_or_descendant(
                &ResourceRef {
                    root_id: root.into(),
                    relative_path: path.into(),
                },
                &source
            ));
        }
    }
}
