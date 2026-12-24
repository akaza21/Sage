mod items;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, h_flex};

use self::items::{Contents, TITLES, submenu};
use crate::editor::EditorView;
use crate::popover::{
    BoundsCell, PopoverDismissRegistry, anchor_from_button_bounds, bounds_tracker,
};
use crate::state::WorkbenchState;
use crate::terminal::TerminalDock;
use crate::theme::SagePalette;
use crate::ui::{ContextMenu, ContextMenuItem, Labeled as _};

pub(super) const ALL_TITLES_VIEWPORT: f32 = 1240.0;

struct OpenMenu {
    title: Option<usize>,
    groups: Vec<Vec<ContextMenuItem>>,
    picks_first: bool,
    focus_before: Option<FocusHandle>,
}

pub(super) struct EditorMenus {
    state: Entity<WorkbenchState>,
    editor: Entity<EditorView>,
    terminal: Entity<TerminalDock>,
    open: Option<OpenMenu>,
    buttons: [BoundsCell; TITLES.len()],
}

impl EditorMenus {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
        terminal: Entity<TerminalDock>,
    ) -> Self {
        Self {
            state,
            editor,
            terminal,
            open: None,
            buttons: Default::default(),
        }
    }

    pub(super) fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close(window, cx) {
            let title = shows_all_titles(window).then_some(0);
            self.open(title, true, window, cx);
        }
    }

    fn open(
        &mut self,
        title: Option<usize>,
        picks_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(window, cx);
        let focus_before = window.focused(cx);
        let contents = Contents {
            state: &self.state,
            editor: &self.editor,
            terminal: &self.terminal,
            targets: [
                focus_before.clone(),
                self.editor.read(cx).code_focus(cx),
                self.state.read(cx).root_focus_handle.clone(),
            ],
            window,
            cx,
        };
        let groups = match title {
            Some(title) => contents.of(title),
            None => {
                let titles = TITLES.iter().enumerate();
                let titles = titles.map(|(title, name)| submenu(name, contents.of(title)));
                vec![titles.collect()]
            }
        };
        self.open = Some(OpenMenu {
            title,
            groups,
            picks_first,
            focus_before,
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.open.take() else {
            return false;
        };
        if let Some(before) = open.focus_before {
            window.focus(&before, cx);
        }
        cx.notify();
        true
    }

    fn render_button(
        &self,
        title: Option<usize>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let index = title.unwrap_or(0);
        let is_open = self.open.as_ref().is_some_and(|open| open.title == title);
        let name = title.map_or("all", |title| TITLES[title]).to_lowercase();
        let id = SharedString::from(format!("editor-menu-{name}"));
        let selector = id.clone();
        let button = h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .relative()
            .role(Role::MenuItem)
            .aria_expanded(is_open)
            .tab_index(0)
            .h(px(24.0))
            .px(px(8.0))
            .flex_shrink_0()
            .rounded(px(5.0))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |style| style.border_color(palette.accent))
            .text_size(px(13.0))
            .text_color(palette.text_secondary)
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .when(is_open, |button| {
                button
                    .bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .child(bounds_tracker(self.buttons[index].clone()))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_hover(cx.listener(move |this, hovered, window, cx| {
                if *hovered && this.open.as_ref().is_some_and(|open| open.title != title) {
                    this.open(title, false, window, cx);
                }
            }))
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let is_open = this.open.is_some();
                    if PopoverDismissRegistry::should_open_on_toggle(
                        &popover_id(title),
                        is_open,
                        window,
                        cx,
                    ) {
                        this.open(title, event.is_keyboard(), window, cx);
                    } else {
                        this.close(window, cx);
                    }
                }),
            );
        match title {
            Some(title) => button.aria_label(TITLES[title]).child(TITLES[title]),
            None => button
                .labeled("Application menu")
                .child(Icon::new(IconName::Menu).size(px(16.0))),
        }
    }

    fn render_open(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.open.as_ref()?;
        let title = open.title;
        let button = &self.buttons[title.unwrap_or(0)];
        let at = anchor_from_button_bounds(button, window.mouse_position());
        let (menus, closing) = (cx.weak_entity(), cx.weak_entity());
        let menu = ContextMenu::new(popover_id(title), at, open.groups.clone())
            .picks_first(open.picks_first)
            .beside(move |forward, window, cx| {
                let Some(title) = title else { return };
                let step = if forward { 1 } else { TITLES.len() - 1 };
                let next = Some((title + step) % TITLES.len());
                let _ = menus.update(cx, |menus, cx| menus.open(next, true, window, cx));
            });
        let close = move |cx: &mut App| {
            let _ = closing.update(cx, |menus, cx| {
                menus.open = None;
                cx.notify();
            });
        };
        Some(menu.render(palette, window, close, cx))
    }
}

fn popover_id(title: Option<usize>) -> String {
    format!(
        "editor-menu-popover-{}",
        title.map_or("all", |title| TITLES[title])
    )
}

fn shows_all_titles(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= ALL_TITLES_VIEWPORT
}

impl Render for EditorMenus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let titles = if shows_all_titles(window) {
            (0..TITLES.len()).map(Some).collect()
        } else {
            vec![None]
        };
        let buttons: Vec<_> = titles
            .into_iter()
            .map(|title| self.render_button(title, palette, cx))
            .collect();
        h_flex()
            .relative()
            .flex_shrink_0()
            .id("editor-menu-bar")
            .role(Role::MenuBar)
            .children(buttons)
            .children(self.render_open(palette, window, cx))
    }
}
