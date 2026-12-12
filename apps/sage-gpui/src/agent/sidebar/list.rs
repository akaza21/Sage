//! Main sidebar chat list rendering (flat, status-grouped, and project-grouped views).

use std::collections::HashSet;

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;
use sage_domain::project::{AgentRailChat, ProjectListItem};

use crate::state::{SidebarGroupBy, SidebarRailTab};
use crate::theme::SagePalette;

use super::actions::format_relative_age;
use super::header::{section_hdr, section_label};
use super::rows::RowCtx;
use super::{AgentSidebar, MAX_PINNED_CHATS, MAX_RAIL_CHATS, PROJECT_PREVIEW_LIMIT};

pub(super) struct ListViewParams<'a> {
    pub(super) rail_tab: SidebarRailTab,
    pub(super) group_by: SidebarGroupBy,
    pub(super) projects: &'a [ProjectListItem],
    pub(super) unscoped_chats: &'a [ProjectListItem],
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) done_ids: &'a HashSet<String>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

pub(super) fn sorted_chats<'a>(
    projects: &'a [ProjectListItem],
    unscoped_chats: &'a [ProjectListItem],
) -> Vec<(&'a ProjectListItem, &'a AgentRailChat)> {
    let mut all: Vec<(&ProjectListItem, &AgentRailChat)> = projects
        .iter()
        .chain(unscoped_chats.iter())
        .flat_map(|p| {
            p.rail_chats
                .iter()
                .take(MAX_RAIL_CHATS)
                .map(move |c| (p, c))
        })
        .collect();
    all.sort_by_key(|(_, c)| std::cmp::Reverse(c.updated_at));
    all.truncate(MAX_RAIL_CHATS);
    all
}

pub(super) fn collect_done_rows(
    projects: &[ProjectListItem],
    unscoped_chats: &[ProjectListItem],
    done_ids: &HashSet<String>,
    show_timestamps: bool,
    now_ms: i64,
) -> Vec<(String, String, String)> {
    projects
        .iter()
        .chain(unscoped_chats.iter())
        .flat_map(|p| p.rail_chats.iter().filter(|c| done_ids.contains(&c.id)))
        .take(MAX_RAIL_CHATS)
        .map(|c| {
            let title = if c.title.trim().is_empty() {
                "Untitled chat".into()
            } else {
                c.title.clone()
            };
            let age = if show_timestamps {
                format_relative_age(c.updated_at, now_ms)
            } else {
                String::new()
            };
            (c.id.clone(), title, age)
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
            scope: "p",
            project_id: "",
            subtitle: None,
            indent: false,
            active_cid: params.active_cid,
            split_ids: params.split_ids,
            show_badges: params.show_badges,
            show_timestamps: params.show_timestamps,
            now_ms: params.now_ms,
        };

        if params.rail_tab == SidebarRailTab::Recent
            || (params.rail_tab == SidebarRailTab::Home && params.group_by == SidebarGroupBy::None)
        {
            list = list.child(section_hdr(
                "Chats",
                "sb-flat-new",
                "New chat",
                palette,
                cx.listener(|this, _, _, cx| this.new_chat_in_project(None, cx)),
            ));
            for (project, chat) in sorted_chats(params.projects, params.unscoped_chats)
                .into_iter()
                .filter(|(_, c)| !params.done_ids.contains(&c.id))
            {
                ctx.scope = "flat";
                ctx.project_id = &project.id;
                ctx.subtitle = (!project.name.is_empty()).then_some(project.name.as_str());
                ctx.indent = false;
                list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
            }
            return list;
        }

        if params.rail_tab == SidebarRailTab::Home && params.group_by == SidebarGroupBy::Status {
            let mut running = Vec::new();
            let mut idle = Vec::new();
            let mut done = Vec::new();
            for (project, chat) in sorted_chats(params.projects, params.unscoped_chats) {
                if params.done_ids.contains(&chat.id) {
                    done.push((project, chat));
                } else if self.rail_statuses.get(&chat.id).is_some_and(|v| v.live) {
                    running.push((project, chat));
                } else {
                    idle.push((project, chat));
                }
            }
            for (label, scope, is_done, group) in [
                ("Running", "st-run", false, running),
                ("Idle", "st-idle", false, idle),
                ("Done", "st-done", true, done),
            ] {
                list = list.child(section_label(label, palette));
                for (project, chat) in group {
                    ctx.scope = scope;
                    ctx.project_id = &project.id;
                    ctx.subtitle = (!project.name.is_empty()).then_some(project.name.as_str());
                    ctx.indent = false;
                    list = list.child(self.render_chat_row(chat, is_done, &ctx, palette, cx));
                }
            }
            return list;
        }

        let pinned: Vec<(&ProjectListItem, &AgentRailChat)> = params
            .projects
            .iter()
            .chain(params.unscoped_chats.iter())
            .flat_map(|p| {
                p.rail_chats
                    .iter()
                    .filter(|c| c.pinned && !params.done_ids.contains(&c.id))
                    .map(move |c| (p, c))
            })
            .take(MAX_PINNED_CHATS)
            .collect();

        if params.rail_tab == SidebarRailTab::Home && !pinned.is_empty() {
            list = list.child(section_label("Pinned", palette));
            for (project, chat) in pinned {
                ctx.scope = "pin";
                ctx.project_id = &project.id;
                ctx.subtitle = None;
                ctx.indent = false;
                list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
            }
        }

        list = list.child(section_hdr(
            "Projects",
            "sb-add-proj",
            "Open folder",
            palette,
            cx.listener(|this, _, _, cx| this.open_project_folder(cx)),
        ));
        if params.projects.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Click + to open a project folder."),
            );
        }

        for project in params.projects {
            list = list.child(self.render_project_row(project, palette, cx));
            if self.expanded_projects.contains(&project.id) {
                let visible: Vec<&AgentRailChat> = project
                    .rail_chats
                    .iter()
                    .filter(|c| {
                        !params.done_ids.contains(&c.id)
                            && (params.rail_tab == SidebarRailTab::Projects || !c.pinned)
                    })
                    .take(MAX_RAIL_CHATS)
                    .collect();
                let limit = if self.expanded_all.contains(&project.id) {
                    visible.len()
                } else {
                    PROJECT_PREVIEW_LIMIT
                };
                for chat in visible.iter().take(limit) {
                    ctx.scope = "prj";
                    ctx.project_id = &project.id;
                    ctx.subtitle = None;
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

        if params.rail_tab == SidebarRailTab::Home {
            list = list.child(section_hdr(
                "Chats",
                "sb-chats-new",
                "New chat",
                palette,
                cx.listener(|this, _, _, cx| this.new_chat_in_project(None, cx)),
            ));
            let standalone = params.unscoped_chats.iter().flat_map(|p| {
                p.rail_chats
                    .iter()
                    .filter(|c| !c.pinned && !params.done_ids.contains(&c.id))
                    .map(move |c| (p, c, false))
            });
            let collapsed_proj = params
                .projects
                .iter()
                .filter(|p| !self.expanded_projects.contains(&p.id))
                .flat_map(|p| {
                    p.rail_chats
                        .iter()
                        .filter(|c| !c.pinned && !params.done_ids.contains(&c.id))
                        .map(move |c| (p, c, true))
                });
            for (project, chat, show_sub) in standalone.chain(collapsed_proj).take(MAX_RAIL_CHATS) {
                ctx.scope = "ext";
                ctx.project_id = &project.id;
                ctx.subtitle =
                    (show_sub && !project.name.is_empty()).then_some(project.name.as_str());
                ctx.indent = false;
                list = list.child(self.render_chat_row(chat, false, &ctx, palette, cx));
            }
        }

        list
    }
}
