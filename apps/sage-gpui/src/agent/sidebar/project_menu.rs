//! Project actions popover and inline Remove project confirmation (`S07–S08`).

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, Entity, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::{IconName, h_flex};

use sage_domain::chat::WorkbenchWindowMode;

use crate::popover::popover_surface;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::actions::{create_chat_in_project, remove_project_with_cleanup};
use crate::ui::{MenuRow, confirm_buttons, menu_caption, menu_separator, switch_control};

pub(super) fn switch_row(
    id: &'static str,
    label: &'static str,
    on: bool,
    palette: SagePalette,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .h(px(28.0))
        .px(px(8.0))
        .justify_between()
        .items_center()
        .child(div().text_xs().text_color(palette.text_body).child(label))
        .child(switch_control(id, on, palette, click))
}

type ConfirmCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) struct ProjectMenuHost {
    pub(crate) close: Rc<dyn Fn(&mut App)>,
    pub(crate) confirm_remove: ConfirmCallback,
}

pub(crate) fn render_project_menu(
    pid: &str,
    name: &str,
    confirm: bool,
    state: &Entity<WorkbenchState>,
    host: &ProjectMenuHost,
    palette: SagePalette,
) -> Div {
    let box_el = popover_surface(&palette).w(px(232.0)).gap(px(2.0));
    if confirm {
        let cancel = host.close.clone();
        let rm_st = state.clone();
        let close = host.close.clone();
        let rm_pid = pid.to_owned();
        let rm_name = name.to_owned();
        return box_el
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(palette.text_body)
                    .child(format!("Delete {name} and its chats? Files stay.")),
            )
            .child(
                confirm_buttons(
                    "proj-rm",
                    "Remove project",
                    palette,
                    move |_, cx| cancel(cx),
                    move |_, cx| {
                        remove_project_with_cleanup(&rm_st, &rm_pid, &rm_name, cx);
                        close(cx);
                    },
                )
                .px(px(6.0))
                .pb(px(4.0)),
            );
    }

    let (new_st, new_pid, close_new) = (state.clone(), pid.to_owned(), host.close.clone());
    let (open_st, open_pid, close_open) = (state.clone(), pid.to_owned(), host.close.clone());
    let confirm_remove = host.confirm_remove.clone();

    box_el
        .child(menu_caption(name.to_owned(), &palette))
        .child(
            MenuRow::new("pa-new", "New chat in project")
                .icon(IconName::Plus)
                .build_focusable(0, &palette)
                .on_click(move |_, _, cx| {
                    close_new(cx);
                    create_chat_in_project(&new_st, Some(new_pid.clone()), cx);
                }),
        )
        .child(
            MenuRow::new("pa-open", "Open project")
                .icon(IconName::FolderOpen)
                .build_focusable(1, &palette)
                .on_click(move |_, _, cx| {
                    open_st.update(cx, |s, cx| {
                        match s.runtime.switch_project(&open_pid) {
                            Ok(_) => {
                                s.active_chat_id = None;
                                s.reload_bootstrap();
                                s.set_window_mode(WorkbenchWindowMode::Agent, cx);
                            }
                            Err(err) => s.push_toast(format!("Switch failed: {err}"), true),
                        }
                        cx.notify();
                    });
                    close_open(cx);
                }),
        )
        .child(menu_separator(&palette))
        .child(
            MenuRow::new("pa-rm", "Remove project…")
                .icon(IconName::Delete)
                .color(palette.danger)
                .build_focusable(2, &palette)
                .on_click(move |_, window, cx| confirm_remove(window, cx)),
        )
}
