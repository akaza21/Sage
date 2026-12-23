use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, MouseButton, MouseDownEvent, Role,
    ScrollHandle, Window, canvas, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::{Scrollbar, ScrollbarThumbStyle};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;

use crate::back_button::BackButton;
use crate::file_actions::{FileContextMenuTarget, render_file_context_menu};
use crate::file_icons::render_file_icon;
use crate::state::{EditorTab, EditorTabKind, ShownEditorSide, WorkbenchState};
use crate::theme::SagePalette;

use super::EditorView;
use super::sides::side_name;
use crate::ui::ghost_icon_button;

const EDITOR_TAB_CTX_MENU_ID: &str = "editor-file-tab-ctx";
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

/// Opens a File or Diff tab bound permanently to `project_id` (even if `active_project` changed).
pub(super) fn open_tab_for_project(
    state: &Entity<WorkbenchState>,
    project_id: String,
    resource: ResourceRef,
    is_diff: bool,
    cx: &mut App,
) {
    state.update(cx, |st, cx| {
        if is_diff {
            st.open_diff_tab_for_project(project_id, resource, cx);
        } else {
            st.open_file_tab_for_project(project_id, resource, cx);
        }
    });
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
    pub(super) fn render_tab_strip(
        &self,
        side: &ShownEditorSide,
        place: StripPlace,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let icon = match &tab.kind {
            EditorTabKind::File { resource, .. } | EditorTabKind::Diff { resource, .. } => {
                render_file_icon(&resource.relative_path, 13.0, &palette)
            }
            EditorTabKind::Review { .. } => Icon::new(IconName::Bot)
                .size(px(13.0))
                .text_color(color)
                .into_any_element(),
            EditorTabKind::Settings => Icon::new(IconName::Settings)
                .size(px(13.0))
                .text_color(color)
                .into_any_element(),
        };
        let after_inactive = index > 0 && !is_active && active_index != Some(index - 1);
        let file = match &tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } => Some((project_id.clone(), resource.clone())),
            _ => None,
        };
        let [hovered, selected, closed] = [(); 3].map(|()| tab.id.clone());
        let element_id = |part: &str| format!("editor-{part}-{}-{}", side_name(at), tab.id);

        h_flex()
            .id(element_id("tab"))
            .debug_selector(move || format!("editor-tab-{}-{index}", side_name(at)))
            .role(Role::Tab)
            .aria_label(tab.title.clone())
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
            .when_some(file, |this, (project_id, resource)| {
                this.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        view.file_menu = Some(FileContextMenuTarget {
                            project_id: project_id.clone(),
                            resource: resource.clone(),
                            is_dir: false,
                            in_tree: false,
                            position: ev.position,
                        });
                        cx.notify();
                    }),
                )
            })
            .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                let tab = (at, hovered.clone());
                if *entered {
                    this.hovered_tab = Some(tab);
                } else {
                    this.hovered_tab.take_if(|shown| *shown == tab);
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_tab(at, selected.clone(), cx);
            }))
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
                div()
                    .min_w_0()
                    .text_size(px(13.0))
                    .text_color(color)
                    .truncate()
                    .child(tab.title.clone()),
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
                        slot.child(
                            ghost_icon_button(element_id("close"), IconName::Close, "Close tab")
                                .size(px(20.0))
                                .rounded(px(4.0))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.request_close_tab(at, closed.clone(), cx);
                                })),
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
        let tip =
            crate::platform::back_to_chat_tooltip(&title, crate::platform::TargetPlatform::CURRENT);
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
                .pl(px(6.0))
                .child(
                    BackButton::new("editor-back-to-chat", title, palette)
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

pub(super) fn render_file_menu(
    view: &EditorView,
    window: &Window,
    cx: &mut Context<EditorView>,
) -> Option<AnyElement> {
    let target = view.file_menu.clone()?;
    let ent = cx.entity();
    Some(render_file_context_menu(
        EDITOR_TAB_CTX_MENU_ID,
        target,
        &view.root_bounds,
        view.state.clone(),
        window,
        move |cx| {
            ent.update(cx, |this, cx| {
                if this.file_menu.take().is_some() {
                    cx.notify();
                }
            });
        },
        cx,
    ))
}
