//! Collapsible timed Thought (`Thought for Xs`) and tool Rollup (`Worked for Xs`) blocks.

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::{ItemProjection, TurnProjection};
use sage_ui_model::ToolRollupView;

use super::ChatPane;
use super::cards::render_tool_group;
use super::format::{format_work_duration, group_tool_runs};
use crate::theme::SagePalette;

pub(super) fn render_thought(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    summary: &str,
    live: bool,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let key = format!("{}-t-{}", pane_ref.slot.tag(), item.id.as_str());
    let open = pane_ref.expanded_thoughts.contains(&key);
    let end = if live {
        sage_core::time::now_millis()
    } else {
        item.terminal_at.unwrap_or(item.updated_at)
    };
    let label = match (live, format_work_duration(item.created_at, end)) {
        (true, Some(d)) => format!("Thinking for {d}"),
        (true, None) => "Thinking…".to_owned(),
        (false, Some(d)) => format!("Thought for {d}"),
        (false, None) => "Thought".to_owned(),
    };
    let header = disclosure_header(key, label, open, live, palette, pane.clone(), |this, k| {
        if !this.expanded_thoughts.remove(k) {
            this.expanded_thoughts.insert(k.to_owned());
        }
    });
    v_flex()
        .gap(px(4.0))
        .child(header)
        .when(open, |d| {
            d.child(
                div()
                    .ml(px(4.0))
                    .pl(px(10.0))
                    .border_l_2()
                    .border_color(palette.hairline_strong)
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_color(palette.text_muted)
                    .child(summary.to_owned()),
            )
        })
        .into_any_element()
}

pub(super) fn render_rollup(
    pane_ref: &ChatPane,
    key: &str,
    rollup: &ToolRollupView,
    turn: &TurnProjection,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let live = rollup.live;
    let open = if live {
        !pane_ref.collapsed_live_rollups.contains(key)
    } else {
        pane_ref.expanded_rollups.contains(key)
    };
    let items: Vec<&ItemProjection> = rollup
        .item_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|&(_, item)| item))
        .collect();
    let start = items
        .first()
        .map(|i| i.created_at)
        .unwrap_or(turn.created_at);
    let end = if live {
        sage_core::time::now_millis()
    } else {
        items
            .last()
            .map(|i| i.terminal_at.unwrap_or(i.updated_at))
            .or(turn.terminal_at)
            .unwrap_or(turn.updated_at)
    };
    let count = items.len();
    let label = match (live, format_work_duration(start, end)) {
        (true, Some(d)) => format!("Working for {d}"),
        (true, None) => "Working…".to_owned(),
        (false, Some(d)) => format!("Worked for {d}"),
        (false, None) => format!(
            "Worked · {count} {}",
            if count == 1 { "step" } else { "steps" }
        ),
    };
    let header = disclosure_header(
        key.to_owned(),
        label,
        open,
        live,
        palette,
        pane.clone(),
        move |this, k| {
            let set = if live {
                &mut this.collapsed_live_rollups
            } else {
                &mut this.expanded_rollups
            };
            if !set.remove(k) {
                set.insert(k.to_owned());
            }
        },
    );
    let mut box_el = v_flex().gap(px(4.0)).child(header);
    if open {
        let groups = group_tool_runs(&items);
        let mut inner = v_flex()
            .ml(px(4.0))
            .pl(px(10.0))
            .border_l_1()
            .border_color(palette.hairline)
            .gap(px(4.0));
        for (gidx, grp) in groups.iter().enumerate() {
            inner = inner.child(render_tool_group(
                pane_ref,
                format!("{key}-g{gidx}"),
                grp,
                pane,
                palette,
            ));
        }
        box_el = box_el.child(inner);
    }
    box_el.into_any_element()
}

fn disclosure_header(
    key: String,
    label: impl Into<SharedString>,
    open: bool,
    live_dot: bool,
    palette: &SagePalette,
    ent: Entity<ChatPane>,
    toggle: impl Fn(&mut ChatPane, &str) + 'static,
) -> AnyElement {
    let tkey = key.clone();
    let chev = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    h_flex()
        .id(SharedString::from(key))
        .h(px(26.0))
        .gap(px(6.0))
        .items_center()
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            ent.update(cx, |this, cx| {
                toggle(this, &tkey);
                cx.notify();
            });
        })
        .when(live_dot, |d| {
            d.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
        })
        .child(
            div()
                .text_size(px(14.0))
                .text_color(palette.text_muted)
                .child(label.into()),
        )
        .child(
            Icon::new(chev)
                .size(px(12.0))
                .text_color(palette.text_muted),
        )
        .into_any_element()
}
