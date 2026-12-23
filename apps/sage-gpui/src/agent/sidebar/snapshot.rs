//! Immutable per-frame sidebar render snapshot captured from `WorkbenchState`.

use std::collections::{HashMap, HashSet};

use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::ProjectListItem;
use sage_workbench_store::{PullRequestRecord, SidebarEnrichment};

use crate::state::{SidebarRailTab, SidebarSortBy, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct RowCtx<'a> {
    pub(super) scope: &'static str,
    pub(super) project_id: &'a str,
    pub(super) project_name: Option<&'a str>,
    pub(super) branch_name: Option<&'a str>,
    pub(super) device_name: &'a str,
    pub(super) harness_brand: Option<HarnessBrand>,
    pub(super) linked_pr: Option<&'a PullRequestRecord>,
    pub(super) diff_stats: Option<(u64, u64)>,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) show_branches: bool,
    pub(super) indent: bool,
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

pub(super) struct ListViewParams<'a> {
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) projects: &'a [ProjectListItem],
    pub(super) bootstrap_loaded: bool,
    pub(super) bootstrap_error: Option<&'a str>,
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
    pub(super) pull_requests: &'a HashMap<String, Vec<PullRequestRecord>>,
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
    pub(super) unscoped_chats: Vec<ProjectListItem>,
    pub(super) harnesses: Vec<HarnessDefinition>,
    pub(super) chat_brands: HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: HashMap<String, (u64, u64)>,
    pub(super) active_project_branch: Option<(String, String)>,
    pub(super) provider_usage: Option<ProviderUsageSummaryDto>,
    pub(super) pull_requests: HashMap<String, Vec<PullRequestRecord>>,
    pub(super) active_cid: Option<String>,
    pub(super) split_pair: Option<AgentChatSplit>,
    pub(super) done_ids: HashSet<String>,
    pub(super) has_overlay: bool,
}

pub(crate) fn chat_brands(state: &WorkbenchState) -> HashMap<String, HarnessBrand> {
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
    chat_brands
}

impl SidebarSnapshot {
    pub(super) fn capture(state: &WorkbenchState) -> Self {
        let flat_changes = state.flattened_repo_changes();
        let chat_brands = chat_brands(state);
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
            done_ids: state.settled_chat_ids(),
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
    delay: &mut crate::loading::DelayedLoadTracker,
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
        delay.reset();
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
    let phase = delay.sync(loading, Some(id), cx, |sb| &mut sb.bootstrap_delay);
    if !loading {
        return None;
    }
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

impl super::AgentSidebar {
    /// Maintains bounded per-chat focus handles and painted-bounds trackers (`P2-3`, `KK1`).
    pub(super) fn sync_row_handles(
        &mut self,
        snap: &SidebarSnapshot,
        cx: &mut gpui::Context<Self>,
    ) {
        let mut live_ids: HashSet<&str> = HashSet::new();
        for c in snap
            .projects
            .iter()
            .chain(snap.unscoped_chats.iter())
            .flat_map(|p| p.rail_chats.iter())
        {
            live_ids.insert(c.id.as_str());
            self.row_focus_handles
                .entry(c.id.clone())
                .or_insert_with(|| {
                    (
                        cx.focus_handle().tab_stop(true),
                        cx.focus_handle().tab_stop(true),
                        cx.focus_handle().tab_stop(true),
                    )
                });
            self.row_bounds.entry(c.id.clone()).or_default();
        }
        self.row_focus_handles
            .retain(|cid, _| live_ids.contains(cid.as_str()));
        self.row_bounds
            .retain(|cid, _| live_ids.contains(cid.as_str()));
    }

    /// Clears stale row hover cards and cached bounds whenever the visible row order changes
    /// (list reorder, Done/Reopen, filter/sort change, bucket collapse) even under a still cursor (`KK1`).
    pub(super) fn sync_visible_order(&mut self, next_order: Vec<String>) {
        if self.last_visible_order != next_order {
            self.last_visible_order = next_order;
            self.clear_hover_state();
            for cell in self.row_bounds.values() {
                cell.set(None);
            }
        }
    }

    pub(super) fn render_list_row(
        &self,
        (scope, hide_project_label, indent): (&'static str, bool, bool),
        (project, chat): (&ProjectListItem, &sage_domain::project::AgentRailChat),
        params: &ListViewParams<'_>,
        palette: SagePalette,
        window: &gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        use gpui::{IntoElement as _, ParentElement as _, SharedString, div};
        let linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
        let row_ctx = super::rows::RowCtx {
            scope,
            project_id: &project.id,
            project_name: (!hide_project_label && !project.name.trim().is_empty())
                .then_some(project.name.as_str()),
            branch_name: super::inbox_projection::resolve_chat_branch(
                &project.id,
                params.project_branches,
                linked_pr,
            ),
            device_name: params.device_name,
            harness_brand: super::inbox_projection::resolve_chat_brand(
                chat,
                params.chat_brands,
                params.harnesses,
            ),
            linked_pr,
            diff_stats: params.chat_diff_stats.get(&chat.id).copied(),
            enrichment: params.enrichment,
            show_branches: params.inbox_prefs.3,
            indent,
            active_cid: params.active_cid,
            split_ids: params.split_ids,
            show_badges: params.show_badges,
            show_timestamps: params.show_timestamps,
            now_ms: params.now_ms,
        };
        let row_el = self.render_chat_row(chat, false, &row_ctx, palette, window, cx);
        if self.inbox_buckets.is_attention_fading(&chat.id) {
            use gpui::{Animation, AnimationExt as _, Styled as _, ease_out_quint};
            div()
                .child(row_el)
                .with_animation(
                    SharedString::from(format!("inb-attn-fade-{}", chat.id)),
                    Animation::new(std::time::Duration::from_millis(220))
                        .with_easing(ease_out_quint()),
                    |el, delta| el.opacity(0.2 + 0.8 * delta),
                )
                .into_any_element()
        } else {
            row_el
        }
    }
}
