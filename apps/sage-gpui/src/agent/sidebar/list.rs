//! Inbox chat list (grouped by `Status`, `Project`, or `None`, sorted by `Last activity`
//! or `Created`, filtered by `All` / `Needs attention` / `Working` / `Has PR`),
//! Recent flat list, Projects tree view, and enriched Done row collector.

use std::collections::{HashMap, HashSet};

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::{AgentRailChat, ProjectListItem};

use crate::state::{SidebarRailTab, SidebarSortBy, sort_rail_chats};
use crate::theme::SagePalette;

use super::header::section_label;
use super::inbox_projection::{
    InboxFilter, InboxGroupBy, InboxSortBy, InboxStatusBucket, classify_chat_bucket,
    group_entries_by_project, is_empty_unsent_draft, matches_inbox_filter, resolve_chat_branch,
    resolve_chat_brand, sort_inbox_entries, sorted_chats,
};
use super::row_actions::render_inbox_empty_state;
use super::rows::RowCtx;
use super::snapshot::{ListViewParams, render_sidebar_bootstrap_state};
use super::{AgentSidebar, MAX_RAIL_CHATS, PROJECT_PREVIEW_LIMIT};

impl AgentSidebar {
    pub(super) fn render_chat_list(
        &mut self,
        params: &ListViewParams<'_>,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scroll = self.render_chat_list_scroll(params, palette, window, cx);
        v_flex()
            .id("sb-inbox-hover")
            .flex_1()
            .min_h_0()
            .w_full()
            .when(params.rail_tab == SidebarRailTab::Home, |d| {
                d.on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                    let allow = *hovered
                        && window.is_window_active()
                        && this.read_marks_loaded
                        && this.statuses_loaded;
                    if this.inbox_buckets.set_hovered(allow) {
                        cx.notify();
                    }
                }))
            })
            .child(scroll)
    }

    fn render_chat_list_scroll(
        &mut self,
        params: &ListViewParams<'_>,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // JJ6: reserve 12 px on the right inside the scroll container so the overlay scrollbar
        // sits in its own gutter and never paints over ages, `⋯`, or harness icons.
        let mut list = v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(2.0))
            .py(px(2.0))
            .pr(px(12.0))
            .overflow_y_scrollbar()
            .id("sb-main-scroll");

        if params.rail_tab == SidebarRailTab::Recent {
            for (project, chat) in sorted_chats(
                params.projects,
                params.unscoped_chats,
                SidebarSortBy::LastUpdated,
            )
            .into_iter()
            .filter(|(_, c)| !params.done_ids.contains(&c.id))
            {
                list = list.child(self.render_list_row(
                    ("rec", false, false),
                    (project, chat),
                    params,
                    palette,
                    window,
                    cx,
                ));
            }
            return list;
        }

        if params.rail_tab == SidebarRailTab::Projects {
            if params.projects.is_empty() {
                if let Some(el) = render_sidebar_bootstrap_state(
                    "sidebar-projects-skeleton",
                    params,
                    !params.bootstrap_loaded,
                    &mut self.bootstrap_delay,
                    self.state.clone(),
                    palette,
                    cx,
                ) {
                    return list.child(el);
                }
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
                        list = list.child(self.render_list_row(
                            ("prj", true, true),
                            (project, chat),
                            params,
                            palette,
                            window,
                            cx,
                        ));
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
        let mut resolved_buckets: HashMap<&str, InboxStatusBucket> = HashMap::new();
        let mut visible_ids: HashSet<String> = HashSet::new();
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
                let live_bucket = classify_chat_bucket(vm, self.is_unread(chat, params.active_cid));
                let bucket = self.inbox_buckets.resolve(&chat.id, live_bucket);
                visible_ids.insert(chat.id.clone());
                let has_pr = params
                    .pull_requests
                    .get(&chat.id)
                    .is_some_and(|v| !v.is_empty());
                if matches_inbox_filter(filter, bucket, has_pr) {
                    resolved_buckets.insert(chat.id.as_str(), bucket);
                    entries.push((project, chat));
                }
            }
        }
        self.inbox_buckets.retain_visible(&visible_ids);
        sort_inbox_entries(&mut entries, sort_by, &self.chat_created_at);
        self.inbox_buckets
            .stabilize_order(&mut entries, |(_, chat)| chat.id.as_str());
        entries.truncate(MAX_RAIL_CHATS);
        if entries.is_empty() && active_draft.is_none() {
            if let Some(el) = render_sidebar_bootstrap_state(
                "sidebar-inbox-skeleton",
                params,
                !params.bootstrap_loaded || !self.statuses_loaded,
                &mut self.bootstrap_delay,
                self.state.clone(),
                palette,
                cx,
            ) {
                return list.child(el);
            }
            return list.child(render_inbox_empty_state(
                self.state.clone(),
                filter != InboxFilter::All,
                palette,
            ));
        }

        let row = |scope, hide_proj, project, chat, cx: &mut Context<Self>| {
            self.render_list_row(
                (scope, hide_proj, false),
                (project, chat),
                params,
                palette,
                window,
                cx,
            )
        };
        match group_by {
            InboxGroupBy::None => {
                for (project, chat) in entries {
                    list = list.child(row("flat", false, project, chat, cx));
                }
            }
            InboxGroupBy::Project => {
                if let Some((project, chat)) = active_draft {
                    list = list.child(row("iprj-draft", false, project, chat, cx));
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
                            .when(!group.entries.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_dim)
                                        .child(group.entries.len().to_string()),
                                )
                            }),
                    );
                    if !folded {
                        for (project, chat) in group.entries {
                            list = list.child(row("iprj", true, project, chat, cx));
                        }
                    }
                }
            }
            InboxGroupBy::Status => {
                if let Some((project, chat)) = active_draft {
                    list = list.child(row("urg-draft", false, project, chat, cx));
                }
                let (mut needs_attention, mut working, mut ready_to_review) =
                    (Vec::new(), Vec::new(), Vec::new());
                for (project, chat) in entries {
                    let b = resolved_buckets
                        .get(chat.id.as_str())
                        .copied()
                        .unwrap_or(InboxStatusBucket::ReadyToReview);
                    match b {
                        InboxStatusBucket::NeedsAttention => needs_attention.push((project, chat)),
                        InboxStatusBucket::Working => working.push((project, chat)),
                        InboxStatusBucket::ReadyToReview => ready_to_review.push((project, chat)),
                    }
                }
                let buckets = [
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
                ];
                for (bucket_id, label, scope, amber, group) in buckets {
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
                    if !folded {
                        for (project, chat) in group {
                            list = list.child(row(scope, false, project, chat, cx));
                        }
                    }
                }
            }
        }

        list
    }

    fn render_list_row(
        &self,
        (scope, hide_project_label, indent): (&'static str, bool, bool),
        (project, chat): (&ProjectListItem, &AgentRailChat),
        params: &ListViewParams<'_>,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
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
            indent,
            active_cid: params.active_cid,
            split_ids: params.split_ids,
            show_badges: params.show_badges,
            show_timestamps: params.show_timestamps,
            now_ms: params.now_ms,
        };
        let row_el = self.render_chat_row(chat, false, &row_ctx, palette, window, cx);
        if self.inbox_buckets.is_attention_fading(&chat.id) {
            use gpui::{Animation, AnimationExt as _, ease_out_quint};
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
