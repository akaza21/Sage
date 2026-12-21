//! Pane header breadcrumb trail (`<folder> Project / Chat / [<harness> Subagent …]`)
//! with clickable parent navigation, tooltips on truncation, and a `…` overflow popover
//! past 3 subagent levels (`F2`).

use std::ops::Range;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};

use crate::popover::{
    PopoverDismissRegistry, popover_menu_row_shell, popover_surface, render_anchored_popover,
};
use crate::state::{SubagentTranscriptView, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::Labeled as _;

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

fn crumb_separator(palette: &SagePalette) -> gpui::Div {
    div()
        .flex_shrink_0()
        .text_size(px(12.5))
        .text_color(palette.text_dim)
        .child("/")
}

pub(super) type OverflowToggleHandler = std::rc::Rc<dyn Fn(bool, &mut App)>;

pub(super) struct HeaderBreadcrumbProps<'a> {
    pub slot_tag: &'a str,
    pub project_name: Option<String>,
    pub chat_title: String,
    pub subagent_stack: &'a [SubagentTranscriptView],
    pub overflow_open: bool,
    pub collapse_project_label: bool,
    pub on_toggle_overflow: OverflowToggleHandler,
}

pub(super) fn render_header_breadcrumb(
    props: HeaderBreadcrumbProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
    cx: &mut App,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let has_subagents = !props.subagent_stack.is_empty();
    let row_hover = palette.row_hover;
    let text_primary = palette.text_primary;
    let trail_sel = format!("hdr-crumb-trail-{slot_tag}");

    let mut trail = h_flex()
        .id(SharedString::from(trail_sel.clone()))
        .debug_selector(move || trail_sel.clone())
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(px(4.0));

    if let Some(pname) = props.project_name {
        let tip = pname.clone();
        let show_label = !props.collapse_project_label;
        let proj_lbl_sel = format!("hdr-crumb-project-label-{slot_tag}");
        trail = trail
            .child(
                h_flex()
                    .id(SharedString::from(format!("hdr-crumb-project-{slot_tag}")))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.0))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(palette.text_muted),
                    )
                    .when(show_label, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(proj_lbl_sel.clone()))
                                .debug_selector(move || proj_lbl_sel.clone())
                                .max_w(px(140.0))
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(palette.text_muted)
                                .child(pname),
                        )
                    }),
            )
            .when(show_label, |row| row.child(crumb_separator(palette)));
    }

    let chat_tip = props.chat_title.clone();
    if has_subagents {
        let st_chat = state.clone();
        let close_ov = props.on_toggle_overflow.clone();
        let chat_id = SharedString::from(format!("hdr-crumb-chat-{slot_tag}"));
        let chat_sel = chat_id.clone();
        trail = trail.child(
            h_flex()
                .id(chat_id)
                .debug_selector(move || chat_sel.to_string())
                .h(px(26.0))
                .px(px(6.0))
                .flex_shrink(1.0)
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_color(palette.text_muted)
                .hover(move |s| s.bg(row_hover).text_color(text_primary))
                .labeled(chat_tip)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    close_ov(false, cx);
                    st_chat.update(cx, |s, cx| s.truncate_subagent_stack(0, cx));
                })
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(12.5))
                        .child(props.chat_title),
                ),
        );
    } else {
        trail = trail.child(
            div()
                .id(SharedString::from(format!("hdr-crumb-chat-{slot_tag}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .tooltip(move |w, cx| Tooltip::new(chat_tip.clone()).build(w, cx))
                .child(props.chat_title),
        );
    }

    if !has_subagents {
        return trail.into_any_element();
    }

    let (overflow_range, visible_indices) = compute_breadcrumb_crumbs(props.subagent_stack.len());
    let pop_id = format!("hdr-crumb-overflow-pop-{slot_tag}");

    if let Some(range) = overflow_range {
        let toggle_ov = props.on_toggle_overflow.clone();
        let is_open = props.overflow_open;
        let pop_id_btn = pop_id.clone();
        let ov_btn_id = SharedString::from(format!("hdr-crumb-overflow-{slot_tag}"));
        let ov_btn_sel = ov_btn_id.clone();
        let mut overflow_slot = div().relative().flex_shrink_0().child(
            h_flex()
                .id(ov_btn_id)
                .debug_selector(move || ov_btn_sel.to_string())
                .h(px(26.0))
                .px(px(6.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .when(is_open, |d| d.bg(palette.row_selected))
                .hover(move |s| s.bg(row_hover).text_color(text_primary))
                .labeled("Earlier subagents")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if is_open {
                        PopoverDismissRegistry::unregister(&pop_id_btn, cx);
                        toggle_ov(false, cx);
                    } else if PopoverDismissRegistry::should_open_on_toggle(
                        &pop_id_btn,
                        false,
                        window,
                        cx,
                    ) {
                        toggle_ov(true, cx);
                    }
                })
                .child(
                    Icon::new(IconName::Ellipsis)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                ),
        );

        if is_open {
            let mut menu = popover_surface(palette).w(px(230.0)).gap(px(2.0));
            for idx in range {
                let sub = &props.subagent_stack[idx];
                let st_jump = state.clone();
                let close_ov = props.on_toggle_overflow.clone();
                let pop_id_item = pop_id.clone();
                let label = sub.role_label.clone();
                menu = menu.child(
                    popover_menu_row_shell(
                        SharedString::from(format!("hdr-crumb-ov-item-{slot_tag}-{idx}")),
                        palette,
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        PopoverDismissRegistry::unregister(&pop_id_item, cx);
                        close_ov(false, cx);
                        st_jump.update(cx, |s, cx| s.truncate_subagent_stack(idx + 1, cx));
                    })
                    .child(harness_mark(&sub.identity.mark, 13.0, palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(palette.text_body)
                            .child(label),
                    ),
                );
            }
            let close_dismiss = props.on_toggle_overflow.clone();
            let popover_el = render_anchored_popover(
                pop_id,
                div().absolute().top(px(30.0)).left_0(),
                menu.into_any_element(),
                move |cx| {
                    close_dismiss(false, cx);
                    true
                },
                cx,
            );
            overflow_slot = overflow_slot.child(popover_el);
        } else {
            PopoverDismissRegistry::unregister(&pop_id, cx);
        }

        trail = trail.child(crumb_separator(palette)).child(overflow_slot);
    } else {
        PopoverDismissRegistry::unregister(&pop_id, cx);
    }

    let last_idx = props.subagent_stack.len().saturating_sub(1);
    for idx in visible_indices {
        let sub = &props.subagent_stack[idx];
        let is_current = idx == last_idx;
        let tip = sub.identity.tooltip_for_state(sub.ui_state);
        let leaf_model = sub.identity.model_display_name.clone();
        let crumb_id = SharedString::from(format!("hdr-crumb-sub-{slot_tag}-{idx}"));
        let crumb_sel = crumb_id.clone();
        trail = trail.child(crumb_separator(palette));
        if is_current {
            trail = trail.child(
                h_flex()
                    .id(crumb_id)
                    .debug_selector(move || crumb_sel.to_string())
                    .flex_1()
                    .min_w_0()
                    .h(px(26.0))
                    .px(px(4.0))
                    .gap(px(6.0))
                    .items_center()
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(div().flex_shrink_0().child(harness_mark(
                        &sub.identity.mark,
                        13.0,
                        palette,
                    )))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(sub.role_label.clone()),
                    )
                    .when_some(leaf_model, |crumb, model| {
                        crumb.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(150.0))
                                .truncate()
                                .h(px(18.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .bg(palette.fill_soft)
                                .flex()
                                .items_center()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(model),
                        )
                    }),
            );
        } else {
            let st_jump = state.clone();
            let close_ov = props.on_toggle_overflow.clone();
            trail = trail.child(
                h_flex()
                    .id(crumb_id)
                    .debug_selector(move || crumb_sel.to_string())
                    .h(px(26.0))
                    .px(px(6.0))
                    .gap(px(5.0))
                    .flex_shrink(1.0)
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_color(palette.text_muted)
                    .hover(move |s| s.bg(row_hover).text_color(text_primary))
                    .labeled(tip)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        close_ov(false, cx);
                        st_jump.update(cx, |s, cx| s.truncate_subagent_stack(idx + 1, cx));
                    })
                    .child(div().flex_shrink_0().child(harness_mark(
                        &sub.identity.mark,
                        13.0,
                        palette,
                    )))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(150.0))
                            .truncate()
                            .text_size(px(12.5))
                            .child(sub.role_label.clone()),
                    ),
            );
        }
    }

    trail.into_any_element()
}
