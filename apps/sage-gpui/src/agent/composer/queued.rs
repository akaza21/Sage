//! Composer text helpers, popover anchor placement, and Full Access confirmation card.

use gpui::{
    AnyElement, App, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::{StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::text::clip_utf8;

use super::{ComposerPopover, ComposerView};
use crate::agent::ChatSlot;
use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::{WorkbenchState, composer::file_mention};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{KeyboardStop as _, Named as _, picks, tinted_icon, words};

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
    let pos = clip_utf8(&text, cursor_byte).len();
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
    let at_cursor = super::inline_popovers::extract_mention_at_cursor(cur, cursor_byte);
    let (start, end) = at_cursor.map_or_else(
        || (cur.rfind('@').unwrap_or(cur.len()), cur.len()),
        |(start, end, _)| (start, end),
    );
    let tail = &cur[end..];
    let tail = tail.strip_prefix(' ').unwrap_or(tail);
    let replaced = format!("{}{token}{tail}", &cur[..start]);
    (replaced, start + token.len())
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
    let left_offset = match pop_kind {
        _ if narrow => 0.0,
        Some(ComposerPopover::Model) => 16.0,
        Some(ComposerPopover::Device) => 6.0,
        Some(ComposerPopover::Project) => 76.0,
        Some(ComposerPopover::Branch | ComposerPopover::Context) => 140.0,
        _ => 0.0,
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
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let chat_key = chat_key.to_owned();
    let (hover, warn_hover) = (*palette, palette.warning.opacity(0.9));
    let sheen = if palette.is_dark {
        hsla(0.0, 0.0, 1.0, 0.14)
    } else {
        hsla(0.0, 0.0, 0.0, 0.12)
    };
    let button = |name: &str, label: &'static str, color, pad| {
        words(12.0, color, label)
            .named(format!("acc-full-{name}-{slot_tag}"))
            .h(px(28.0))
            .px(px(pad))
            .rounded(px(6.0))
            .border_1()
            .flex()
            .items_center()
            .cursor_pointer()
            .menu_stop(label, palette)
            .font_medium()
    };
    let cancel = button("no", "Cancel", palette.text_secondary, 11.0)
        .border_color(palette.hairline)
        .hover(move |button| {
            button
                .bg(hover.row_hover)
                .border_color(hover.hairline_strong)
                .text_color(hover.text_primary)
        })
        .on_click(picks(composer, |c, _, cx| {
            c.confirm_full_access = false;
            cx.notify();
        }));
    let allow = button("yes", "Enable Full Access", palette.text_inverse, 12.0)
        .bg(palette.warning)
        .border_color(sheen)
        .hover(move |button| button.bg(warn_hover))
        .on_click(picks(composer, move |c, window, cx| {
            c.choose_access_mode(&chat_key, SessionAccessMode::FullAccess, window, cx);
        }));
    let warning = format!(
        "{harness_name} will run shell commands, edit files, and call MCP tools without asking for approval."
    );
    popover_surface(palette)
        .w(px(360.0))
        .max_w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .gap(px(7.0))
                .items_center()
                .child(tinted_icon(AssetIcon::ShieldAlert, 15.0, palette.warning))
                .child(
                    words(13.0, palette.warning, "Allow full unrestricted access?")
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .font_semibold(),
                ),
        )
        .child(
            words(12.0, palette.text_secondary, warning)
                .line_height(ui_px(17.0))
                .whitespace_normal(),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(cancel)
                .child(allow),
        )
        .into_any_element()
}
