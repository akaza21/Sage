use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, MouseButton, MouseDownEvent, Role,
    ScrollHandle, Window, canvas, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::{Scrollbar, ScrollbarThumbStyle};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::CommittedChange;

use crate::back_button::BackButton;
use crate::file_icons::render_file_icon;
use crate::shell::{NavigateBack, with_keys};
use crate::state::{Comparison, EditorSideAt, EditorTab, EditorTabKind, ShownEditorSide};
use crate::theme::SagePalette;

use super::EditorView;
use super::sides::side_name;
use crate::file_actions::{FileMenu, MenuTarget};
use crate::ui::{ghost_icon_button, words};

const MIN_TABS_WIDTH: f32 = 130.0;
const SCROLLBAR_HEIGHT: f32 = 5.0;
pub(super) const STRIP_HEIGHT: f32 = 35.0;
const TAB_HEIGHT: f32 = 32.0;
const TAB_MAX_WIDTH: f32 = 240.0;
const IDLE_SIDE_OPACITY: f32 = 0.65;

#[derive(Clone, Copy)]
pub(super) struct StripPlace {
    pub is_first: bool,
    pub is_last: bool,
    pub hides_other_side: bool,
}

fn thin_scrollbar(id: impl Into<ElementId>, scroll: &ScrollHandle) -> Scrollbar {
    let thumb = |thumb: ScrollbarThumbStyle| thumb.width(px(3.0)).inset(px(1.0));
    Scrollbar::horizontal(scroll)
        .id(id)
        .viewport_from_layout()
        .styles(|styles| {
            styles
                .track(|track| track.width(px(SCROLLBAR_HEIGHT)))
                .thumb(thumb)
                .thumb_hover(thumb)
                .thumb_active(thumb)
        })
}

impl EditorView {
    pub(crate) fn scroll_active_code_lines(
        state: &crate::state::WorkbenchState,
        state_id: gpui::EntityId,
        lines_delta: i32,
        cx: &mut App,
    ) -> bool {
        super::code_tab_keys::scroll_active_code_editor(state, state_id, lines_delta, cx)
    }

    pub(super) fn render_tab_strip(
        &self,
        side: &ShownEditorSide,
        place: StripPlace,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if side.is_active {
            let state_id = self.state.entity_id();
            self.state
                .update(cx, |s, cx| s.sync_mru_for(state_id, false, cx));
            let entries = self
                .code_tabs
                .iter()
                .map(|(tab, (view, _))| (tab.clone(), view.read(cx).editor.downgrade()))
                .collect();
            super::code_tab_keys::sync_code_editors(state_id, entries, cx);
        }
        let active_index = side
            .tabs
            .iter()
            .position(|tab| Some(&tab.id) == side.active_tab_id.as_ref());
        let tabs: Vec<AnyElement> = side
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(side, index, tab, active_index, palette, cx))
            .collect();
        let back = place
            .is_first
            .then(|| self.render_back_to_chat(palette, window, cx))
            .flatten();
        let unsaved = place
            .is_last
            .then(|| self.render_unsaved_elsewhere(palette, window, cx))
            .flatten();
        let actions = side
            .is_active
            .then(|| self.render_side_actions(side, place.hides_other_side, palette, cx));

        h_flex()
            .relative()
            .h(px(STRIP_HEIGHT))
            .w_full()
            .pt(px(STRIP_HEIGHT - TAB_HEIGHT))
            .flex_shrink_0()
            .bg(palette.window)
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.0))
                    .bg(palette.hairline),
            )
            .children(back)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(MIN_TABS_WIDTH))
                    .h_full()
                    .child(self.keep_open_tab_in_view(side, active_index))
                    .child(
                        h_flex()
                            .id(("editor-tab-strip", side.at as usize))
                            .size_full()
                            .px(px(6.0))
                            .children(tabs)
                            .overflow_x_scroll()
                            .track_scroll(&self.tab_scroll[side.at as usize]),
                    )
                    .child(div().absolute().inset_0().child(thin_scrollbar(
                        ("editor-tab-scrollbar", side.at as usize),
                        &self.tab_scroll[side.at as usize],
                    ))),
            )
            .children(unsaved)
            .children(actions)
            .into_any_element()
    }

    fn keep_open_tab_in_view(
        &self,
        side: &ShownEditorSide,
        open_index: Option<usize>,
    ) -> impl IntoElement + use<> {
        let in_view = self.tab_in_view[side.at as usize].clone();
        let scroll = self.tab_scroll[side.at as usize].clone();
        let (tab_id, is_active) = (side.active_tab_id.clone(), side.is_active);
        canvas(
            move |strip, _, _| {
                let shown = (tab_id, open_index, is_active, strip.size.width);
                if *in_view.borrow() != shown {
                    if let Some(index) = open_index {
                        scroll.scroll_to_item(index);
                    }
                    in_view.replace(shown);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn shows_staged(&self, at: EditorSideAt, tab_id: &str, cx: &App) -> bool {
        self.diff_tabs
            .get(&(at, tab_id.to_owned()))
            .is_some_and(|view| view.read(cx).scope == Some(GitDiffScope::Staged))
    }

    fn render_tab(
        &self,
        side: &ShownEditorSide,
        index: usize,
        tab: &EditorTab,
        active_index: Option<usize>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let at = side.at;
        let is_active = active_index == Some(index);
        let is_hovered = self.hovered_tab.as_ref() == Some(&(at, tab.id.clone()));
        let is_unsaved = matches!(tab.kind, EditorTabKind::File { dirty: true, .. });
        let color = if is_active {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        let title_color = match &tab.kind {
            EditorTabKind::File { resource, .. }
            | EditorTabKind::Diff {
                resource,
                compared: None,
                ..
            } => self.rail.read(cx).change_color(resource, &palette),
            _ => None,
        };
        let sign = |icon: Icon| icon.size(px(13.0)).text_color(color).into_any_element();
        let icon = match &tab.kind {
            EditorTabKind::Diff {
                compared: Some(Comparison::Committed(CommittedChange::PullRequest { .. })),
                ..
            } => sign(Icon::new(AssetIcon::GitPullRequest)),
            EditorTabKind::File { resource, .. } | EditorTabKind::Diff { resource, .. } => {
                render_file_icon(&resource.relative_path, 14.0, &palette)
            }
            EditorTabKind::Review { .. } => sign(Icon::new(IconName::Bot)),
            EditorTabKind::Settings => sign(Icon::new(IconName::Settings)),
            EditorTabKind::Welcome => sign(Icon::empty().path("harnesses/sage-mark.svg")),
        };
        let title = match &tab.kind {
            EditorTabKind::Diff { resource, .. } if self.shows_staged(at, &tab.id, cx) => {
                let file = self.state.read(cx);
                format!("{} (Index)", file.disambiguated_tab_title(resource, false))
            }
            _ => tab.title.clone(),
        };
        let after_inactive = index > 0 && !is_active && active_index != Some(index - 1);
        let [hovered, selected, closed, for_menu] = [(); 4].map(|()| tab.id.clone());
        let element_id = |part: &str| format!("editor-{part}-{}-{}", side_name(at), tab.id);

        h_flex()
            .id(element_id("tab"))
            .debug_selector(move || format!("editor-tab-{}-{index}", side_name(at)))
            .role(Role::Tab)
            .aria_label(title.clone())
            .aria_selected(is_active)
            .relative()
            .h(px(TAB_HEIGHT))
            .max_w(px(TAB_MAX_WIDTH))
            .flex_shrink_0()
            .pl(px(10.0))
            .pr(px(4.0))
            .gap(px(6.0))
            .rounded_t(px(7.0))
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(if is_active {
                palette.hairline_strong
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .map(|this| {
                if is_active {
                    this.bg(palette.card)
                } else {
                    this.hover(move |style| style.bg(palette.row_hover))
                }
            })
            .when(is_active && !side.is_active, |this| {
                this.opacity(IDLE_SIDE_OPACITY)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let tab_id = for_menu.clone();
                    view.file_menu = Some(FileMenu {
                        target: MenuTarget::Tab { at, tab_id },
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                let tab = (at, hovered.clone());
                if *entered {
                    this.hovered_tab = Some(tab);
                } else {
                    this.hovered_tab.take_if(|shown| *shown == tab);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.select_tab(at, selected.clone(), cx);
                    this.state
                        .update(cx, |s, cx| s.sync_mru_for(cx.entity_id(), true, cx));
                }),
            )
            .map(|element| self.draggable_tab(element, at, index, tab, palette, cx))
            .when(after_inactive, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(-1.0))
                        .top(px((TAB_HEIGHT - 16.0) / 2.0))
                        .w(px(1.0))
                        .h(px(16.0))
                        .bg(palette.hairline),
                )
            })
            .child(icon)
            .child(
                words(13.0, title_color.unwrap_or(color), title)
                    .min_w_0()
                    .truncate(),
            )
            .child(
                h_flex()
                    .size(px(20.0))
                    .flex_shrink_0()
                    .justify_center()
                    .when(is_unsaved && !is_hovered, |slot| {
                        slot.child(div().size(px(8.0)).rounded_full().bg(palette.warning))
                    })
                    .when(is_hovered || is_active && !is_unsaved, |slot| {
                        slot.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                ghost_icon_button(
                                    element_id("close"),
                                    IconName::Close,
                                    "Close tab",
                                )
                                .with_size(px(20.0))
                                .rounded(px(4.0))
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.request_close_tabs(at, vec![closed.clone()], cx);
                                    },
                                )),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_back_to_chat(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let title = self
            .state
            .read(cx)
            .editor_origin
            .as_ref()?
            .chat_title
            .clone();
        let tip = with_keys(&format!("Back to {title}"), &NavigateBack, cx);
        let state = self.state.clone();
        let max_width = match f32::from(window.viewport_size().width) {
            width if width < 860.0 => 34.0,
            width if width < 1240.0 => 120.0,
            _ => 180.0,
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .h_full()
                .px(px(6.0))
                .border_r_1()
                .border_color(palette.hairline)
                .child(
                    BackButton::new("editor-back-to-chat", title, palette)
                        .arrow()
                        .max_w_px(max_width)
                        .tooltip(tip)
                        .on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| s.return_to_origin_chat_from_editor(cx));
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_unsaved_elsewhere(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let unsaved = self.state.read(cx).unsaved_files_in_other_folders();
        let text = unsaved.text(window.viewport_size().width < px(860.0))?;
        let state = self.state.clone();
        Some(
            h_flex()
                .flex_shrink_0()
                .px(px(8.0))
                .child(
                    Button::new("editor-unsaved-elsewhere")
                        .debug_selector(|| "editor-unsaved-elsewhere".into())
                        .ghost()
                        .xsmall()
                        .max_w(px(220.0))
                        .text_color(palette.warning)
                        .label(text)
                        .tooltip(format!(
                            "Go to the unsaved files in {}",
                            unsaved.folders.join(", ")
                        ))
                        .on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| s.show_unsaved_file_in_other_folder(cx));
                        }),
                )
                .into_any_element(),
        )
    }
}
