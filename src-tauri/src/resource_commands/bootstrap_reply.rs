//! The bootstrap command's reply: the frozen snapshot transport plus the
//! listing its selected harness gave when it was last asked.

use sage_domain::{
    chat::WorkbenchTab,
    harness::{HarnessDefinition, HarnessTransport, ModelOption},
    project::BootstrapSnapshot,
};

use crate::{
    settings_store::{SettingsStore, WorkbenchLayout},
    workbench_restore::{
        MAX_RESOURCE_TABS, MAX_RESTORED_TAB_BYTES, MAX_RESTORED_TABS, tab_projection_bytes,
    },
};

/// The snapshot, with the listing its selected harness gave when last asked:
/// a new chat shows it at once while the live listing answers, and never
/// sends with it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapReply {
    #[serde(flatten)]
    snapshot: BootstrapSnapshot,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remembered_models: Vec<ModelOption>,
    /// The workbench layout, so the first paint draws it; absent until one
    /// is stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    workbench_layout: Option<WorkbenchLayout>,
}

impl BootstrapReply {
    pub(super) fn new(snapshot: BootstrapSnapshot, settings: &SettingsStore) -> Self {
        let remembered_models = snapshot
            .selected_harness_id
            .as_deref()
            // A restored session keeps its harness as it is in the WebView.
            .filter(|id| {
                snapshot.session_id.is_some() || kept_by_projection(&snapshot.harnesses, id)
            })
            .and_then(|id| settings.remembered_harness_models(id).ok())
            .unwrap_or_default();
        Self {
            snapshot,
            remembered_models,
            workbench_layout: settings.workbench_layout().ok().flatten(),
        }
    }
}

/// Mirrors the WebView's choice (`preferredAvailableHarness`): a harness still
/// being checked, or an available one with a binding where it needs one.
/// Another choice there would show this harness's listing under another.
fn kept_by_projection(harnesses: &[HarnessDefinition], id: &str) -> bool {
    harnesses.iter().any(|harness| {
        harness.id == id
            && (harness.install_state == "detecting"
                || (harness.version_checking && harness.install_state != "available")
                || (harness.install_state == "available"
                    && (harness.transport != HarnessTransport::Acp
                        || harness.binding_id.is_some())))
    })
}

pub(super) fn append_startup_recovery_notice(
    snapshot: &mut BootstrapSnapshot,
    notice: Option<&str>,
) {
    let Some(notice) = notice else { return };
    snapshot.recovery_notice = Some(match snapshot.recovery_notice.take() {
        Some(existing) => format!("{existing} {notice}"),
        None => notice.into(),
    });
}

pub(super) fn merge_recovered_file_tabs(snapshot: &mut BootstrapSnapshot) {
    let mut next_position = snapshot
        .tabs
        .iter()
        .map(|tab| tab.position)
        .max()
        .unwrap_or(-1)
        .checked_add(1);
    let mut resource_count = snapshot
        .tabs
        .iter()
        .filter(|tab| tab.kind == "file" || tab.kind == "diff")
        .count();
    let mut projection_bytes = snapshot.tabs.iter().map(tab_projection_bytes).sum::<i64>();
    let mut hidden = 0_usize;
    let mut used_ids = snapshot
        .tabs
        .iter()
        .map(|tab| tab.id.clone())
        .collect::<std::collections::HashSet<_>>();
    for recovered in &snapshot.recovered_buffers {
        if let Some(tab) = snapshot
            .tabs
            .iter_mut()
            .find(|tab| tab.resource.as_ref() == Some(&recovered.resource))
        {
            tab.dirty = true;
            continue;
        }
        if snapshot.tabs.len() == MAX_RESTORED_TABS
            || resource_count == MAX_RESOURCE_TABS
            || next_position.is_none()
        {
            hidden += 1;
            continue;
        }
        let title = recovered
            .resource
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(&recovered.resource.relative_path)
            .to_owned();
        let base_id = format!(
            "recovered-file:{}:{}",
            recovered.resource.root_id, recovered.resource.relative_path
        );
        let mut id = base_id.clone();
        let mut suffix = 1_u32;
        while used_ids.contains(&id) {
            id = format!("{base_id}:{suffix}");
            suffix += 1;
        }
        let tab = WorkbenchTab {
            id,
            kind: "file".into(),
            title,
            position: next_position.unwrap_or_default(),
            pinned: false,
            dirty: true,
            status: Some("recovering".into()),
            updated_at: None,
            finished_at: None,
            resource: Some(recovered.resource.clone()),
            repository: None,
            diff_ref: None,
            browser_url: None,
            owner_chat_id: None,
        };
        let tab_bytes = tab_projection_bytes(&tab);
        if projection_bytes.saturating_add(tab_bytes) > MAX_RESTORED_TAB_BYTES {
            hidden += 1;
            continue;
        }
        used_ids.insert(tab.id.clone());
        projection_bytes += tab_bytes;
        resource_count += 1;
        snapshot.tabs.push(tab);
        next_position = next_position.and_then(|position| position.checked_add(1));
    }
    snapshot.recovery_notice = (hidden > 0).then(|| {
        format!(
            "{hidden} dirty buffer{} remain safely stored; close a File/Diff tab and restart to open recovery tabs",
            if hidden == 1 { "" } else { "s" }
        )
    });
    if hidden == 0 {
        snapshot.recovery_notice = None;
    }
}

#[cfg(test)]
mod remembered_listing_tests {
    use super::kept_by_projection;
    use crate::harnesses::HarnessCatalog;

    #[test]
    fn a_listing_goes_only_with_a_harness_the_webview_keeps() {
        // Before discovery settles every curated harness is still detected.
        let detecting = HarnessCatalog::default().definitions();
        assert!(kept_by_projection(&detecting, "codex"));
        let mut settled = detecting.clone();
        for harness in &mut settled {
            harness.install_state = "unavailable".into();
            harness.version_checking = false;
        }
        assert!(!kept_by_projection(&settled, "codex"));
        // An ACP harness is kept once available only with its binding.
        let codex = settled.iter_mut().find(|h| h.id == "codex").unwrap();
        codex.install_state = "available".into();
        codex.binding_id = None;
        assert!(!kept_by_projection(&settled, "codex"));
        let codex = settled.iter_mut().find(|h| h.id == "codex").unwrap();
        codex.binding_id = Some("codex-app-server".into());
        assert!(kept_by_projection(&settled, "codex"));
        assert!(!kept_by_projection(&detecting, "not-a-harness"));
    }
}
