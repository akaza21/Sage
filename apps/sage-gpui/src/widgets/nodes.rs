//! Layout node renderers (`stack`, `grid`, `card`, `tabs`, `divider`) and top-level dispatch.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};
use sage_core::widget_spec::{StackDirection, WidgetNode, WidgetTab};

use super::charts::render_chart_node;
use super::data_controls::{
    render_action_button, render_badge, render_checklist, render_kpi, render_progress, render_text,
};
use super::state::WidgetLocalState;
use super::table::{TableProps, render_table};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) struct RenderCtx<'a> {
    pub(super) artifact_id: &'a str,
    pub(super) local: &'a Entity<WidgetLocalState>,
    pub(super) state: &'a Entity<WorkbenchState>,
    pub(super) p: &'a SagePalette,
}

pub(super) fn render_node(
    node: &WidgetNode,
    path: &str,
    ctx: &RenderCtx<'_>,
    cx: &App,
) -> AnyElement {
    let p = ctx.p;
    match node {
        WidgetNode::Stack {
            direction,
            gap,
            children,
        } => render_stack(*direction, *gap, children, path, ctx, cx),
        WidgetNode::Grid {
            columns,
            gap,
            children,
        } => render_grid(*columns, *gap, children, path, ctx, cx),
        WidgetNode::Card {
            title,
            subtitle,
            children,
        } => render_card(
            title.as_deref(),
            subtitle.as_deref(),
            children,
            path,
            ctx,
            cx,
        ),
        WidgetNode::Tabs { tabs, default_tab } => render_tabs(tabs, *default_tab, path, ctx, cx),
        WidgetNode::Divider => div().w_full().h(px(1.0)).bg(p.hairline).into_any_element(),
        WidgetNode::Kpi {
            label,
            value,
            delta,
            tone,
        } => render_kpi(label, value, delta.as_deref(), *tone, p),
        WidgetNode::Progress {
            label,
            value,
            tone,
            detail,
        } => render_progress(label, *value, *tone, detail.as_deref(), p),
        WidgetNode::Badge { label, tone } => render_badge(label, *tone, p),
        WidgetNode::Text { content, style } => render_text(content, *style, p),
        WidgetNode::Table {
            columns,
            rows,
            sortable,
            caption,
        } => render_table(
            &TableProps {
                columns,
                rows,
                sortable: sortable.unwrap_or(true),
                caption: caption.as_deref(),
                path,
            },
            ctx.local,
            p,
            cx,
        ),
        WidgetNode::Chart {
            chart_type,
            title,
            height,
            series,
            show_legend,
        } => render_chart_node(
            *chart_type,
            title.as_deref(),
            *height,
            series,
            show_legend.unwrap_or(true),
            &format!("{}-{path}", ctx.artifact_id),
            p,
        ),
        WidgetNode::Checklist { title, items } => {
            render_checklist(title.as_deref(), items, path, ctx.local, p, cx)
        }
        WidgetNode::ActionButton {
            label,
            variant,
            prompt,
        } => render_action_button(label, *variant, prompt, path, ctx.state),
    }
}

fn render_stack(
    direction: StackDirection,
    gap: Option<u8>,
    children: &[WidgetNode],
    path: &str,
    ctx: &RenderCtx<'_>,
    cx: &App,
) -> AnyElement {
    let gap_px = f32::from(gap.unwrap_or(10));
    let rendered = children.iter().enumerate().map(|(i, child)| {
        let child_path = format!("{path}.{i}");
        render_node(child, &child_path, ctx, cx)
    });
    match direction {
        StackDirection::Vertical => v_flex()
            .w_full()
            .min_w_0()
            .gap(px(gap_px))
            .children(rendered)
            .into_any_element(),
        StackDirection::Horizontal => h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap(px(gap_px))
            .children(rendered)
            .into_any_element(),
    }
}

fn render_grid(
    columns: u8,
    gap: Option<u8>,
    children: &[WidgetNode],
    path: &str,
    ctx: &RenderCtx<'_>,
    cx: &App,
) -> AnyElement {
    let gap_px = f32::from(gap.unwrap_or(8));
    let min_col_w = match columns {
        1 => 220.0,
        2 => 176.0,
        3 => 142.0,
        _ => 118.0,
    };
    let mut grid = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_stretch()
        .gap(px(gap_px));
    for (i, child) in children.iter().enumerate() {
        let child_path = format!("{path}.{i}");
        let el = render_node(child, &child_path, ctx, cx);
        grid = grid.child(div().flex_1().min_w(px(min_col_w)).max_w_full().child(el));
    }
    grid.into_any_element()
}

fn render_card(
    title: Option<&str>,
    subtitle: Option<&str>,
    children: &[WidgetNode],
    path: &str,
    ctx: &RenderCtx<'_>,
    cx: &App,
) -> AnyElement {
    let p = ctx.p;
    let mut card = v_flex()
        .w_full()
        .min_w_0()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline);
    if title.is_some() || subtitle.is_some() {
        card = card.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(2.0))
                .when_some(title, |d, t| {
                    d.child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child(t.to_owned()),
                    )
                })
                .when_some(subtitle, |d, s| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .child(s.to_owned()),
                    )
                }),
        );
    }
    for (i, child) in children.iter().enumerate() {
        let child_path = format!("{path}.{i}");
        card = card.child(render_node(child, &child_path, ctx, cx));
    }
    card.into_any_element()
}

fn render_tabs(
    tabs: &[WidgetTab],
    default_tab: usize,
    path: &str,
    ctx: &RenderCtx<'_>,
    cx: &App,
) -> AnyElement {
    let p = ctx.p;
    let active = ctx.local.read(cx).active_tab(path, default_tab, tabs.len());
    let mut bar = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(px(4.0))
        .p(px(3.0))
        .rounded(px(7.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline);
    for (i, tab) in tabs.iter().enumerate() {
        let is_active = i == active;
        let tab_path = path.to_owned();
        let local_handle = ctx.local.clone();
        let btn_id = format!("widget-tab-{path}-{i}");
        let dbg = btn_id.clone();
        let label = tab.label.clone();
        let (hover_bg, hover_fg) = (p.row_hover, p.text_primary);
        bar = bar.child(
            h_flex()
                .id(SharedString::from(btn_id))
                .debug_selector(move || dbg.clone())
                .role(Role::Button)
                .aria_label(SharedString::from(label.clone()))
                .h(px(26.0))
                .px(px(10.0))
                .items_center()
                .rounded(px(5.0))
                .text_size(px(12.0))
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .cursor_pointer()
                .when(is_active, |d| {
                    d.bg(p.accent_surface).text_color(p.accent_text)
                })
                .when(!is_active, |d| {
                    d.text_color(p.text_muted)
                        .hover(move |h| h.bg(hover_bg).text_color(hover_fg))
                })
                .on_click(move |_, _, cx| {
                    local_handle.update(cx, |st, cx| {
                        st.set_active_tab(tab_path.clone(), i);
                        cx.notify();
                    });
                })
                .child(label),
        );
    }

    let mut panel = v_flex()
        .id(SharedString::from(format!(
            "widget-tab-panel-{path}-{active}"
        )))
        .debug_selector(move || format!("widget-tab-panel-{active}"))
        .w_full()
        .min_w_0()
        .gap(px(8.0));
    if let Some(tab) = tabs.get(active) {
        for (ci, child) in tab.children.iter().enumerate() {
            let child_path = format!("{path}.t{active}.{ci}");
            panel = panel.child(render_node(child, &child_path, ctx, cx));
        }
    }

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.0))
        .child(bar)
        .child(panel)
        .into_any_element()
}
