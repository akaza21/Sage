//! Composer text helpers, popover anchor placement, and Full Access confirmation card.

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;

use super::{ComposerPopover, ComposerView};
use crate::agent::ChatSlot;
use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::{WorkbenchState, composer::file_mention};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, step_menu_focus};

const ROOM_FOR_PROJECTS_BELOW: gpui::Pixels = px(810.0);

pub(super) fn set_textarea_value_at_end(
    ta: &Entity<gpui_component::input::TextareaState>,
    text: String,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let end = text.len();
    set_textarea_value_at_cursor(ta, text, end, window, cx);
}

pub(super) fn set_textarea_value_at_cursor(
    ta: &Entity<gpui_component::input::TextareaState>,
    text: String,
    cursor_byte: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let mut pos = cursor_byte.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    ta.update(cx, |state, cx| {
        state.set_value(text, window, cx);
        state.set_selected_range(pos..pos, cx);
    });
}

pub(super) fn replace_mention_at_cursor(
    cur: &str,
    cursor_byte: usize,
    rel_path: &str,
) -> (String, usize) {
    let token = file_mention(rel_path);
    if let Some((start, end, _)) = super::dispatch::extract_mention_at_cursor(cur, cursor_byte) {
        let mut out = String::with_capacity(cur.len() - (end - start) + token.len());
        out.push_str(&cur[..start]);
        out.push_str(&token);
        let tail = &cur[end..];
        let trimmed_tail = tail.strip_prefix(' ').unwrap_or(tail);
        out.push_str(trimmed_tail);
        return (out, start + token.len());
    }
    match cur.rfind('@') {
        Some(pos) => {
            let out = format!("{}{token}", &cur[..pos]);
            let next_cursor = pos + token.len();
            (out, next_cursor)
        }
        None => {
            let out = format!("{cur}{token}");
            let next_cursor = out.len();
            (out, next_cursor)
        }
    }
}

pub(super) fn replace_mention_in_draft(cur: &str, rel_path: &str) -> String {
    replace_mention_at_cursor(cur, cur.len(), rel_path).0
}

pub(super) fn composer_popover_id(slot_tag: &str, kind: ComposerPopover, hero: bool) -> String {
    if hero && kind == ComposerPopover::Project {
        format!("composer-pop-{slot_tag}-hero-project")
    } else {
        format!("composer-pop-{slot_tag}-{kind:?}")
    }
}

pub(super) fn above_message(gap: f32) -> Div {
    div().bottom_full().mb(px(gap))
}

pub(super) fn opens_from_footer(menu: Option<ComposerPopover>) -> bool {
    matches!(
        menu,
        Some(
            ComposerPopover::Device
                | ComposerPopover::Project
                | ComposerPopover::Branch
                | ComposerPopover::Access
        )
    )
}

pub(super) fn footer_menu_edge(
    menu: Option<ComposerPopover>,
    slot: ChatSlot,
    state: &WorkbenchState,
    window: &gpui::Window,
) -> Div {
    let on_first_page = slot == ChatSlot::NewThread && !state.has_threads();
    let has_room = window.viewport_size().height >= ROOM_FOR_PROJECTS_BELOW;
    if menu == Some(ComposerPopover::Project) && on_first_page && has_room {
        div().top_full().mt(px(4.0))
    } else {
        above_message(4.0)
    }
}

pub(super) fn with_menu_keys(anchor: Div, focus: &FocusHandle) -> Div {
    let menu = focus.clone();
    anchor
        .track_focus(focus)
        .tab_group()
        .on_key_down(move |event, window, cx| step_menu_focus(&menu, event, window, cx))
}

pub(super) fn render_popover_anchor(
    slot_tag: &str,
    pop_kind: Option<ComposerPopover>,
    edge: Div,
    narrow: bool,
    pop: AnyElement,
    composer: &Entity<ComposerView>,
    cx: &mut App,
) -> AnyElement {
    let is_right = pop_kind == Some(ComposerPopover::Access);
    let is_full = matches!(
        pop_kind,
        Some(ComposerPopover::Slash | ComposerPopover::Mention | ComposerPopover::Carried)
    );
    let left_offset = if narrow {
        0.0
    } else {
        match pop_kind {
            Some(ComposerPopover::Model) => 16.0,
            Some(ComposerPopover::Device) => 6.0,
            Some(ComposerPopover::Project) => 76.0,
            Some(ComposerPopover::Branch) => 140.0,
            Some(ComposerPopover::Context) => 140.0,
            _ => 0.0,
        }
    };
    let anchor = edge
        .absolute()
        .when(!is_right, |p| p.left(px(left_offset)))
        .when(is_right || is_full, |p| p.right(px(0.0)))
        .when(!is_full, |p| p.max_w(gpui::relative(0.98)));
    let id = pop_kind
        .map(|k| composer_popover_id(slot_tag, k, false))
        .unwrap_or_else(|| format!("composer-pop-{slot_tag}"));
    let comp = composer.clone();
    render_anchored_popover(
        id,
        anchor,
        pop,
        move |cx| comp.update(cx, |this, cx| this.dismiss_popover_silent_if_open(cx)),
        cx,
    )
}

pub(super) fn render_full_access_confirm(
    harness_name: &str,
    chat_key: &str,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (cancel_c, ok_st, ok_c, ckey) = (
        composer.clone(),
        state.clone(),
        composer.clone(),
        chat_key.to_owned(),
    );
    let hover_bg = palette.row_hover;
    let hover_border = palette.hairline_strong;
    let hover_text = palette.text_primary;
    let warn_hover = palette.warning.opacity(0.9);
    let sheen = if palette.is_dark {
        hsla(0.0, 0.0, 1.0, 0.14)
    } else {
        hsla(0.0, 0.0, 0.0, 0.12)
    };
    popover_surface(palette)
        .w(px(360.0))
        .max_w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .gap(px(7.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::ShieldAlert)
                        .size(px(15.0))
                        .text_color(palette.warning),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.warning)
                        .child("Allow full unrestricted access?"),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(palette.text_secondary)
                .whitespace_normal()
                .child(format!(
                    "{harness_name} will run shell commands, edit files, and call MCP tools without asking for approval."
                )),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(
                    div()
                        .id(SharedString::from(format!("acc-full-no-{slot_tag}")))
                        .h(px(28.0))
                        .px(px(11.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(palette.hairline)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .menu_stop("Cancel", palette)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .hover(move |s| {
                            s.bg(hover_bg)
                                .border_color(hover_border)
                                .text_color(hover_text)
                        })
                        .on_click(move |_, _, cx| {
                            cancel_c.update(cx, |c, cx| {
                                c.confirm_full_access = false;
                                cx.notify();
                            });
                        })
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("acc-full-yes-{slot_tag}")))
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(6.0))
                        .bg(palette.warning)
                        .border_1()
                        .border_color(sheen)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .menu_stop("Enable Full Access", palette)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_inverse)
                        .hover(move |s| s.bg(warn_hover))
                        .on_click(move |_, win, cx| {
                            ok_st.update(cx, |s, cx| {
                                s.select_access_mode_for_chat(
                                    &ckey,
                                    Some(SessionAccessMode::FullAccess),
                                    cx,
                                );
                            });
                            ok_c.update(cx, |c, cx| {
                                c.access_change_notice = None;
                                c.close_popover(win, cx);
                            });
                        })
                        .child("Enable Full Access"),
                ),
        )
        .into_any_element()
}
