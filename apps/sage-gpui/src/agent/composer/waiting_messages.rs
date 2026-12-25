use gpui::{
    Div, Entity, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::split_attached_files;
use sage_core::text::clip_utf8;

use crate::state::{QueuedPrompt, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{first_click, ghost_icon_button};

const MAX_TOOLTIP_BYTES: usize = 1_024;
const ROWS_HEIGHT: gpui::Pixels = px(166.0);

pub(super) fn render_waiting_messages(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat_id: &str,
    slot_tag: &'static str,
    palette: &SagePalette,
) -> Option<Stateful<Div>> {
    let waiting = s.queued_prompts_for(chat_id);
    if waiting.is_empty() {
        return None;
    }
    let rows = waiting
        .iter()
        .map(|queued| render_row(s, state, chat_id, slot_tag, queued, palette));
    Some(
        v_flex()
            .id(SharedString::from(format!("waiting-messages-{slot_tag}")))
            .mb(px(6.0))
            .max_h(ROWS_HEIGHT)
            .overflow_y_scroll()
            .gap(px(4.0))
            .children(rows),
    )
}

fn render_row(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat_id: &str,
    slot_tag: &'static str,
    queued: &QueuedPrompt,
    palette: &SagePalette,
) -> Div {
    let id = queued.id;
    let status = if queued.steering {
        "Sending…".to_owned()
    } else if queued.held {
        format!("Not sent · {}", s.queued_access_label(chat_id, queued))
    } else {
        "Queued".to_owned()
    };
    let (own_text, files) = split_attached_files(&queued.text);
    let attached = [(queued.images.len(), "image"), (files.len(), "file")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, name)| format!("{count} {name}{}", if count == 1 { "" } else { "s" }));
    let attached = attached.collect::<Vec<_>>().join(", ");
    let full: SharedString = clip_utf8(&own_text, MAX_TOOLTIP_BYTES).to_owned().into();
    let line = own_text.lines().find(|line| !line.trim().is_empty());
    let line = clip_utf8(line.unwrap_or_default(), MAX_TOOLTIP_BYTES).to_owned();
    let act = |act: fn(&mut WorkbenchState, &str, u64, &mut gpui::Context<WorkbenchState>)| {
        let (state, chat_id) = (state.clone(), chat_id.to_owned());
        first_click(move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |s, cx| act(s, &chat_id, id, cx));
        })
    };
    h_flex()
        .debug_selector(move || format!("queued-prompt-{id}"))
        .h(px(34.0))
        .flex_shrink_0()
        .pl(px(13.0))
        .pr(px(7.0))
        .gap(px(8.0))
        .rounded(px(10.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.hairline)
        .text_size(px(12.5))
        .child(
            div()
                .max_w(relative(0.4))
                .truncate()
                .text_color(palette.text_muted)
                .child(status),
        )
        .child(
            div()
                .id(SharedString::from(format!("queued-text-{slot_tag}-{id}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(palette.text_primary)
                .when(!full.is_empty(), |text| {
                    text.tooltip(move |window, cx| {
                        let full = full.clone();
                        Tooltip::element(move |_, _| div().max_w(px(480.0)).child(full.clone()))
                            .build(window, cx)
                    })
                })
                .child(line),
        )
        .when(!attached.is_empty(), |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_color(palette.text_muted)
                    .child(attached),
            )
        })
        .child(
            h_flex()
                .flex_shrink_0()
                .when(!s.is_chat_busy(chat_id), |row| {
                    row.child(
                        Button::new(format!("queued-send-{slot_tag}-{id}"))
                            .debug_selector(move || format!("queued-send-{id}"))
                            .xsmall()
                            .ghost()
                            .label("Send now")
                            .on_click(act(|s, chat, id, cx| {
                                s.send_queued_now(chat, id, cx);
                            })),
                    )
                })
                .when(s.can_edit_queued(chat_id, queued), |row| {
                    row.child(
                        ghost_icon_button(
                            format!("queued-edit-{slot_tag}-{id}"),
                            Icon::new(AssetIcon::Pencil).text_color(palette.text_secondary),
                            "Edit message",
                        )
                        .small()
                        .debug_selector(move || format!("queued-edit-{id}"))
                        .on_click(act(WorkbenchState::edit_queued_prompt)),
                    )
                })
                .when(!queued.steering, |row| {
                    row.child(
                        ghost_icon_button(
                            format!("queued-remove-{slot_tag}-{id}"),
                            Icon::new(IconName::Close).text_color(palette.text_secondary),
                            "Remove message",
                        )
                        .small()
                        .on_click(act(WorkbenchState::remove_queued_prompt)),
                    )
                }),
        )
}
