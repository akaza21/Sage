//! Code-editing options: the Settings tab of Editor, and the Editor page of Sage's own settings.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Pixels, Point, Role, ScrollHandle, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::{EditorSettings, EditorValue, default_editor_settings};

use super::editor_choices::{GROUPS, OPTIONS};
use super::editor_option_row::{EditorOption, option_box};
use crate::popover::{BoundsCell, bounds_tracker};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ContextMenu, ContextMenuItem, ghost_icon_button, text_button};

const MODIFIED: &str = "@modified";
const NARROW_PX: f32 = 640.0;
const EXCLUDE: &str = "files.exclude";

#[derive(Clone, Copy)]
pub(super) enum OpenMenu {
    Filter,
    Choices(&'static EditorOption),
    More(&'static EditorOption),
}

struct TabParts {
    search: Entity<InputState>,
    scroll: ScrollHandle,
    group: usize,
    _search_sub: Subscription,
}

pub struct EditorOptions {
    pub(super) state: Entity<WorkbenchState>,
    defaults: EditorSettings,
    patterns: Entity<InputState>,
    menu: Option<(OpenMenu, Point<Pixels>)>,
    bounds: BoundsCell,
    tab: Option<TabParts>,
    shown_revision: u64,
    _subs: [Subscription; 2],
}

impl EditorOptions {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let excluded = excluded_text(&state.read(cx).editor_settings);
        let patterns = cx.new(|cx| InputState::new(window, cx).default_value(excluded));
        let state_sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let revision = state.read(cx).editor_settings_revision;
            if std::mem::replace(&mut this.shown_revision, revision) != revision {
                let excluded = excluded_text(&state.read(cx).editor_settings);
                this.patterns
                    .update(cx, |patterns, cx| patterns.set_value(excluded, window, cx));
                cx.notify();
            }
        });
        let patterns_sub = cx.subscribe(&patterns, |this, patterns, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let text = patterns.read(cx).value();
                let globs = text
                    .split(',')
                    .map(str::trim)
                    .filter(|glob| !glob.is_empty());
                let globs: Vec<String> = globs.map(str::to_owned).collect();
                let saved = &this.state.read(cx).editor_settings;
                if saved.get(EXCLUDE) != Some(&EditorValue::Globs(globs.clone())) {
                    this.save(EXCLUDE, globs.into(), cx);
                }
            }
        });
        Self {
            defaults: default_editor_settings(),
            patterns,
            menu: None,
            bounds: BoundsCell::default(),
            tab: None,
            shown_revision: state.read(cx).editor_settings_revision,
            state,
            _subs: [state_sub, patterns_sub],
        }
    }

    pub fn in_tab(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        search.update(cx, |search, cx| search.focus(window, cx));
        let search_sub = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(tab) = &this.tab {
                    tab.scroll.set_offset(Point::default());
                }
                cx.notify();
            }
        });
        Self {
            tab: Some(TabParts {
                search,
                scroll: ScrollHandle::new(),
                group: 0,
                _search_sub: search_sub,
            }),
            ..Self::new(state, window, cx)
        }
    }

    pub(super) fn save(&mut self, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.save_editor_setting(key, value, cx));
    }

    pub(super) fn open_menu(&mut self, menu: OpenMenu, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((menu, at));
        cx.notify();
    }

    fn search_for(&mut self, text: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = &self.tab {
            tab.search.update(cx, |search, cx| {
                search.set_value(text, window, cx);
                search.focus(window, cx);
            });
            tab.scroll.set_offset(Point::default());
        }
        cx.notify();
    }

    fn found(&self, cx: &App) -> [Vec<&'static EditorOption>; GROUPS.len()] {
        let search = self.tab.as_ref().map(|tab| tab.search.read(cx).value());
        let search = search.unwrap_or_default().to_lowercase();
        let only_modified = search.contains(MODIFIED);
        let words = search.replace(MODIFIED, "");
        let settings = &self.state.read(cx).editor_settings;
        std::array::from_fn(|group| {
            OPTIONS[group]
                .iter()
                .filter(|option| option.matches(GROUPS[group], &words))
                .filter(|option| !only_modified || option.is_modified(settings, &self.defaults))
                .collect()
        })
    }

    fn render_group(
        &self,
        group: usize,
        options: &[&'static EditorOption],
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = self.state.read(cx).editor_settings.clone();
        let rows = options.iter().filter_map(|option| {
            let value = settings.get(option.key)?;
            let is_modified = option.is_modified(&settings, &self.defaults);
            let name = GROUPS[group];
            Some(option.render(name, value, is_modified, &self.patterns, palette, cx))
        });
        v_flex()
            .w_full()
            .flex_shrink_0()
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .pb(px(6.0))
                    .text_size(px(22.0))
                    .line_height(px(30.0))
                    .font_semibold()
                    .child(GROUPS[group]),
            )
            .children(rows)
            .into_any_element()
    }

    fn render_menu(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, at) = self.menu?;
        let options = cx.entity();
        let settings = &self.state.read(cx).editor_settings;
        let json =
            |value: Option<&EditorValue>| value.and_then(|value| serde_json::to_value(value).ok());
        let value = |option: &EditorOption| json(settings.get(option.key)).unwrap_or_default();
        let (id, groups) = match menu {
            OpenMenu::Choices(option) => (
                "editor-option-choices",
                option.choice_menu(&options, &value(option)),
            ),
            OpenMenu::More(option) => (
                "editor-option-more",
                option.more_menu(
                    &options,
                    &value(option),
                    json(self.defaults.get(option.key)),
                ),
            ),
            OpenMenu::Filter => {
                let item = |label, text| {
                    let options = options.clone();
                    ContextMenuItem::new(label, label, move |window, cx| {
                        options.update(cx, |options, cx| options.search_for(text, window, cx));
                    })
                };
                (
                    "editor-options-filter",
                    vec![
                        vec![item("Modified", MODIFIED)],
                        GROUPS.iter().map(|group| item(group, group)).collect(),
                    ],
                )
            }
        };
        let closes = cx.weak_entity();
        let menu = ContextMenu {
            id,
            width: 200.0,
            groups,
            at,
            host_bounds: &self.bounds,
        };
        Some(menu.render(
            palette,
            window,
            move |cx| {
                let _ = closes.update(cx, |options, cx| {
                    options.menu = None;
                    cx.notify();
                });
            },
            cx,
        ))
    }

    fn render_head(
        &self,
        tab: &TabParts,
        count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_searching = !tab.search.read(cx).value().is_empty();
        let state = self.state.clone();
        let count = match count {
            1 => "1 Setting Found".to_owned(),
            count => format!("{count} Settings Found"),
        };
        v_flex()
            .flex_shrink_0()
            .child(
                option_box(palette)
                    .mt(px(12.0))
                    .pr(px(4.0))
                    .gap(px(2.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&tab.search)
                                .small()
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .when(is_searching, |search| {
                        search.child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(count),
                        )
                    })
                    .child(
                        ghost_icon_button(
                            "editor-options-clear",
                            AssetIcon::Eraser,
                            "Clear Settings Search Input",
                        )
                        .disabled(!is_searching)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_for("", window, cx);
                        })),
                    )
                    .child(
                        ghost_icon_button(
                            "editor-options-filter-button",
                            AssetIcon::ListFilter,
                            "Filter Settings",
                        )
                        .on_click(cx.listener(
                            |this, event: &ClickEvent, _, cx| {
                                this.open_menu(OpenMenu::Filter, event.position(), cx);
                            },
                        )),
                    ),
            )
            .child(
                h_flex()
                    .h(px(36.0))
                    .mt(px(6.0))
                    .justify_end()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        text_button("editor-sage-settings", "Sage Settings", &palette)
                            .debug_selector(|| "editor-sage-settings".to_owned())
                            .gap(px(4.0))
                            .text_color(palette.accent_text)
                            .child(Icon::new(AssetIcon::ArrowUpRight).size(px(12.0)))
                            .on_click(move |_, _, cx| {
                                state.update(cx, |state, cx| {
                                    state.open_settings_section(SettingsSection::Appearance, cx);
                                });
                            }),
                    ),
            )
    }

    fn render_group_list(
        &self,
        current: usize,
        counts: [usize; GROUPS.len()],
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = counts.into_iter().enumerate().map(|(group, count)| {
            let is_current = group == current;
            h_flex()
                .id(("editor-options-group", group))
                .debug_selector(move || format!("editor-options-group-{group}"))
                .role(Role::Button)
                .aria_label(GROUPS[group])
                .tab_index(0)
                .h(px(24.0))
                .px(px(8.0))
                .justify_between()
                .rounded(px(4.0))
                .text_size(px(13.0))
                .cursor_pointer()
                .hover(move |row| row.bg(palette.row_hover))
                .focus_visible(move |row| row.bg(palette.row_selected))
                .when(is_current, |row| row.font_semibold())
                .when(count == 0, |row| row.text_color(palette.text_disabled))
                .child(GROUPS[group])
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .children((count > 0).then(|| SharedString::from(count.to_string()))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = &mut this.tab {
                        tab.group = group;
                        let above = counts[..group].iter().filter(|count| **count > 0);
                        tab.scroll.scroll_to_top_of_item(above.count());
                        cx.notify();
                    }
                }))
        });
        v_flex()
            .w(px(200.0))
            .flex_shrink_0()
            .pt(px(12.0))
            .children(rows)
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
            return host.children(groups).children(menu);
        };
        let is_narrow = self
            .bounds
            .get()
            .is_some_and(|bounds| bounds.size.width < px(NARROW_PX));
        let list = (!is_narrow).then(|| self.render_group_list(tab.group, counts, palette, cx));
        host.h_full()
            .px(px(24.0))
            .child(self.render_head(tab, count, palette, cx))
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
                            .child(
                                v_flex()
                                    .id("editor-options-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&tab.scroll)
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
                            )
                            .child(Scrollbar::vertical(&tab.scroll)),
                    ),
            )
            .children(menu)
    }
}
