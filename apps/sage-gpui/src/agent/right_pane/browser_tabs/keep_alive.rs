//! Cross-project `keep_alive` rule loading and cold-open viewport estimation (`PBP-3`, `PBP-5`, `PBP-8`).

use std::collections::HashSet;

use gpui::{Bounds, Pixels, Window};
use sage_workbench_store::PinnedAppScope;

use crate::browser::lifecycle::KeepAliveRule;
use crate::browser::{origin_of_url, validate_and_normalize_url};
use crate::runtime::BackendRuntime;
use crate::state::{AgentRightPaneMode, BrowserTabMeta, WorkbenchState};

/// Canonical chrome heights matching `shell/titlebar.rs` (`40`), `tab_strip.rs` (`40`), and
/// `browser/toolbar.rs` (`42`). Shared here while `tab_strip.rs` stays disjoint from open PRs.
const TITLEBAR_H: f32 = 40.0;
const RIGHT_PANE_TAB_STRIP_H: f32 = 40.0;
const BROWSER_TOOLBAR_H: f32 = 42.0;

pub(super) fn estimated_browser_content_bounds(
    root_bounds: Option<Bounds<Pixels>>,
    state: &WorkbenchState,
    window: &Window,
) -> (f32, f32, f64) {
    let scale = f64::from(window.scale_factor());
    if let Some(root) = root_bounds {
        return (
            f32::from(root.size.width),
            f32::from(root.size.height) - RIGHT_PANE_TAB_STRIP_H - BROWSER_TOOLBAR_H,
            scale,
        );
    }
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    let (sidebar_w, plan) = state.resolve_agent_layout_with_overrides(vw, None, None);
    let pane_w = match plan.right_mode {
        AgentRightPaneMode::Inline { width } | AgentRightPaneMode::OverlaySheet { width } => width,
        AgentRightPaneMode::Expanded | AgentRightPaneMode::Hidden => (vw - sidebar_w).max(0.0),
    };
    let content_h = (vh - TITLEBAR_H - RIGHT_PANE_TAB_STRIP_H - BROWSER_TOOLBAR_H).max(0.0);
    (pane_w, content_h, scale)
}

pub(super) fn distinct_tab_projects(tabs: &[BrowserTabMeta]) -> Vec<Option<String>> {
    let mut projects = vec![None];
    for tab in tabs {
        if !projects.contains(&tab.project_id) {
            projects.push(tab.project_id.clone());
        }
    }
    projects
}

pub(super) fn load_keep_alive_rules(
    runtime: &BackendRuntime,
    projects: &[Option<String>],
) -> Vec<KeepAliveRule> {
    let mut seen = HashSet::new();
    let mut rules = Vec::new();
    for pid in projects {
        let Ok((_, apps)) = runtime.pinned_apps(pid.as_deref()) else {
            continue;
        };
        for app in apps.into_iter().filter(|a| a.keep_alive) {
            if !seen.insert(app.id.clone()) {
                continue;
            }
            let normalized_url = validate_and_normalize_url(&app.url)
                .map_or_else(|_| app.url.trim().to_owned(), |u| u.to_string());
            rules.push(KeepAliveRule {
                app_id: app.id,
                normalized_url,
                allowed_origin: app.allowed_origin,
                project_id: (app.scope == PinnedAppScope::Project)
                    .then_some(app.project_id)
                    .flatten(),
                bound_tab_id: None,
            });
            if rules.len() >= 2 {
                return rules;
            }
        }
    }
    rules
}

pub(super) type OwnedTabDescriptor = (u64, Option<String>, Option<String>, Option<String>);

pub(super) fn tab_pinned_app_ids(tabs: &[BrowserTabMeta]) -> Vec<(u64, String)> {
    tabs.iter()
        .filter_map(|t| t.pinned_app_id.as_ref().map(|aid| (t.id, aid.clone())))
        .collect()
}

pub(super) fn tab_keep_alive_descriptors(tabs: &[BrowserTabMeta]) -> Vec<OwnedTabDescriptor> {
    tabs.iter()
        .map(|t| {
            let norm = t.url.as_deref().map(|u| {
                validate_and_normalize_url(u)
                    .map_or_else(|_| u.trim().to_owned(), |v| v.to_string())
            });
            let orig = t.url.as_deref().and_then(origin_of_url);
            (t.id, t.project_id.clone(), norm, orig)
        })
        .collect()
}
