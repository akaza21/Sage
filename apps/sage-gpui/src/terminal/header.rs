use gpui::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::bounds_tracker;
use crate::shell::{ToggleTerminal, with_keys};
use crate::theme::{SagePalette, ui_px};
use crate::ui::panel_icon_button;

use super::header_menu::HeaderMenu;
use super::output::{render_output_actions, render_panel_tabs};
use super::problems::problem_badge_count;
use super::registry::{TabPhase, TerminalSlot};
use super::session::TerminalTab;
use super::{BottomPanelTab, TerminalCommand, TerminalDock};

impl TerminalDock {
    pub fn owner_memory_stat(&self) -> sage_resource_monitor::OwnerMemoryStat {
        let live_bytes: u64 = self
            .sessions
            .values()
            .map(TerminalTab::estimated_scrollback_bytes)
            .fold(0u64, u64::saturating_add);
        let live_ptys = self
            .sessions
            .values()
            .filter(|tab| tab.pty.is_some())
            .count();
        sage_resource_monitor::OwnerMemoryStat {
            owner_key: "terminal.dock".to_owned(),
            class: sage_resource_monitor::OwnerRetentionClass::ActiveCommand,
            live_bytes,
            live_count: self.sessions.len(),
            cap_bytes: None,
            cap_count: None,
            active_jobs: live_ptys,
            active_subscriptions: 0,
        }
    }

    pub(super) fn sync_tab_host_names(&mut self, cx: &App) -> bool {
        let state = self.state.read(cx);
        let mut changed = false;
        for tab in self.sessions.values_mut() {
            let next = state.host_display_name(&tab.host_id);
            if tab.host_display_name != next {
                tab.host_display_name = next;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn slot_label(&self, slot: &TerminalSlot) -> String {
        match self.sessions.get(&slot.tab_id) {
            Some(tab) => tab.display_label(),
            None if slot.is_starting() => "Starting…".to_owned(),
            None => "Terminal".to_owned(),
        }
    }

    pub(crate) fn visible_tab_headers(&self) -> Vec<(usize, String, bool, bool)> {
        let active = self.active_tab_id();
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        let tabs = self.registry.tabs_of_host(host_id, &project).map(|slot| {
            let is_active = active == Some(slot.tab_id);
            let has_ended = slot.phase == TabPhase::Ended;
            (slot.tab_id, self.slot_label(slot), is_active, has_ended)
        });
        tabs.collect()
    }

    pub(crate) fn start_rename_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.sessions.get(&tab_id);
        let current = tab.map(|tab| tab.display_label()).unwrap_or_default();
        self.renaming_tab = Some(tab_id);
        self.pending_rename_focus = true;
        self.pending_focus = false;
        self.rename_input
            .update(cx, |input, cx| input.set_value(current, window, cx));
        cx.notify();
    }

    pub(crate) fn commit_rename_tab(
        &mut self,
        refocus_terminal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.renaming_tab.take() else {
            return;
        };
        let name = self.rename_input.read(cx).value();
        if let Some(tab) = self.sessions.get_mut(&tab_id) {
            tab.custom_title = Some(name.trim().chars().take(120).collect());
        }
        if refocus_terminal {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming_tab.take().is_some() {
            self.pending_rename_focus = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }
}

pub(super) const HEADER_HEIGHT: f32 = 32.0;

pub(super) fn render_header(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let tab_kind = dock.active_panel_tab;
    let problem_count = problem_badge_count(dock.state.read(cx));
    let (fill_icon, fill_label) = if dock.state.read(cx).editor_panel_fills_center {
        (IconName::ChevronDown, "Restore panel size")
    } else {
        (IconName::ChevronUp, "Fill the center")
    };

    h_flex()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .justify_between()
        .gap_2()
        .px(px(8.0))
        .child(render_panel_tabs(tab_kind, problem_count, palette, cx))
        .child(match tab_kind {
            BottomPanelTab::Output => render_output_actions(palette).into_any_element(),
            BottomPanelTab::Problems => div().flex_1().into_any_element(),
            BottomPanelTab::Terminal => {
                render_terminal_actions(dock, palette, cx).into_any_element()
            }
        })
        .child(
            panel_icon_button("term-fill-center", fill_icon, fill_label)
                .debug_selector(|| "term-fill-center".to_owned())
                .on_click(cx.listener(|dock, _, window, cx| {
                    window.focus(&dock.panel_focus_handle(cx), cx);
                    dock.state.update(cx, |state, cx| {
                        state.editor_panel_fills_center ^= true;
                        cx.notify();
                    });
                })),
        )
        .child(
            panel_icon_button(
                "term-close-dock",
                IconName::Close,
                with_keys("Hide Panel", &ToggleTerminal, cx),
            )
            .debug_selector(|| "term-close-dock".to_owned())
            .on_click(cx.listener(|dock, _, _, cx| {
                dock.state.update(cx, |state, cx| {
                    state.terminal_open = false;
                    cx.notify();
                });
            })),
        )
}

fn render_terminal_actions(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let host_id = dock.active_host_id();
    let active_project = dock.active_project_key();
    let other_count = dock
        .registry
        .tabs_outside_host(host_id, &active_project)
        .len();
    let new_label = with_keys("New Terminal", &TerminalCommand::New, cx);
    let is_lit = dock.header_menu == Some(HeaderMenu::OtherProjects);
    let host_label = {
        let state = dock.state.read(cx);
        (!host_id.is_local() || state.device_prefs.custom_local_name)
            .then(|| state.host_display_name(&host_id))
    };

    h_flex()
        .flex_1()
        .min_w_0()
        .justify_end()
        .gap(px(4.0))
        .when_some(host_label, |row, label| {
            row.child(
                h_flex()
                    .id("term-host-label")
                    .debug_selector(|| "term-host-label".to_owned())
                    .h(px(20.0))
                    .max_w(px(140.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex_shrink_0()
                    .bg(palette.subcard)
                    .text_size(ui_px(11.0))
                    .text_color(palette.text_muted)
                    .truncate()
                    .child(label),
            )
        })
        .children(dock.render_only_name(palette, cx))
        .when(other_count > 0, |row| {
            row.child(
                h_flex()
                    .id("term-other-projects-btn")
                    .debug_selector(|| "term-other-projects-btn".to_owned())
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .text_size(ui_px(11.0))
                    .map(|chip| match is_lit {
                        true => chip
                            .bg(palette.row_selected)
                            .text_color(palette.text_primary),
                        false => chip
                            .bg(palette.subcard)
                            .text_color(palette.text_muted)
                            .hover(|chip| {
                                chip.bg(palette.row_hover)
                                    .text_color(palette.text_secondary)
                            }),
                    })
                    .on_click(cx.listener(|dock, _, window, cx| {
                        dock.toggle_header_menu(HeaderMenu::OtherProjects, window, cx);
                    }))
                    .child(format!("+{other_count} other")),
            )
        })
        .child(
            panel_icon_button("term-new-session", IconName::Plus, new_label)
                .debug_selector(|| "term-new-session".to_owned())
                .on_click(cx.listener(|dock, _, window, cx| {
                    dock.spawn_session(None, true, cx);
                    window.focus(&dock.focus_handle, cx);
                })),
        )
        .child(
            div()
                .relative()
                .child(bounds_tracker(dock.shell_menu_button.clone()))
                .child(
                    panel_icon_button("term-shells", IconName::ChevronDown, "Launch Profile…")
                        .debug_selector(|| "term-shells".to_owned())
                        .on_click(cx.listener(|dock, _, window, cx| {
                            dock.toggle_header_menu(HeaderMenu::Shells, window, cx);
                        })),
                ),
        )
        .when_some(dock.active_tab_id(), |row, tab_id| {
            row.child(
                panel_icon_button("term-kill", AssetIcon::Trash, "Kill Terminal")
                    .debug_selector(move || format!("term-tab-close-{tab_id}"))
                    .on_click(cx.listener(move |dock, event, _, cx| {
                        dock.kill_clicked_tab(tab_id, event, cx);
                    })),
            )
        })
}
