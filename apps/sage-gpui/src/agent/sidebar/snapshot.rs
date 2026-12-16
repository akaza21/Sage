//! Immutable per-frame sidebar render snapshot captured from `WorkbenchState`.

use std::collections::{HashMap, HashSet};

use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::ProjectListItem;
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::state::{SidebarRailTab, SidebarSortBy, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct ListViewParams<'a> {
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) projects: &'a [ProjectListItem],
    pub(super) bootstrap_loaded: bool,
    pub(super) bootstrap_error: Option<&'a str>,
    pub(super) bootstrap_started_at: Option<std::time::Instant>,
    pub(super) unscoped_chats: &'a [ProjectListItem],
    pub(super) harnesses: &'a [HarnessDefinition],
    pub(super) chat_brands: &'a HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: &'a HashMap<String, (u64, u64)>,
    pub(super) project_branches: &'a HashMap<String, String>,
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) done_ids: &'a HashSet<String>,
    pub(super) device_name: &'a str,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) inbox_prefs: (&'static str, &'static str, &'static str, bool),
    pub(super) pull_requests: &'a HashMap<String, Vec<ChatPullRequest>>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

pub(super) struct SidebarSnapshot {
    pub(super) palette: SagePalette,
    pub(super) collapsed: bool,
    pub(super) sidebar_width: f32,
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) inbox_prefs: (&'static str, &'static str, &'static str, bool),
    pub(super) device_name: String,
    pub(super) done_tray_height: f32,
    pub(super) projects: Vec<ProjectListItem>,
    pub(super) bootstrap_loaded: bool,
    pub(super) bootstrap_error: Option<String>,
    pub(super) bootstrap_started_at: Option<std::time::Instant>,
    pub(super) unscoped_chats: Vec<ProjectListItem>,
    pub(super) harnesses: Vec<HarnessDefinition>,
    pub(super) chat_brands: HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: HashMap<String, (u64, u64)>,
    pub(super) active_project_branch: Option<(String, String)>,
    pub(super) provider_usage: Option<ProviderUsageSummaryDto>,
    pub(super) pull_requests: HashMap<String, Vec<ChatPullRequest>>,
    pub(super) active_cid: Option<String>,
    pub(super) split_pair: Option<AgentChatSplit>,
    pub(super) done_ids: HashSet<String>,
    pub(super) has_overlay: bool,
}

impl SidebarSnapshot {
    pub(super) fn capture(state: &WorkbenchState) -> Self {
        let flat_changes = state.flattened_repo_changes();
        let brand_for_harness = |hid: &str| {
            crate::state::resolve_harness_id_for_binding(&state.harnesses, hid)
                .and_then(|resolved| state.harnesses.iter().find(|h| h.id == resolved))
                .and_then(|h| h.brand)
        };
        let mut chat_brands: HashMap<String, HarnessBrand> = state
            .chat_pages
            .iter()
            .filter_map(|(cid, loaded)| {
                let bid = loaded
                    .page
                    .current_session_id
                    .as_ref()
                    .and_then(|sid| {
                        loaded
                            .page
                            .sessions
                            .as_slice()
                            .iter()
                            .find(|s| &s.id == sid)
                    })
                    .or_else(|| loaded.page.sessions.as_slice().last())?
                    .binding_id
                    .as_str();
                Some((cid.clone(), brand_for_harness(bid)?))
            })
            .collect();
        for (cid, sel) in &state.chat_selections {
            if let Some(hid) = sel.harness_id.as_deref()
                && let Some(brand) = brand_for_harness(hid)
            {
                chat_brands.insert(cid.clone(), brand);
            }
        }
        Self {
            palette: state.palette(),
            collapsed: state.sidebar_collapsed,
            sidebar_width: state.agent_sidebar_width,
            rail_tab: state.sidebar_rail_tab,
            sort_by: state.sidebar_sort_by,
            show_timestamps: state.sidebar_show_timestamps,
            show_badges: state.sidebar_show_badges,
            enrichment: state.sidebar_enrichment,
            inbox_prefs: state.sidebar_inbox_prefs(),
            device_name: state.local_device_name().to_owned(),
            done_tray_height: state.done_tray_height,
            projects: state.projects.clone(),
            bootstrap_loaded: state.bootstrap_loaded,
            bootstrap_error: state.bootstrap_error.clone(),
            bootstrap_started_at: state.bootstrap_started_at,
            unscoped_chats: state.unscoped_chats.clone(),
            harnesses: state.harnesses.clone(),
            chat_brands,
            chat_diff_stats: state
                .chat_pages
                .iter()
                .filter_map(|(cid, loaded)| {
                    let pid = loaded.view.project_id.as_str();
                    let files = crate::state::chat_edited_files(pid, loaded, false, &flat_changes);
                    let add: u64 = files.iter().filter_map(|f| f.additions).sum();
                    let del: u64 = files.iter().filter_map(|f| f.deletions).sum();
                    (add > 0 || del > 0).then(|| (cid.clone(), (add, del)))
                })
                .collect(),
            active_project_branch: state.active_project.as_ref().and_then(|proj| {
                let branch =
                    state.repositories.roots.iter().find_map(|r| {
                        r.branch.as_deref().map(str::trim).filter(|b| !b.is_empty())
                    })?;
                Some((proj.id.clone(), branch.to_owned()))
            }),
            provider_usage: state.provider_usage.clone(),
            pull_requests: state.chat_pull_requests.clone(),
            active_cid: state.active_chat_id.clone(),
            split_pair: state.split_chats.clone(),
            done_ids: state.done_chat_ids.clone(),
            has_overlay: state.overlay.is_some(),
        }
    }

    pub(super) fn list_params<'a>(
        &'a self,
        project_branches: &'a HashMap<String, String>,
        split_ids: Option<(&'a str, &'a str)>,
        now_ms: i64,
    ) -> ListViewParams<'a> {
        ListViewParams {
            rail_tab: self.rail_tab,
            sort_by: self.sort_by,
            projects: &self.projects,
            bootstrap_loaded: self.bootstrap_loaded,
            bootstrap_error: self.bootstrap_error.as_deref(),
            bootstrap_started_at: self.bootstrap_started_at,
            unscoped_chats: &self.unscoped_chats,
            harnesses: &self.harnesses,
            chat_brands: &self.chat_brands,
            chat_diff_stats: &self.chat_diff_stats,
            project_branches,
            active_cid: self.active_cid.as_deref(),
            split_ids,
            done_ids: &self.done_ids,
            device_name: &self.device_name,
            enrichment: self.enrichment,
            inbox_prefs: self.inbox_prefs,
            pull_requests: &self.pull_requests,
            show_badges: self.show_badges,
            show_timestamps: self.show_timestamps,
            now_ms,
        }
    }
}

pub(super) fn render_sidebar_bootstrap_state(
    id: &'static str,
    params: &ListViewParams<'_>,
    loading: bool,
    delay_task: &mut Option<gpui::Task<()>>,
    state: gpui::Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut gpui::Context<super::AgentSidebar>,
) -> Option<gpui::Div> {
    use gpui::{ParentElement as _, Styled as _, div, px};
    let retry = || {
        let st = state.clone();
        Some(Box::new(move |cx: &mut gpui::App| {
            st.update(cx, |s, cx| {
                s.reload_bootstrap();
                cx.notify();
            });
        }) as crate::loading::RetryCallback)
    };
    if let Some(err) = params.bootstrap_error {
        *delay_task = None;
        return Some(
            div()
                .px(px(10.0))
                .py(px(10.0))
                .child(crate::loading::render_load_error_box(
                    id,
                    format!("Couldn't load workspace: {err}"),
                    palette,
                    retry(),
                )),
        );
    }
    if !loading {
        *delay_task = None;
        return None;
    }
    if delay_task.is_none() {
        *delay_task = Some(crate::loading::schedule_delayed_repaint(cx, |sb| {
            !sb.statuses_loaded || sb.bootstrap_delay_task.is_some()
        }));
    }
    let phase = params
        .bootstrap_started_at
        .map_or(crate::loading::DelayedPhase::Active, |t| {
            crate::loading::DelayedStatus::phase(t.elapsed())
        });
    Some(
        div()
            .px(px(10.0))
            .py(px(8.0))
            .child(crate::loading::render_delayed_loading_box(
                id,
                5,
                phase,
                palette,
                retry(),
            )),
    )
}
