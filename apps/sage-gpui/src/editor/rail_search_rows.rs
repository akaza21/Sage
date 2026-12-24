use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, HighlightStyle, Hsla, KeyDownEvent,
    SharedString, Stateful, StrikethroughStyle, StyledText, div, prelude::*, px, transparent_black,
};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::file_icons::render_file_icon;
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ghost_icon_button};

use super::rail::{EditorRail, EditorRailEvent, active_tab_resource};
use super::rail_git_rows::INDENT_PER_FOLDER;
use super::rail_search::SearchState;
use super::rail_search_model::SearchJumpTarget;
use super::rail_search_results::{FoundMatch, ResultScope, SearchFileGroup, SearchRow, position};

const MIN_TEXT_BEFORE_MATCH: usize = 8;
const MAX_TEXT_BEFORE_MATCH: usize = 26;

type Cx<'a> = Context<'a, EditorRail>;

struct ParentRow<'a> {
    scope: ResultScope,
    key: &'a str,
    path: &'a str,
    name: &'a str,
    dir_path: &'a str,
    match_count: usize,
    replace_label: &'static str,
}

impl SearchState {
    pub(super) fn render_row(
        &self,
        row: SearchRow,
        depth: usize,
        before_match: usize,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let indent = depth as f32 * INDENT_PER_FOLDER;
        let row = match row {
            SearchRow::Folder(folder) => {
                let folder = self.results.folders.get(folder)?;
                let parent = ParentRow {
                    scope: ResultScope::Folder(folder.key.clone()),
                    key: &folder.key,
                    path: &folder.path,
                    name: &folder.name,
                    dir_path: "",
                    match_count: folder.match_count,
                    replace_label: "Replace all in this folder",
                };
                self.render_parent_row(parent, palette, cx)
                    .pl(px(6.0 + indent))
            }
            SearchRow::File(file) => {
                let group = self.results.groups.get(file)?;
                let parent = ParentRow {
                    scope: ResultScope::File(group.key.clone()),
                    key: &group.key,
                    path: &group.resource.relative_path,
                    name: &group.file_name,
                    dir_path: if self.results.as_tree {
                        ""
                    } else {
                        &group.dir_path
                    },
                    match_count: group.matches.len(),
                    replace_label: "Replace all in this file",
                };
                self.render_parent_row(parent, palette, cx)
                    .pl(px(6.0 + indent))
            }
            SearchRow::Match(file, found) => {
                let group = self.results.groups.get(file)?;
                let found = group.matches.get(found)?;
                self.render_match_row(group, found, before_match, palette, cx)
                    .pl(px(38.0 + indent))
            }
        };
        Some(row.into_any_element())
    }

    fn render_parent_row(
        &self,
        parent: ParentRow,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let collapsed = self.results.is_collapsed(parent.key);
        let chevron = if collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let icon = if matches!(parent.scope, ResultScope::Folder(_)) {
            let folder = if collapsed {
                IconName::Folder
            } else {
                IconName::FolderOpen
            };
            Icon::new(folder)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(palette.text_secondary)
                .into_any_element()
        } else {
            render_file_icon(parent.path, 14.0, &palette).into_any_element()
        };
        let (key, selected) = (parent.key.to_owned(), parent.scope.clone());
        let name = div()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .child(parent.name.to_owned());
        self.row_shell(&parent.scope, palette, cx)
            .labeled(parent.path.to_owned())
            .aria_expanded(!collapsed)
            .on_click(cx.listener(move |rail, _, _, cx| {
                rail.search.selected = Some(selected.clone());
                rail.search.results.toggle_collapsed(key.clone());
                cx.notify();
            }))
            .child(
                Icon::new(chevron)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(palette.text_secondary),
            )
            .child(icon)
            .map(|row| {
                if parent.dir_path.is_empty() {
                    return row.child(name.flex_1().min_w_0());
                }
                let dir_path = div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(parent.dir_path.to_owned());
                row.child(name.flex_shrink_0().max_w(px(180.0)))
                    .child(dir_path)
            })
            .children(self.row_actions(&parent.scope, parent.replace_label, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .min_w(px(18.0))
                    .h(px(18.0))
                    .px(px(5.0))
                    .rounded(px(9.0))
                    .bg(palette.row_selected)
                    .text_center()
                    .text_size(px(10.0))
                    .line_height(px(18.0))
                    .child(parent.match_count.to_string()),
            )
    }

    fn render_match_row(
        &self,
        group: &SearchFileGroup,
        found: &FoundMatch,
        before_match: usize,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let hit = &found.hit;
        let scope = ResultScope::Match(group.key.clone(), position(hit));
        let selected = scope.clone();
        let resource = hit.resource.clone();
        let target = SearchJumpTarget {
            line: hit.line_number as usize,
            found: self
                .active_query
                .clone()
                .map(|query| (query, hit.column_number)),
            ..Default::default()
        };
        self.row_shell(&scope, palette, cx)
            .labeled(format!("Line {}: {}", hit.line_number, hit.preview.trim()))
            .text_color(palette.text_secondary)
            .on_click(cx.listener(move |rail, event: &ClickEvent, window, cx| {
                rail.search.selected = Some(selected.clone());
                window.focus(&rail.search.selected_focus, cx);
                let goes_into_file = event.is_keyboard() || event.click_count() > 1;
                let opened = rail.state.update(cx, |state, cx| {
                    state.open_file_tab(resource.clone(), cx);
                    active_tab_resource(state).as_ref() == Some(&resource)
                });
                if opened {
                    cx.emit(EditorRailEvent::JumpToMatch(SearchJumpTarget {
                        leaves_keyboard: !goes_into_file,
                        ..target.clone()
                    }));
                }
                cx.notify();
            }))
            .child(div().flex_1().min_w_0().truncate().child(match_text(
                found,
                before_match,
                palette,
            )))
            .children(self.row_actions(&scope, "Replace", cx))
    }

    fn row_shell(&self, scope: &ResultScope, palette: SagePalette, cx: &mut Cx) -> Stateful<Div> {
        let name = scope.name();
        let (dismissed, hovered) = (scope.clone(), scope.clone());
        h_flex()
            .id(name.clone())
            .debug_selector({
                let name = name.clone();
                move || name
            })
            .tab_index(0)
            .w_full()
            .h(px(22.0))
            .pr(px(6.0))
            .gap(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(transparent_black())
            .text_size(px(13.0))
            .cursor_pointer()
            .when(self.selected.as_ref() == Some(scope), |row| {
                row.bg(palette.row_selected)
                    .track_focus(&self.selected_focus)
            })
            .hover(move |row| row.bg(palette.row_hover))
            .on_hover(cx.listener(move |rail, is_over: &bool, _, cx| {
                let over = &mut rail.search.hovered;
                if *is_over {
                    *over = Some(hovered.clone());
                } else {
                    over.take_if(|row| *row == hovered);
                }
                cx.notify();
            }))
            .focus_visible(move |row| row.border_color(palette.accent))
            .on_key_down(cx.listener(move |rail, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "delete" | "backspace") {
                    cx.stop_propagation();
                    rail.dismiss_results(&dismissed, cx);
                    if rail.search.selected.is_some() {
                        window.focus(&rail.search.selected_focus, cx);
                    } else {
                        rail.search.focus_input(window, cx);
                    }
                }
            }))
    }

    fn row_actions(
        &self,
        scope: &ResultScope,
        replace_label: &'static str,
        cx: &mut Cx,
    ) -> Option<Div> {
        let shown = [&self.selected, &self.hovered].contains(&&Some(scope.clone()));
        if !shown {
            return None;
        }
        let name = scope.name();
        let (replaced, dismissed) = (scope.clone(), scope.clone());
        let actions = h_flex()
            .flex_shrink_0()
            .gap(px(2.0))
            .when(self.replace.open, |actions| {
                actions.child(
                    row_button("replace", &name, AssetIcon::Replace, replace_label)
                        .disabled(!self.can_replace())
                        .on_click(cx.listener(move |rail, _, window, cx| {
                            cx.stop_propagation();
                            rail.ask_to_replace(replaced.clone(), window, cx);
                        })),
                )
            })
            .child(
                row_button("dismiss", &name, AssetIcon::X, "Dismiss (Delete)").on_click(
                    cx.listener(move |rail, _, _, cx| {
                        cx.stop_propagation();
                        rail.dismiss_results(&dismissed, cx);
                    }),
                ),
            );
        Some(actions)
    }
}

impl EditorRail {
    fn dismiss_results(&mut self, scope: &ResultScope, cx: &mut Cx<'_>) {
        self.search.selected = self.search.results.dismiss(scope);
        cx.notify();
    }
}

fn row_button(action: &str, row: &str, icon: AssetIcon, label: &'static str) -> Button {
    let id = format!("{action}-{row}");
    ghost_icon_button(SharedString::from(id.clone()), icon, label)
        .debug_selector(move || id)
        .with_size(px(18.0))
}

fn match_text(found: &FoundMatch, before_match: usize, palette: SagePalette) -> StyledText {
    let before_match = before_match.clamp(MIN_TEXT_BEFORE_MATCH, MAX_TEXT_BEFORE_MATCH);
    let (preview, marked) = (&found.hit.preview, &found.hit.preview_match);
    let before = preview[..marked.start].trim_start();
    let cut = before.char_indices().rev().nth(before_match);
    let mut text = match cut {
        Some((at, dropped)) => format!("…{}", &before[at + dropped.len_utf8()..]),
        None => before.to_owned(),
    };
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut push_marked = |part: &str, style: HighlightStyle| {
        let start = text.len();
        text.push_str(part);
        highlights.push((start..text.len(), style));
    };
    let marked_with = |color: Hsla| HighlightStyle {
        color: Some(palette.text_primary),
        background_color: Some(color.opacity(0.3)),
        ..Default::default()
    };
    let old = &preview[marked.clone()];
    match &found.new_text {
        Some(new) => {
            push_marked(
                old,
                HighlightStyle {
                    strikethrough: Some(StrikethroughStyle {
                        thickness: px(1.0),
                        color: None,
                    }),
                    ..marked_with(palette.diff_delete)
                },
            );
            push_marked(new, marked_with(palette.diff_add));
        }
        None => push_marked(old, marked_with(palette.warning)),
    }
    text.push_str(preview[marked.end..].trim_end());
    StyledText::new(text).with_highlights(highlights)
}
