use gpui::{
    AnyElement, App, Div, Entity, FontWeight, Hsla, Role, SharedString, Stateful, div, prelude::*,
    px,
};
use gpui_component::{h_flex, v_flex};
use sage_core::widget_spec::{
    BarMode, ChartKind, ChartSeries, StackDirection, WidgetNode, WidgetTab, WidgetTone,
};

use super::annotations::WidgetAnnotations;
use super::state::WidgetLocalState;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::words;

pub(super) struct ChartSpecRef<'a> {
    pub(super) kind: ChartKind,
    pub(super) bar_mode: BarMode,
    pub(super) inner_radius: Option<f32>,
    pub(super) center_label: Option<&'a str>,
    pub(super) title: Option<&'a str>,
    pub(super) height: Option<u16>,
    pub(super) series: &'a [ChartSeries],
    pub(super) shows_legend: bool,
    pub(super) filter_key: Option<&'a str>,
    pub(super) toggle_series_key: Option<&'a str>,
    pub(super) scale_key: Option<&'a str>,
    pub(super) min_value_key: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub(super) struct Painter<'a> {
    pub(super) artifact_id: &'a str,
    pub(super) local: &'a Entity<WidgetLocalState>,
    pub(super) state: &'a Entity<WorkbenchState>,
    pub(super) annotations: Option<&'a WidgetAnnotations<'a>>,
    pub(super) p: SagePalette,
    pub(super) cx: &'a App,
}

impl Painter<'_> {
    pub(super) fn node(&self, node: &WidgetNode, path: &str) -> AnyElement {
        let p = self.p;
        match node {
            WidgetNode::Stack {
                direction,
                gap,
                children,
            } => match direction {
                StackDirection::Vertical => v_flex(),
                StackDirection::Horizontal => h_flex().flex_wrap(),
            }
            .w_full()
            .min_w_0()
            .gap(px(f32::from(gap.unwrap_or(10))))
            .children(self.nodes(children, path))
            .into_any_element(),
            WidgetNode::Grid {
                columns,
                gap,
                children,
            } => {
                let column_width = px(match columns {
                    1 => 220.0,
                    2 => 176.0,
                    3 => 142.0,
                    _ => 118.0,
                });
                let cells = self.nodes(children, path);
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_stretch()
                    .gap(px(f32::from(gap.unwrap_or(8))))
                    .children(
                        cells.map(|cell| {
                            div().flex_1().min_w(column_width).max_w_full().child(cell)
                        }),
                    )
                    .into_any_element()
            }
            WidgetNode::Card {
                title,
                subtitle,
                children,
            } => {
                let subtitle_el: Option<AnyElement> =
                    subtitle.clone().map(|text| match self.annotations {
                        Some(ann) => div()
                            .w_full()
                            .min_w_0()
                            .text_size(ui_px(11.5))
                            .text_color(p.text_muted)
                            .child(ann.next_selectable_text(
                                format!("widget-card-sub-{}-{path}", self.artifact_id),
                                text,
                            ))
                            .into_any_element(),
                        None => words(11.5, p.text_muted, text).into_any_element(),
                    });
                let header = (title.is_some() || subtitle_el.is_some()).then(|| {
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(2.0))
                        .children(title.as_ref().map(|title| self.title(13.0, title)))
                        .children(subtitle_el)
                });
                let card = self
                    .panel()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .children(header)
                    .children(self.nodes(children, path));
                let label = title.as_deref().unwrap_or("Card").to_owned();
                let quote = match (title.as_deref(), subtitle.as_deref()) {
                    (Some(t), Some(s)) if !s.trim().is_empty() => format!("{t} — {s}"),
                    (Some(t), _) => t.to_owned(),
                    (None, Some(s)) => s.to_owned(),
                    (None, None) => "Card".to_owned(),
                };
                self.wrap_block("Card", path, label, quote, false, card)
            }
            WidgetNode::Tabs { tabs, default_tab } => self.tabs(tabs, *default_tab, path),
            WidgetNode::Divider => div().w_full().h(px(1.0)).bg(p.hairline).into_any_element(),
            WidgetNode::Kpi {
                label,
                value,
                delta,
                tone,
                compute,
            } => self.kpi(
                label,
                value,
                delta.as_deref(),
                *tone,
                compute.as_ref(),
                path,
            ),
            WidgetNode::Progress {
                label,
                value,
                tone,
                detail,
            } => self.progress(label, *value, *tone, detail.as_deref(), path),
            WidgetNode::Badge { label, tone } => self.badge(label, *tone),
            WidgetNode::Text { content, style } => self.text(content, *style, path),
            WidgetNode::Select {
                bind_key,
                label,
                options,
                default,
            } => self.select_control(bind_key, label.as_deref(), options, default.as_deref()),
            WidgetNode::Slider {
                bind_key,
                label,
                min,
                max,
                step,
                default,
                unit,
            } => self.slider_control(
                bind_key,
                label,
                *min,
                *max,
                *step,
                *default,
                unit.as_deref(),
            ),
            WidgetNode::Toggle {
                bind_key,
                label,
                default,
            } => self.toggle_control(bind_key, label, *default),
            WidgetNode::Search { bind_key, .. } => self.search_control(bind_key),
            WidgetNode::Table {
                columns,
                rows,
                sortable,
                caption,
                filter_by,
                search_key,
            } => self.table(
                columns,
                rows,
                sortable.unwrap_or(true),
                caption.as_deref(),
                filter_by,
                search_key.as_deref(),
                path,
            ),
            WidgetNode::Chart {
                chart_type,
                bar_mode,
                inner_radius,
                center_label,
                title,
                height,
                series,
                show_legend,
                filter_key,
                toggle_series_key,
                scale_key,
                min_value_key,
            } => self.chart(
                ChartSpecRef {
                    kind: *chart_type,
                    bar_mode: bar_mode.unwrap_or_default(),
                    inner_radius: *inner_radius,
                    center_label: center_label.as_deref(),
                    title: title.as_deref(),
                    height: *height,
                    series,
                    shows_legend: show_legend.unwrap_or(true),
                    filter_key: filter_key.as_deref(),
                    toggle_series_key: toggle_series_key.as_deref(),
                    scale_key: scale_key.as_deref(),
                    min_value_key: min_value_key.as_deref(),
                },
                path,
            ),
            WidgetNode::Checklist { title, items } => {
                self.checklist(title.as_deref().unwrap_or("Checklist"), items, path)
            }
            WidgetNode::ActionButton {
                label,
                variant,
                prompt,
            } => self.action_button(label, *variant, prompt.clone(), path),
        }
    }

    fn nodes<'n>(
        &self,
        nodes: &'n [WidgetNode],
        path: &str,
    ) -> impl Iterator<Item = AnyElement> + use<'_, 'n> {
        let (painter, path) = (*self, path.to_owned());
        nodes
            .iter()
            .enumerate()
            .map(move |(place, node)| painter.node(node, &format!("{path}.{place}")))
    }

    fn tabs(&self, tabs: &[WidgetTab], default_tab: usize, path: &str) -> AnyElement {
        let p = self.p;
        let chosen = self.local.read(self.cx).open_tabs.get(path).copied();
        let open = chosen
            .unwrap_or(default_tab)
            .min(tabs.len().saturating_sub(1));
        let buttons = tabs.iter().enumerate().map(|(place, tab)| {
            let id = format!("widget-tab-{path}-{place}");
            let tabs = path.to_owned();
            let button = self.button(id, tab.label.clone(), move |local| {
                local.open_tabs.insert(tabs.clone(), place);
            });
            let button = button
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .text_size(ui_px(12.0))
                .child(tab.label.clone());
            if place == open {
                button
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(p.accent_surface)
                    .text_color(p.accent_text)
            } else {
                button
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .hover(move |button| button.bg(p.row_hover).text_color(p.text_primary))
            }
        });
        let bar = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(px(4.0))
            .p(px(3.0))
            .rounded(px(7.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .children(buttons);
        let tab_path = format!("{path}.t{open}");
        let shown = tabs.get(open).map_or(&[][..], |tab| &tab.children);
        let tab_label = tabs
            .get(open)
            .map_or_else(|| "Section".to_owned(), |tab| tab.label.clone());
        let panel = v_flex()
            .id(SharedString::from(format!(
                "widget-tab-panel-{path}-{open}"
            )))
            .debug_selector(move || format!("widget-tab-panel-{open}"))
            .w_full()
            .min_w_0()
            .gap(px(8.0))
            .children(self.nodes(shown, &tab_path));
        let panel = self.wrap_block(
            "Section",
            &tab_path,
            tab_label.clone(),
            tab_label,
            false,
            panel,
        );
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.0))
            .child(bar)
            .child(panel)
            .into_any_element()
    }

    pub(super) fn panel(&self) -> Div {
        v_flex()
            .w_full()
            .min_w_0()
            .rounded(px(8.0))
            .bg(self.p.subcard)
            .border_1()
            .border_color(self.p.hairline)
    }

    pub(super) fn title(&self, size: f32, text: &str) -> Div {
        words(size, self.p.text_primary, text.to_owned()).font_weight(FontWeight::SEMIBOLD)
    }

    pub(super) fn button(
        &self,
        id: String,
        name: String,
        on_click: impl Fn(&mut WidgetLocalState) + 'static,
    ) -> Stateful<Div> {
        let local = self.local.clone();
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .role(Role::Button)
            .aria_label(SharedString::from(name))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                local.update(cx, |local, cx| {
                    on_click(local);
                    cx.notify();
                });
            })
    }

    pub(super) fn tone_color(&self, tone: WidgetTone) -> Hsla {
        let p = &self.p;
        match tone {
            WidgetTone::Neutral => p.text_secondary,
            WidgetTone::Positive => p.success,
            WidgetTone::Negative => p.danger,
            WidgetTone::Warning => p.warning,
            WidgetTone::Accent => p.accent,
        }
    }

    pub(super) fn tone_surface(&self, tone: WidgetTone) -> Hsla {
        let p = &self.p;
        let soft = |color: Hsla| color.opacity(if p.is_dark { 0.16 } else { 0.12 });
        match tone {
            WidgetTone::Neutral => p.fill_soft,
            WidgetTone::Positive => soft(p.success),
            WidgetTone::Negative => p.danger_surface,
            WidgetTone::Warning => soft(p.warning),
            WidgetTone::Accent => p.accent_surface,
        }
    }
}
