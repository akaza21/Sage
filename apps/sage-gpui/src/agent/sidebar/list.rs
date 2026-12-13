//! Urgency-ordered Inbox chat list (`Needs input` -> `Ready to review` -> `Working`),
//! Recent flat list, Projects tree view, and enriched Done row collector.

use std::collections::{HashMap, HashSet};

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_ui_model::{RailAttention, RailSessionStatus};
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::state::{SidebarRailTab, SidebarSortBy, sort_rail_chats};
use crate::theme::SagePalette;

use super::actions::format_relative_age;
use super::footer::DoneRowInfo;
use super::header::section_label;
use super::rows::RowCtx;
use super::{AgentSidebar, MAX_RAIL_CHATS, PROJECT_PREVIEW_LIMIT};

pub(super) struct ListViewParams<'a> {
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) projects: &'a [ProjectListItem],
    pub(super) unscoped_chats: &'a [ProjectListItem],
    pub(super) harnesses: &'a [HarnessDefinition],
    pub(super) chat_brands: &'a HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: &'a HashMap<String, (u64, u64)>,
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) done_ids: &'a HashSet<String>,
    pub(super) device_name: &'a str,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) pull_requests: &'a HashMap<String, Vec<ChatPullRequest>>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

/// Resolves a chat's true harness brand from loaded sessions or SQLite `last_binding_id`,
/// returning `None` (generic icon) when unknown — never inheriting the composer's selected harness.
pub(super) fn resolve_chat_brand(
    chat: &AgentRailChat,
    chat_brands: &HashMap<String, HarnessBrand>,
    harnesses: &[HarnessDefinition],
) -> Option<HarnessBrand> {
    if let Some(brand) = chat_brands.get(&chat.id).copied() {
        return Some(brand);
    }
    let bid = chat.last_binding_id.as_deref()?;
    harnesses
        .iter()
        .find(|h| h.binding_id.as_deref() == Some(bid) || h.id == bid)
        .and_then(|h| h.brand)
        .or(match bid {
            "claude-code-sdk" | "claude-code" | "claude-acp" => Some(HarnessBrand::Claude),
            "codex-app-server" | "codex" => Some(HarnessBrand::Codex),
            "antigravity-acp" | "antigravity" => Some(HarnessBrand::Antigravity),
            "pi-rpc" | "pi" => Some(HarnessBrand::Pi),
            "opencode-acp" | "opencode" => Some(HarnessBrand::OpenCode),
            _ => None,
        })
}

pub(super) fn sorted_chats<'a>(
    projects: &'a [ProjectListItem],
    unscoped_chats: &'a [ProjectListItem],
    sort_by: SidebarSortBy,
) -> Vec<(&'a ProjectListItem, &'a AgentRailChat)> {
    let mut all: Vec<(&ProjectListItem, &AgentRailChat)> = projects
        .iter()
        .chain(unscoped_chats.iter())
        .flat_map(|p| p.rail_chats.iter().map(move |c| (p, c)))
        .collect();
    sort_rail_chats(&mut all, sort_by, |(_, c)| c);
    all.truncate(MAX_RAIL_CHATS);
    all
}

pub(super) fn collect_done_rows(snap: &super::SidebarSnapshot, now_ms: i64) -> Vec<DoneRowInfo> {
    let mut rows: Vec<(&ProjectListItem, &AgentRailChat)> = snap
        .projects
        .iter()
        .chain(snap.unscoped_chats.iter())
        .flat_map(|p| {
            p.rail_chats
                .iter()
                .filter(|c| snap.done_ids.contains(&c.id))
                .map(move |c| (p, c))
        })
        .collect();
    rows.sort_by_key(|(_, c)| std::cmp::Reverse(c.updated_at));
    rows.into_iter()
        .take(MAX_RAIL_CHATS)
        .map(|(p, c)| {
            let title = crate::shell::display_chat_title(&c.title);
            let age = if snap.show_timestamps {
                format_relative_age(c.updated_at, now_ms)
            } else {
                String::new()
            };
            DoneRowInfo {
                project_id: p.id.clone(),
                chat_id: c.id.clone(),
                title,
                pinned: c.pinned,
                project_name: (!p.name.trim().is_empty()).then(|| p.name.clone()),
                harness_brand: resolve_chat_brand(c, &snap.chat_brands, &snap.harnesses),
                linked_pr: snap
                    .pull_requests
                    .get(&c.id)
                    .and_then(|v| v.first())
                    .cloned(),
                age,
            }
        })
        .collect()
}

impl AgentSidebar {
    pub(super) fn render_chat_list(
        &self,
        params: &ListViewParams<'_>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(2.0))
            .py(px(2.0))
            .overflow_y_scrollbar()
            .id("sb-main-scroll");

        let mut ctx = RowCtx {
            scope: "inb",
            project_id: "",
            project_name: None,
            device_name: params.device_name,
            harness_brand: None,
            linked_pr: None,
            diff_stats: None,
            enrichment: params.enrichment,
            indent: false,
            active_cid: params.active_cid,
            split_ids: params.split_ids,
            show_badges: params.show_badges,
            show_timestamps: params.show_timestamps,
            now_ms: params.now_ms,
        };

        if params.rail_tab == SidebarRailTab::Recent {
            for (project, chat) in sorted_chats(
                params.projects,
                params.unscoped_chats,
                SidebarSortBy::LastUpdated,
            )
            .into_iter()
            .filter(|(_, c)| !params.done_ids.contains(&c.id))
            {
                ctx.scope = "rec";
                ctx.project_id = &project.id;
                ctx.project_name =
                    (!project.name.trim().is_empty()).then_some(project.name.as_str());
                ctx.harness_brand = resolve_chat_brand(chat, params.chat_brands, params.harnesses);
                ctx.linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                ctx.diff_stats = params.chat_diff_stats.get(&chat.id).copied();
                ctx.indent = false;
                list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
            }
            return list;
        }

        if params.rail_tab == SidebarRailTab::Projects {
            if params.projects.is_empty() {
                list = list.child(
                    div()
                        .px(px(10.0))
                        .py(px(10.0))
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Click + above to open a project folder."),
                );
            }
            for project in params.projects {
                list = list.child(self.render_project_row(project, palette, cx));
                if self.expanded_projects.contains(&project.id) {
                    let mut visible: Vec<&AgentRailChat> = project
                        .rail_chats
                        .iter()
                        .filter(|c| !params.done_ids.contains(&c.id))
                        .collect();
                    sort_rail_chats(&mut visible, params.sort_by, |c| c);
                    visible.sort_by_key(|c| !c.pinned);
                    visible.truncate(MAX_RAIL_CHATS);
                    let limit = if self.expanded_all.contains(&project.id) {
                        visible.len()
                    } else {
                        PROJECT_PREVIEW_LIMIT
                    };
                    for chat in visible.iter().take(limit) {
                        ctx.scope = "prj";
                        ctx.project_id = &project.id;
                        ctx.project_name = None;
                        ctx.harness_brand =
                            resolve_chat_brand(chat, params.chat_brands, params.harnesses);
                        ctx.linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                        ctx.diff_stats = params.chat_diff_stats.get(&chat.id).copied();
                        ctx.indent = true;
                        list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
                    }
                    if visible.len() > limit {
                        let pid_all = project.id.clone();
                        list = list.child(
                            div()
                                .id(SharedString::from(format!("see-all-{}", project.id)))
                                .pl(px(28.0))
                                .py(px(4.0))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.expanded_all.insert(pid_all.clone());
                                    cx.notify();
                                }))
                                .child(format!("See all ({})", visible.len())),
                        );
                    }
                }
            }
            return list;
        }

        // Default `Home` Inbox: collapsible urgency-ordered buckets (`Needs input` -> `Ready to review` -> `Working`).
        let mut needs_input = Vec::new();
        let mut ready_to_review = Vec::new();
        let mut working = Vec::new();

        for (project, chat) in sorted_chats(params.projects, params.unscoped_chats, params.sort_by)
        {
            if params.done_ids.contains(&chat.id) {
                continue;
            }
            let vm = self.rail_statuses.get(&chat.id).copied();
            if vm.and_then(|v| v.attention) == Some(RailAttention::Approval) {
                needs_input.push((project, chat));
            } else if vm.is_some_and(|v| v.status == RailSessionStatus::Working) {
                working.push((project, chat));
            } else {
                ready_to_review.push((project, chat));
            }
        }

        for bucket in [&mut needs_input, &mut ready_to_review, &mut working] {
            bucket.sort_by_key(|(_, c)| !c.pinned);
        }

        let any_rows =
            !needs_input.is_empty() || !ready_to_review.is_empty() || !working.is_empty();
        if !any_rows {
            return list.child(
                div()
                    .px(px(10.0))
                    .py(px(14.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Inbox is clear. Click New chat to start."),
            );
        }

        for (bucket_id, label, scope, amber, group) in [
            ("bkt-need", "Needs input", "urg-need", true, needs_input),
            (
                "bkt-rev",
                "Ready to review",
                "urg-rev",
                false,
                ready_to_review,
            ),
            ("bkt-work", "Working", "urg-work", false, working),
        ] {
            if group.is_empty() {
                continue;
            }
            let folded = self.collapsed_buckets.contains(bucket_id);
            list = list.child(section_label(
                bucket_id,
                label,
                group.len(),
                amber,
                folded,
                palette,
                cx.listener(move |this, _, _, cx| {
                    if !this.collapsed_buckets.remove(bucket_id) {
                        this.collapsed_buckets.insert(bucket_id);
                    }
                    cx.notify();
                }),
            ));
            if folded {
                continue;
            }
            for (project, chat) in group {
                ctx.scope = scope;
                ctx.project_id = &project.id;
                ctx.project_name =
                    (!project.name.trim().is_empty()).then_some(project.name.as_str());
                ctx.harness_brand = resolve_chat_brand(chat, params.chat_brands, params.harnesses);
                ctx.linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                ctx.diff_stats = params.chat_diff_stats.get(&chat.id).copied();
                ctx.indent = false;
                list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
            }
        }

        list
    }
}
