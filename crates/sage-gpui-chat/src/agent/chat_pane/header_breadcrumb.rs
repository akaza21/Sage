//! Pane header breadcrumb trail (`Chat / [<harness> Subagent …]`)
//! with clickable parent navigation, tooltips on truncation, and a `…` overflow popover
//! past 3 subagent levels (`F2`).

use std::ops::Range;

use gpui::{
    AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use sage_host_protocol::id::HostId;

use sage_gpui_core::popover::{
    PopoverDismissRegistry, popover_menu_row_shell, popover_surface, render_anchored_popover,
};
use sage_gpui_core::state::{SubagentTranscriptView, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::{
    ComputerStatus, Labeled as _, Named as _, host_icon_for, tinted_icon, words,
};

pub(super) fn render_header_host_chip(
    slot_tag: &str,
    host_id: &HostId,
    state: &WorkbenchState,
    palette: &SagePalette,
) -> AnyElement {
    let status = ComputerStatus::of_host(state, host_id, palette);
    let computer = SharedString::from(state.host_display_name(host_id));
    let id = SharedString::from(format!("hdr-computer-{slot_tag}"));
    h_flex()
        .id(SharedString::from(format!("hdr-host-{slot_tag}")))
        .labeled(format!("{computer} · {}", status.words))
        .flex_shrink_0()
        .max_w(px(160.0))
        .gap(px(5.0))
        .items_center()
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .child(
            Icon::new(host_icon_for(host_id))
                .size(px(12.0))
                .flex_shrink_0(),
        )
        .child(div().min_w_0().truncate().child(computer))
        .child(
            status
                .mark_with_words(id, 12.0, palette)
                .max_w(ui_px(120.0)),
        )
        .into_any_element()
}

pub const MAX_INLINE_SUBAGENT_CRUMBS: usize = 3;

/// Computes `(collapsed_overflow_range, visible_indices)` for a subagent breadcrumb stack.
/// Up to 3 levels render inline; past 3 levels, indices `0..(len - 2)` collapse into `"…"`.
pub fn compute_breadcrumb_crumbs(stack_len: usize) -> (Option<Range<usize>>, Vec<usize>) {
    if stack_len <= MAX_INLINE_SUBAGENT_CRUMBS {
        (None, (0..stack_len).collect())
    } else {
        (Some(0..(stack_len - 2)), vec![stack_len - 2, stack_len - 1])
    }
}

fn crumb(id: String, tip: impl Into<SharedString>, palette: &SagePalette) -> Stateful<Div> {
    let (hover, hover_text) = (palette.row_hover, palette.text_primary);
    h_flex()
        .named(id)
        .h(px(26.0))
        .px(px(6.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .text_color(palette.text_muted)
        .hover(move |crumb| crumb.bg(hover).text_color(hover_text))
        .labeled(tip)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn crumb_text(size: f32, text: impl IntoElement) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(ui_px(size))
        .child(text)
}

pub(super) type OverflowToggleHandler = std::rc::Rc<dyn Fn(bool, &mut App)>;

pub(super) struct HeaderBreadcrumbProps<'a> {
    pub slot_tag: &'a str,
    pub chat_title: String,
    pub subagent_stack: &'a [SubagentTranscriptView],
    pub overflow_open: bool,
    pub on_toggle_overflow: OverflowToggleHandler,
}

pub(super) fn render_header_breadcrumb(
    props: HeaderBreadcrumbProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
    cx: &mut App,
) -> AnyElement {
    let HeaderBreadcrumbProps {
        slot_tag,
        chat_title,
        subagent_stack: stack,
        overflow_open,
        on_toggle_overflow: toggle,
    } = props;
    let trail = h_flex()
        .named(format!("hdr-crumb-trail-{slot_tag}"))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(px(4.0));
    let chat_id = format!("hdr-crumb-chat-{slot_tag}");
    let tip = SharedString::from(chat_title);
    if stack.is_empty() {
        let title = words(13.0, palette.text_primary, tip.clone())
            .id(SharedString::from(chat_id))
            .flex_1()
            .min_w_0()
            .truncate()
            .font_medium()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        return trail.child(title).into_any_element();
    }
    let go_to = |depth: usize| {
        let (state, toggle) = (state.clone(), toggle.clone());
        move |cx: &mut App| {
            cx.stop_propagation();
            toggle(false, cx);
            state.update(cx, |s, cx| s.truncate_subagent_stack(depth, cx));
        }
    };
    let link = |id: String, tip: SharedString, depth: usize| {
        let go = go_to(depth);
        crumb(id, tip, palette)
            .flex_shrink(1.0)
            .min_w_0()
            .overflow_hidden()
            .on_click(move |_, _, cx| go(cx))
    };
    let separator = || words(12.5, palette.text_dim, "/").flex_shrink_0();
    let chat = (stack.len() > 1).then(|| {
        let title = crumb_text(12.5, tip.clone()).max_w(px(180.0));
        link(chat_id, tip, 0).child(title)
    });
    let mut trail = trail.children(chat);

    let (overflow, visible) = compute_breadcrumb_crumbs(stack.len());
    let pop_id = format!("hdr-crumb-overflow-pop-{slot_tag}");
    if overflow.is_none() || !overflow_open {
        PopoverDismissRegistry::unregister(&pop_id, cx);
    }
    if let Some(range) = overflow {
        let (toggle_open, toggled) = (toggle.clone(), pop_id.clone());
        let button = crumb(
            format!("hdr-crumb-overflow-{slot_tag}"),
            "Earlier subagents",
            palette,
        )
        .justify_center()
        .when(overflow_open, |button| button.bg(palette.row_selected))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let opens =
                PopoverDismissRegistry::should_open_on_toggle(&toggled, overflow_open, window, cx);
            if opens || overflow_open {
                toggle_open(opens, cx);
            }
        })
        .child(tinted_icon(IconName::Ellipsis, 13.0, palette.text_muted));
        let menu = overflow_open.then(|| {
            let rows = range.map(|index| {
                let (sub, go, pop_id) = (&stack[index], go_to(index + 1), pop_id.clone());
                let id = SharedString::from(format!("hdr-crumb-ov-item-{slot_tag}-{index}"));
                popover_menu_row_shell(id, palette)
                    .on_click(move |_, _, cx| {
                        PopoverDismissRegistry::unregister(&pop_id, cx);
                        go(cx);
                    })
                    .child(harness_mark(&sub.identity.mark, 13.0, palette))
                    .child(
                        crumb_text(12.5, sub.role_label.clone())
                            .flex_1()
                            .text_color(palette.text_body),
                    )
            });
            let menu = popover_surface(palette).w(px(230.0)).gap(px(2.0));
            let menu = menu.children(rows).into_any_element();
            let anchor = div().absolute().top(px(30.0)).left_0();
            let toggle = toggle.clone();
            let close = move |cx: &mut App| {
                toggle(false, cx);
                true
            };
            render_anchored_popover(pop_id.clone(), anchor, menu, close, cx)
        });
        let overflow = div().relative().flex_shrink_0().child(button);
        trail = trail.child(separator()).child(overflow.children(menu));
    }

    let last = stack.len() - 1;
    for index in visible {
        let sub = &stack[index];
        let tip = SharedString::from(sub.identity.tooltip_for_state(sub.ui_state));
        let id = format!("hdr-crumb-sub-{slot_tag}-{index}");
        let sub_crumb = if index == last {
            h_flex()
                .named(id)
                .flex_1()
                .min_w_0()
                .h(px(26.0))
                .px(px(4.0))
                .items_center()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(
                    crumb_text(13.0, sub.role_label.clone())
                        .font_medium()
                        .text_color(palette.text_primary),
                )
        } else {
            let mark = harness_mark(&sub.identity.mark, 13.0, palette);
            link(id, tip, index + 1)
                .gap(px(5.0))
                .child(div().flex_shrink_0().child(mark))
                .child(crumb_text(12.5, sub.role_label.clone()).max_w(px(150.0)))
        };
        let separator = (last > 0).then(separator);
        trail = trail.children(separator).child(sub_crumb);
    }
    trail.into_any_element()
}
