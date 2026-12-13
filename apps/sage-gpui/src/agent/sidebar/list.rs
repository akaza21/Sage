//! Inbox chat list (grouped by `Status`, `Project`, or `None`, sorted by `Last activity`
//! or `Created`, filtered by `All` / `Needs attention` / `Working` / `Has PR`),
//! Recent flat list, Projects tree view, and enriched Done row collector.

use std::collections::{HashMap, HashSet};

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::state::{SidebarRailTab, SidebarSortBy, sort_rail_chats};
use crate::theme::SagePalette;

use super::header::section_label;
use super::inbox_projection::{
    InboxFilter, InboxGroupBy, InboxSortBy, InboxStatusBucket, classify_chat_bucket,
    group_entries_by_project, is_empty_unsent_draft, matches_inbox_filter, resolve_chat_branch,
    resolve_chat_brand, sort_inbox_entries, sorted_chats,
};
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
            branch_name: None,
            device_name: params.device_name,
            harness_brand: None,
            linked_pr: None,
            diff_stats: None,
            enrichment: params.enrichment,
            show_branches: params.inbox_prefs.3,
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
                let linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                ctx.scope = "rec";
                ctx.project_id = &project.id;
                ctx.project_name =
                    (!project.name.trim().is_empty()).then_some(project.name.as_str());
                ctx.branch_name =
                    resolve_chat_branch(&project.id, params.project_branches, linked_pr);
                ctx.harness_brand = resolve_chat_brand(chat, params.chat_brands, params.harnesses);
                ctx.linked_pr = linked_pr;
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
                        let linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                        ctx.scope = "prj";
                        ctx.project_id = &project.id;
                        ctx.project_name = None;
                        ctx.branch_name =
                            resolve_chat_branch(&project.id, params.project_branches, linked_pr);
                        ctx.harness_brand =
                            resolve_chat_brand(chat, params.chat_brands, params.harnesses);
                        ctx.linked_pr = linked_pr;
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

        // `Home` Inbox: applies persisted Filter, Sort by, and Group by (`Status` / `Project` / `None`).
        let group_by = InboxGroupBy::from_key(params.inbox_prefs.0);
        let sort_by = InboxSortBy::from_key(params.inbox_prefs.1);
        let filter = InboxFilter::from_key(params.inbox_prefs.2);

        let mut active_draft: Option<(&ProjectListItem, &AgentRailChat)> = None;
        let mut entries: Vec<(&ProjectListItem, &AgentRailChat)> = Vec::new();
        for project in params.projects.iter().chain(params.unscoped_chats.iter()) {
            for chat in &project.rail_chats {
                if params.done_ids.contains(&chat.id) {
                    continue;
                }
                let vm = self.rail_statuses.get(&chat.id).copied();
                if is_empty_unsent_draft(chat, vm) {
                    if filter == InboxFilter::All && params.active_cid == Some(chat.id.as_str()) {
                        active_draft = Some((project, chat));
                    }
                    continue;
                }
                let bucket = classify_chat_bucket(vm, self.is_unread(chat, params.active_cid));
                let has_pr = params
                    .pull_requests
                    .get(&chat.id)
                    .is_some_and(|v| !v.is_empty());
                if matches_inbox_filter(filter, bucket, has_pr) {
                    entries.push((project, chat));
                }
            }
        }
        sort_inbox_entries(&mut entries, sort_by, &self.chat_created_at);
        entries.truncate(MAX_RAIL_CHATS);
        if entries.is_empty() && active_draft.is_none() {
            if filter != InboxFilter::All {
                let reset_st = self.state.clone();
                return list.child(
                    v_flex()
                        .px(px(10.0))
                        .py(px(14.0))
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child("No chats match this filter."),
                        )
                        .child(
                            div()
                                .id("sb-inbox-reset-filter")
                                .cursor_pointer()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.accent_text)
                                .on_click(move |_, _, cx| {
                                    reset_st.update(cx, |s, cx| {
                                        s.set_inbox_display_option(
                                            None,
                                            None,
                                            Some(SidebarEnrichment::FILTER_ALL),
                                            None,
                                            cx,
                                        );
                                    });
                                })
                                .child("Show all chats"),
                        ),
                );
            }
            return list.child(
                div()
                    .px(px(10.0))
                    .py(px(14.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Inbox is clear. Click New chat to start."),
            );
        }

        let make_row = |scope: &'static str,
                        hide_project_label: bool,
                        project: &ProjectListItem,
                        chat: &AgentRailChat,
                        cx: &mut Context<Self>| {
            let linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
            let row_ctx = RowCtx {
                scope,
                project_id: &project.id,
                project_name: (!hide_project_label && !project.name.trim().is_empty())
                    .then_some(project.name.as_str()),
                branch_name: resolve_chat_branch(&project.id, params.project_branches, linked_pr),
                device_name: params.device_name,
                harness_brand: resolve_chat_brand(chat, params.chat_brands, params.harnesses),
                linked_pr,
                diff_stats: params.chat_diff_stats.get(&chat.id).copied(),
                enrichment: params.enrichment,
                show_branches: params.inbox_prefs.3,
                indent: false,
                active_cid: params.active_cid,
                split_ids: params.split_ids,
                show_badges: params.show_badges,
                show_timestamps: params.show_timestamps,
                now_ms: params.now_ms,
            };
            self.render_chat_row(chat, false, &row_ctx, palette, cx)
        };

        match group_by {
            InboxGroupBy::None => {
                for (project, chat) in entries {
                    list = list.child(make_row("flat", false, project, chat, cx));
                }
            }
            InboxGroupBy::Project => {
                if let Some((project, chat)) = active_draft {
                    list = list.child(make_row("iprj-draft", false, project, chat, cx));
                }
                for group in group_entries_by_project(entries) {
                    let pid = group.project_id.to_owned();
                    let folded = self.collapsed_inbox_projects.contains(group.project_id);
                    let (chev, folder) = if folded {
                        (IconName::ChevronRight, AssetIcon::Folder)
                    } else {
                        (IconName::ChevronDown, AssetIcon::FolderOpen)
                    };
                    list = list.child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "inb-proj-grp-{}",
                                group.project_id
                            )))
                            .h(px(25.0))
                            .px(px(8.0))
                            .mt(px(8.0))
                            .rounded(px(6.0))
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.row_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.collapsed_inbox_projects.remove(&pid) {
                                    this.collapsed_inbox_projects.insert(pid.clone());
                                }
                                cx.notify();
                            }))
                            .child(Icon::new(chev).size(px(10.0)).text_color(palette.text_dim))
                            .child(
                                Icon::new(folder)
                                    .size(px(12.0))
                                    .text_color(palette.text_muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_muted)
                                    .child(group.label.to_owned()),
                            )
                            .when(!group.entries.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_dim)
                                        .child(group.entries.len().to_string()),
                                )
                            }),
                    );
                    if folded {
                        continue;
                    }
                    for (project, chat) in group.entries {
                        list = list.child(make_row("iprj", true, project, chat, cx));
                    }
                }
            }
            InboxGroupBy::Status => {
                if let Some((project, chat)) = active_draft {
                    list = list.child(make_row("urg-draft", false, project, chat, cx));
                }
                let (mut needs_attention, mut working, mut ready_to_review) =
                    (Vec::new(), Vec::new(), Vec::new());
                for (project, chat) in entries {
                    let vm = self.rail_statuses.get(&chat.id).copied();
                    match classify_chat_bucket(vm, self.is_unread(chat, params.active_cid)) {
                        InboxStatusBucket::NeedsAttention => needs_attention.push((project, chat)),
                        InboxStatusBucket::Working => working.push((project, chat)),
                        InboxStatusBucket::ReadyToReview => ready_to_review.push((project, chat)),
                    }
                }
                for (bucket_id, label, scope, amber, group) in [
                    (
                        "bkt-need",
                        "Needs attention",
                        "urg-need",
                        true,
                        needs_attention,
                    ),
                    ("bkt-work", "Working", "urg-work", false, working),
                    (
                        "bkt-rev",
                        "Ready to review",
                        "urg-rev",
                        false,
                        ready_to_review,
                    ),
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
                        list = list.child(make_row(scope, false, project, chat, cx));
                    }
                }
            }
        }

        list
    }
}
