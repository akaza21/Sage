//! Editor Mode left chrome: `48px` Activity Rail (`Explorer`, `Search`, `Git` with
//! dirty count badge, `Outline`) + collapsible `256px` sidebar panel on `#161615` tray.
//!
//! Strictly pure editor chrome: zero project/chat navigation per `AGENTS.md`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FontWeight, MouseButton,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::InputEvent;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use crate::runtime::{BackendRuntime, MAX_GIT_CHANGES};
use crate::state::{EditorRailTab, EditorTabKind, WorkbenchState};
use crate::theme::SagePalette;

use super::rail_explorer::ExplorerState;
use super::rail_git::GitRailState;
use super::rail_outline::OutlineState;
use super::rail_search::SearchState;

const ACTIVITY_RAIL_WIDTH_PX: f32 = 48.0;

pub(super) enum EditorRailEvent {
    JumpToLine(usize),
}

pub(super) struct EditorRail {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) explorer: ExplorerState,
    pub(super) search: SearchState,
    pub(super) git: GitRailState,
    pub(super) outline: OutlineState,
    last_mode: WorkbenchWindowMode,
    last_repo_sig: u64,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditorRailEvent> for EditorRail {}

impl EditorRail {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = SearchState::new(window, cx);
        let git = GitRailState::new(window, cx);
        let search_sub = cx.subscribe_in(
            &search.search_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.search.run_search(&this.state, cx);
                }
            },
        );
        let commit_sub = cx.subscribe_in(
            &git.commit_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.git.commit_staged(&this.state, cx);
                }
            },
        );
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_project_and_outline(cx);
            cx.notify();
        });
        let (initial_mode, initial_repo_sig) = {
            let st = state.read(cx);
            (st.window_mode, repo_changes_signature(st))
        };
        let mut this = Self {
            state,
            explorer: ExplorerState::new(),
            search,
            git,
            outline: OutlineState::new(),
            last_mode: initial_mode,
            last_repo_sig: initial_repo_sig,
            _subs: vec![search_sub, commit_sub, state_sub],
        };
        this.sync_project_and_outline(cx);
        this
    }

    fn sync_project_and_outline(&mut self, cx: &mut Context<Self>) {
        let (pid, mode, repo_sig) = {
            let st = self.state.read(cx);
            (
                st.active_project.as_ref().map(|p| p.id.clone()),
                st.window_mode,
                repo_changes_signature(st),
            )
        };
        let entered_editor =
            mode == WorkbenchWindowMode::Editor && self.last_mode != WorkbenchWindowMode::Editor;
        let repo_changed = repo_sig != self.last_repo_sig;
        self.last_mode = mode;
        self.last_repo_sig = repo_sig;

        if pid != self.explorer.loaded_project_id {
            self.search.clear();
            self.outline.clear();
            self.git.clear_confirm_discard();
            self.explorer.reset_for_project(&self.state, pid, cx);
        } else if mode == WorkbenchWindowMode::Editor && (entered_editor || repo_changed) {
            self.explorer.refresh(&self.state, cx);
        }
        self.outline.refresh_if_needed(&self.state, false, cx);
    }

    fn render_activity_rail(
        &self,
        active_tab: EditorRailTab,
        collapsed: bool,
        dirty_count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const ITEMS: [(EditorRailTab, &str, AssetIcon, &str); 4] = [
            (
                EditorRailTab::Explorer,
                "editor-rail-explorer",
                AssetIcon::Folder,
                "Explorer",
            ),
            (
                EditorRailTab::Search,
                "editor-rail-search",
                AssetIcon::Search,
                "Search",
            ),
            (
                EditorRailTab::Git,
                "editor-rail-git",
                AssetIcon::GitBranch,
                "Source Control",
            ),
            (
                EditorRailTab::Outline,
                "editor-rail-outline",
                AssetIcon::ListTree,
                "Outline",
            ),
        ];

        let mut rail = v_flex()
            .w(px(ACTIVITY_RAIL_WIDTH_PX))
            .flex_shrink_0()
            .h_full()
            .items_center()
            .gap(px(4.0))
            .pt(px(6.0))
            .pb(px(10.0))
            .bg(palette.window)
            .border_r_1()
            .border_color(palette.hairline);

        for (tab, id, icon, tip) in ITEMS {
            let active = !collapsed && active_tab == tab;
            let show_badge = tab == EditorRailTab::Git && dirty_count > 0;
            let badge = if dirty_count > 99 {
                "99+".to_owned()
            } else {
                dirty_count.to_string()
            };
            rail = rail.child(
                div()
                    .w_full()
                    .h(px(40.0))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .left_0()
                                .w(px(3.0))
                                .h(px(18.0))
                                .rounded_r(px(2.0))
                                .bg(palette.accent),
                        )
                    })
                    .child(
                        h_flex()
                            .id(id)
                            .size(px(36.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(active, |b| b.bg(palette.row_selected))
                            .when(!active, |b| b.hover(move |s| s.bg(palette.row_hover)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default();
                            })
                            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                            .child(Icon::new(icon).size(px(16.0)).text_color(if active {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |st, cx| {
                                    if st.editor_rail_tab == tab && !st.sidebar_collapsed {
                                        st.sidebar_collapsed = true;
                                    } else {
                                        st.editor_rail_tab = tab;
                                        st.sidebar_collapsed = false;
                                    }
                                    cx.notify();
                                });
                                if tab == EditorRailTab::Outline {
                                    this.outline.refresh_if_needed(&this.state, true, cx);
                                }
                            })),
                    )
                    .when(show_badge, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .bottom(px(3.0))
                                .right(px(4.0))
                                .min_w(px(15.0))
                                .h(px(14.0))
                                .px(px(3.0))
                                .rounded_full()
                                .bg(palette.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_inverse)
                                .child(badge),
                        )
                    }),
            );
        }

        let settings_st = self.state.clone();
        rail.child(div().flex_1()).child(
            h_flex()
                .id("editor-rail-settings")
                .size(px(36.0))
                .rounded(px(8.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(|window, cx| Tooltip::new("Settings (Ctrl+,)").build(window, cx))
                .child(
                    Icon::new(AssetIcon::Settings)
                        .size(px(16.0))
                        .text_color(palette.text_muted),
                )
                .on_click(move |_, _, cx| {
                    settings_st.update(cx, |s, cx| s.open_settings(cx));
                }),
        )
    }
}

impl Render for EditorRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.git.flush_pending_clear(window, cx);
        let (palette, active_tab, collapsed, rail_width, is_docked, dirty_count) = {
            let st = self.state.read(cx);
            let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
            let docked =
                st.editor_review.session.as_ref().is_some_and(|s| {
                    s.popover_mode == sage_ui_model::EditorChatPopoverMode::Docked
                });
            (
                st.palette(),
                st.editor_rail_tab,
                st.sidebar_collapsed,
                st.editor_tool_rail_width,
                docked,
                dirty.min(MAX_GIT_CHANGES),
            )
        };
        let viewport_w = f32::from(window.viewport_size().width);
        let docked_reserve = if is_docked { 360.0 } else { 0.0 };
        let max_rail = (viewport_w - ACTIVITY_RAIL_WIDTH_PX - docked_reserve - 240.0).max(200.0);
        let effective_rail_w = rail_width.min(max_rail);

        let activity = self.render_activity_rail(active_tab, collapsed, dirty_count, palette, cx);
        let mut root = h_flex()
            .h_full()
            .flex_shrink_0()
            .bg(palette.window)
            .overflow_hidden()
            .child(activity);

        if !collapsed {
            let panel = match active_tab {
                EditorRailTab::Explorer => self.explorer.render(self, palette, cx),
                EditorRailTab::Search => self.search.render(palette, cx),
                EditorRailTab::Git => self.git.render(self, palette, cx),
                EditorRailTab::Outline => self.outline.render(palette, cx),
            };
            root = root.child(
                v_flex()
                    .w(px(effective_rail_w))
                    .h_full()
                    .flex_shrink_0()
                    .bg(palette.window)
                    .overflow_hidden()
                    .child(panel),
            );
        }
        root
    }
}

fn repo_changes_signature(st: &WorkbenchState) -> u64 {
    let mut h = DefaultHasher::new();
    for root in &st.repositories.roots {
        root.root_id.hash(&mut h);
        root.changes.len().hash(&mut h);
        for ch in &root.changes {
            ch.resource.relative_path.hash(&mut h);
            ch.worktree_status.hash(&mut h);
            ch.index_status.hash(&mut h);
        }
    }
    h.finish()
}

pub(super) fn project_and_runtime(
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> Option<(String, BackendRuntime)> {
    let st = state.read(cx);
    let pid = st.active_project.as_ref()?.id.clone();
    Some((pid, st.runtime.clone()))
}

pub(super) fn section_header(
    title: &str,
    btn_id: &'static str,
    tip: &'static str,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .h(px(44.0))
        .px_3()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .truncate()
                .child(title.to_owned()),
        )
        .child(
            h_flex()
                .id(btn_id)
                .size(px(26.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(
                    Icon::new(AssetIcon::RefreshCw)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .on_click(on_click),
        )
        .into_any_element()
}

pub(super) fn active_tab_project_resource(st: &WorkbenchState) -> Option<(String, ResourceRef)> {
    let active_id = st.active_editor_tab_id.as_deref()?;
    match &st.editor_tabs.iter().find(|t| t.id == active_id)?.kind {
        EditorTabKind::File {
            project_id,
            resource,
            ..
        }
        | EditorTabKind::Diff {
            project_id,
            resource,
            ..
        } => Some((project_id.clone(), resource.clone())),
        EditorTabKind::Settings => None,
    }
}

pub(super) fn active_tab_resource(st: &WorkbenchState) -> Option<ResourceRef> {
    let (pid, resource) = active_tab_project_resource(st)?;
    let active_pid = st.active_project.as_ref()?.id.as_str();
    (pid == active_pid).then_some(resource)
}
