//! Unified Editor options page inside Surface Settings -> Editor (and compatibility tab host):
//! User / `<ProjectName> (Workspace)` scope switch, option search, Modified filter pill,
//! and live code preview beside typography & spacing controls.

use gpui::{
    App, Context, Entity, FocusHandle, Point, ScrollHandle, Subscription, Window, div, prelude::*,
    px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::Scrollbar;
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::{EditorSettings, EditorValue, default_editor_settings};

use super::editor_choices::{EditorOption, GROUPS, OPTIONS};
use super::ui::{linear_card, section_header};
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor, bounds_tracker};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::follow_keyboard;

pub(super) const MODIFIED: &str = "@modified";
const NARROW_PX: f32 = 640.0;
const EXCLUDE: &str = "files.exclude";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layer {
    User,
    Workspace,
}

#[derive(Clone, Copy)]
pub(super) enum OpenMenu {
    Filter,
    Choices(&'static EditorOption),
    More(&'static EditorOption),
}

pub(super) struct TabParts {
    pub(super) scroll: ScrollHandle,
    pub(super) group: usize,
    focus: FocusHandle,
    is_active: bool,
}

pub struct EditorOptions {
    pub(super) state: Entity<WorkbenchState>,
    defaults: EditorSettings,
    pub(super) search: Entity<InputState>,
    pub(super) patterns: Entity<InputState>,
    pub(super) layer: Layer,
    pub(super) only_modified: bool,
    pub(super) menu: Option<(OpenMenu, PopoverAnchor)>,
    bounds: BoundsCell,
    pub(super) tab: Option<TabParts>,
    shown_revision: u64,
    shown_excluded: String,
    _subs: [Subscription; 3],
}

impl EditorOptions {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let excluded = excluded_text(&state.read(cx).editor_setting_layers.user);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter editor options…"));
        let patterns = cx.new(|cx| InputState::new(window, cx).default_value(&excluded));
        let state_sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let revision = state.read(cx).editor_settings_revision;
            if std::mem::replace(&mut this.shown_revision, revision) != revision {
                if excluded_text(this.shown_settings(cx)) != this.shown_excluded {
                    this.show_excluded(window, cx);
                }
                cx.notify();
            }
            let state = state.read(cx);
            let is_active = state.window_mode == WorkbenchWindowMode::Editor
                && state.active_editor_tab_id.as_deref() == Some("settings");
            if let Some(tab) = &mut this.tab
                && std::mem::replace(&mut tab.is_active, is_active) != is_active
                && is_active
                && !tab.focus.contains_focused(window, cx)
            {
                this.focus_search(window, cx);
            }
        });
        let patterns_sub = cx.subscribe(&patterns, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.save_excluded(cx);
            }
        });
        let search_sub = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(tab) = &this.tab {
                    tab.scroll.set_offset(Point::default());
                }
                cx.notify();
            }
        });
        Self {
            defaults: default_editor_settings(),
            search,
            patterns,
            layer: Layer::User,
            only_modified: false,
            menu: None,
            bounds: BoundsCell::default(),
            tab: None,
            shown_excluded: excluded,
            shown_revision: state.read(cx).editor_settings_revision,
            state,
            _subs: [state_sub, patterns_sub, search_sub],
        }
    }

    /// Thin compatibility constructor while `workbench_slots.rs` still references `EditorOptions::in_tab`.
    pub fn in_tab(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(state, window, cx);
        this.search
            .update(cx, |search, cx| search.focus(window, cx));
        this.tab = Some(TabParts {
            scroll: ScrollHandle::new(),
            group: 0,
            focus: cx.focus_handle(),
            is_active: true,
        });
        this
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.focus(window, cx);
            search.select_all(window, cx);
        });
    }

    pub fn active_project_name(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        state.active_repo_project()?;
        state
            .active_project
            .as_ref()
            .map(|p| p.name.clone())
            .filter(|name| !name.trim().is_empty())
    }

    pub fn workspace_scope_label(&self, cx: &App) -> String {
        match self.active_project_name(cx) {
            Some(name) => format!("{name} (Workspace)"),
            None => "Workspace (no project)".to_owned(),
        }
    }

    pub fn is_workspace_scope(&self, cx: &App) -> bool {
        self.layer(cx) == Layer::Workspace
    }

    pub fn only_modified(&self, cx: &App) -> bool {
        self.only_modified
            || self
                .search
                .read(cx)
                .value()
                .to_lowercase()
                .contains(MODIFIED)
    }

    pub fn visible_option_keys(&self, cx: &App) -> Vec<&'static str> {
        self.found(cx)
            .into_iter()
            .flatten()
            .map(|opt| opt.key)
            .collect()
    }

    pub fn set_search_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.search
            .update(cx, |search, cx| search.set_value(text, window, cx));
        cx.notify();
    }

    pub fn toggle_modified_filter(&mut self, cx: &mut Context<Self>) {
        self.only_modified = !self.only_modified;
        cx.notify();
    }

    pub(super) fn layer(&self, cx: &App) -> Layer {
        if self.state.read(cx).active_repo_project().is_some() {
            self.layer
        } else {
            Layer::User
        }
    }

    pub(super) fn show_layer(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if layer == Layer::Workspace && self.state.read(cx).active_repo_project().is_none() {
            return;
        }
        self.save_excluded(cx);
        self.layer = layer;
        self.show_excluded(window, cx);
        cx.notify();
    }

    pub(super) fn shown_settings<'a>(&self, cx: &'a App) -> &'a EditorSettings {
        let state = self.state.read(cx);
        match self.layer(cx) {
            Layer::User => &state.editor_setting_layers.user,
            Layer::Workspace => &state.editor_settings,
        }
    }

    pub(super) fn is_modified(&self, option: &EditorOption, cx: &App) -> bool {
        let layers = &self.state.read(cx).editor_setting_layers;
        match self.layer(cx) {
            Layer::User => layers.user.get(option.key) != self.defaults.get(option.key),
            Layer::Workspace => layers.project.contains_key(option.key),
        }
    }

    pub(super) fn modified_count(&self, cx: &App) -> usize {
        OPTIONS
            .iter()
            .flat_map(|group| group.iter())
            .filter(|option| self.is_modified(option, cx))
            .count()
    }

    pub(super) fn save(&mut self, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let layer = self.layer(cx);
        self.state.update(cx, |state, cx| match layer {
            Layer::User => state.save_user_editor_setting(key, value, cx),
            Layer::Workspace => state.save_project_editor_setting(key, Some(&value), cx),
        });
    }

    pub(super) fn reset(&mut self, key: &str, cx: &mut Context<Self>) {
        match self.layer(cx) {
            Layer::User => {
                let default = serde_json::to_value(self.defaults.get(key));
                self.save(key, default.unwrap_or_default(), cx);
            }
            Layer::Workspace => self.state.update(cx, |state, cx| {
                state.save_project_editor_setting(key, None, cx);
            }),
        }
    }

    fn show_excluded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown_excluded = excluded_text(self.shown_settings(cx));
        let excluded = self.shown_excluded.clone();
        self.patterns
            .update(cx, |patterns, cx| patterns.set_value(excluded, window, cx));
    }

    fn save_excluded(&mut self, cx: &mut Context<Self>) {
        let text = self.patterns.read(cx).value();
        let globs: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|glob| !glob.is_empty())
            .map(str::to_owned)
            .collect();
        if self.shown_settings(cx).get(EXCLUDE) != Some(&EditorValue::Globs(globs.clone())) {
            self.save(EXCLUDE, globs.into(), cx);
        }
    }

    pub(super) fn open_menu(&mut self, menu: OpenMenu, at: PopoverAnchor, cx: &mut Context<Self>) {
        self.menu = Some((menu, at));
        cx.notify();
    }

    pub(super) fn search_for(
        &mut self,
        text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.update(cx, |search, cx| {
            search.set_value(text, window, cx);
            search.focus(window, cx);
        });
        if let Some(tab) = &self.tab {
            tab.scroll.set_offset(Point::default());
        }
        cx.notify();
    }

    fn found(&self, cx: &App) -> [Vec<&'static EditorOption>; GROUPS.len()] {
        let search = self.search.read(cx).value().to_lowercase();
        let only_modified = self.only_modified || search.contains(MODIFIED);
        let words = search.replace(MODIFIED, "").replace(':', " ");
        std::array::from_fn(|group| {
            OPTIONS[group]
                .iter()
                .filter(|option| option.matches(GROUPS[group], &words))
                .filter(|option| !only_modified || self.is_modified(option, cx))
                .collect()
        })
    }
}

fn excluded_text(settings: &EditorSettings) -> String {
    match settings.get(EXCLUDE) {
        Some(EditorValue::Globs(globs)) => globs.join(", "),
        _ => String::new(),
    }
}

impl Render for EditorOptions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let found = self.found(cx);
        let counts = std::array::from_fn(|group| found[group].len());
        let count: usize = counts.iter().sum();
        let mut groups = Vec::new();
        for (group, options) in found.iter().enumerate() {
            if !options.is_empty() {
                groups.push(self.render_group(group, options, palette, cx));
            }
        }
        let menu = self.render_menu(palette, window, cx);
        let host = v_flex()
            .relative()
            .w_full()
            .text_color(palette.text_primary)
            .child(bounds_tracker(self.bounds.clone()));
        let Some(tab) = &self.tab else {
            return host
                .gap(px(20.0))
                .child(section_header(
                    "Editor",
                    "Code typography, formatting, workspace overrides, and behavior.",
                    palette,
                ))
                .child(self.render_surface_controls(count, palette, cx))
                .children(groups)
                .when(count == 0, |list| {
                    list.child(
                        linear_card(palette).child(
                            div()
                                .p(px(16.0))
                                .text_size(ui_px(12.5))
                                .text_color(palette.text_muted)
                                .child("No editor options match your filter."),
                        ),
                    )
                })
                .children(menu);
        };
        let is_narrow = self
            .bounds
            .get()
            .is_some_and(|bounds| bounds.size.width < px(NARROW_PX));
        let list = (!is_narrow).then(|| self.render_group_list(tab.group, counts, palette, cx));
        host.track_focus(&tab.focus)
            .h_full()
            .px(px(24.0))
            .child(self.render_head(count, palette, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(12.0))
                    .children(list)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(follow_keyboard(
                                v_flex()
                                    .size_full()
                                    .gap(px(16.0))
                                    .pt(px(12.0))
                                    .pb(px(300.0))
                                    .children(groups)
                                    .when(count == 0, |list| {
                                        list.child(
                                            div()
                                                .p(px(14.0))
                                                .text_color(palette.text_muted)
                                                .child("No Settings Found"),
                                        )
                                    }),
                                "editor-options-scroll",
                                &tab.scroll,
                            ))
                            .child(Scrollbar::vertical(&tab.scroll)),
                    ),
            )
            .children(menu)
    }
}

pub(super) fn option_box(palette: SagePalette) -> gpui::Div {
    h_flex()
        .mt(px(8.0))
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(ui_px(12.5))
}
