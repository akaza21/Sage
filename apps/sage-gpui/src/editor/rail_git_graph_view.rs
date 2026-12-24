use gpui::{
    AnyElement, App, ClickEvent, Context, Div, SharedString, Window, div, prelude::*, px,
    uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;

use crate::loading::render_list_skeleton;
use crate::popover::bounds_tracker;
use crate::theme::SagePalette;
use crate::ui::{
    ContextMenu, ContextMenuItem, Labeled as _, copy_and_toast, first_click, panel_icon_button,
};

use super::git_rules::{Transport, has_conflicts, push_remote, root_display_labels, usual_remote};
use super::rail::EditorRail;
use super::rail_git_graph::{CommitGraph, GraphMenu, Repository, repositories};
use super::rail_git_rows::reveal;
use super::rail_outline::pane_below_tree;
use super::rail_rows::{notice_text, pane_header};

const PANE: &str = "rail-pane-graph";
const MENU_ID: &str = "commit-graph-menu";

type Cx<'a> = Context<'a, CommitGraph>;

impl CommitGraph {
    pub(super) fn root<'a>(&self, cx: &'a App) -> Option<&'a RootRepositoryStatus> {
        let shown = self.repository.as_ref()?;
        let roots = &self.state.read(cx).repositories.roots;
        roots.iter().find(|root| root.root_id == shown.root_id)
    }

    fn repository_names(&self, cx: &App) -> Vec<(String, String)> {
        let state = self.state.read(cx);
        let labels = state
            .active_project
            .as_ref()
            .map(|project| root_display_labels(&project.roots))
            .unwrap_or_default();
        repositories(&state.repositories.roots)
            .map(|root| {
                let name = labels.get(&root.root_id).unwrap_or(&root.root_id);
                (root.root_id.clone(), name.clone())
            })
            .collect()
    }

    fn render_header(&self, palette: SagePalette, cx: &mut Cx) -> Div {
        let group = SharedString::from(PANE);
        let names = self.repository_names(cx);
        let shown = self.repository.as_ref().map(|it| &it.root_id);
        let name = names.iter().find(|(root_id, _)| Some(root_id) == shown);
        let name = name.filter(|_| self.open && names.len() > 1);
        h_flex()
            .flex_shrink_0()
            .child(
                pane_header(PANE, "Graph", self.open, palette)
                    .mx_0()
                    .flex_1()
                    .min_w_0()
                    .on_click(cx.listener(|this, _, _, cx| this.set_open(!this.open, cx))),
            )
            .children(name.map(|(_, name)| {
                Button::new("graph-repository")
                    .debug_selector(|| "graph-repository".into())
                    .xsmall()
                    .ghost()
                    .max_w(px(96.0))
                    .text_color(palette.text_muted)
                    .label(name.clone())
                    .labeled(format!("{name}, show another repository"))
                    .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                        this.menu = Some((GraphMenu::Repositories, click.position()));
                        cx.notify();
                    }))
            }))
            .when(self.open, |header| {
                header.children(self.transport_buttons(&group, palette, cx))
            })
    }

    fn transport_buttons(
        &self,
        group: &SharedString,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Vec<AnyElement> {
        let (Some(root), Some(rail)) = (self.root(cx), self.rail.upgrade()) else {
            return Vec::new();
        };
        let git = &rail.read(cx).git;
        let remote = usual_remote(root);
        let can_use = !git.busy && !root.truncated && !has_conflicts(root) && remote.is_some();
        let can_pull = can_use && root.upstream.is_some();
        let can_push = can_use && push_remote(root).is_some();
        let root_id = root.root_id.clone();
        let remote = remote.unwrap_or_default();
        let button =
            |id: &'static str,
             icon: AssetIcon,
             label: &'static str,
             can_run: bool,
             run: fn(&mut EditorRail, String, String, &mut Context<EditorRail>)| {
                let (root_id, remote) = (root_id.clone(), remote.clone());
                let button = panel_icon_button(id, icon, label)
                    .debug_selector(move || id.into())
                    .disabled(!can_run)
                    .on_click(first_click(cx.listener(move |this, _, _, cx| {
                        let (root_id, remote) = (root_id.clone(), remote.clone());
                        let _ = this
                            .rail
                            .update(cx, |rail, cx| run(rail, root_id, remote, cx));
                    })));
                reveal(button, group, palette).into_any_element()
            };
        let mut buttons = vec![
            button(
                "graph-fetch",
                AssetIcon::CloudDownload,
                "Fetch",
                can_use,
                |rail, root, remote, cx| {
                    rail.git
                        .remote_transport(&rail.state, root, remote, Transport::Fetch, cx);
                },
            ),
            button(
                "graph-pull",
                AssetIcon::ArrowDown,
                "Pull",
                can_pull,
                |rail, root, _, cx| {
                    rail.git.pull_root(&rail.state, root, cx);
                },
            ),
            button(
                "graph-push",
                AssetIcon::ArrowUp,
                "Push",
                can_push,
                |rail, root, remote, cx| {
                    rail.git
                        .remote_transport(&rail.state, root, remote, Transport::Push, cx);
                },
            ),
        ];
        let refresh = panel_icon_button("graph-refresh", AssetIcon::RefreshCw, "Refresh")
            .debug_selector(|| "graph-refresh".into())
            .on_click(cx.listener(|this, _, _, cx| this.look_for_news(true, cx)));
        buttons.push(reveal(refresh, group, palette).into_any_element());
        buttons
    }

    fn render_body(&self, palette: SagePalette, cx: &mut Cx) -> AnyElement {
        let count = self.row_count();
        if count > 0 {
            let rows = cx.processor(|this, rows, _, cx| this.render_rows(rows, cx));
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("commit-graph-rows", count, rows)
                        .size_full()
                        .track_scroll(&self.scroll),
                )
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element();
        }
        if self.task.is_some() {
            return render_list_skeleton("commit-graph-skeleton", 3, palette, true)
                .into_any_element();
        }
        let note = if self.repository.is_some() {
            "No commits yet."
        } else {
            "There is no Git repository to show."
        };
        notice_text(note.into(), palette.text_muted)
    }

    fn render_menu(&self, window: &mut Window, cx: &mut Cx) -> Option<AnyElement> {
        let (menu, at) = self.menu.as_ref()?;
        let rows = match menu {
            GraphMenu::Commit(oid) => {
                let commit = self.commits.iter().find(|it| it.commit.oid == *oid)?;
                let copy =
                    |id: &'static str, label: &'static str, text: &str, done: &'static str| {
                        let (state, text) = (self.state.clone(), text.to_owned());
                        ContextMenuItem::new(id, label, move |_, cx| {
                            copy_and_toast(&state, text.clone(), done, cx);
                        })
                    };
                let subject = &commit.commit.subject;
                vec![
                    copy(
                        "graph-copy-id",
                        "Copy Commit ID",
                        oid,
                        "Copied the commit ID.",
                    ),
                    copy(
                        "graph-copy-title",
                        "Copy Commit Title",
                        subject,
                        "Copied the commit title.",
                    ),
                ]
            }
            GraphMenu::Repositories => {
                let project_id = self.repository.as_ref()?.project_id.clone();
                let names = self.repository_names(cx).into_iter();
                names
                    .map(|(root_id, name)| {
                        let graph = cx.weak_entity();
                        let repository = Repository {
                            project_id: project_id.clone(),
                            root_id: root_id.clone(),
                        };
                        ContextMenuItem::new(root_id, name, move |_, cx| {
                            let _ = graph.update(cx, |this, cx| {
                                this.show_repository(Some(repository.clone()), cx);
                            });
                        })
                    })
                    .collect()
            }
        };
        let menu = ContextMenu {
            id: MENU_ID,
            width: 200.0,
            groups: vec![rows],
            at: (*at).into(),
            host_bounds: &self.bounds,
        };
        let graph = cx.weak_entity();
        let close = move |cx: &mut App| {
            let _ = graph.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        };
        Some(menu.render(self.state.read(cx).palette(), window, close, cx))
    }
}

impl Render for CommitGraph {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        pane_below_tree(self.open, palette)
            .relative()
            .group(PANE)
            .child(bounds_tracker(self.bounds.clone()))
            .child(self.render_header(palette, cx))
            .when(self.open, |pane| {
                pane.flex_grow(2.0)
                    .min_h(px(120.0))
                    .child(self.render_body(palette, cx))
            })
            .children(self.render_menu(window, cx))
    }
}
