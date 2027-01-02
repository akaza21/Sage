mod annotations;
pub mod chart_cache;
mod charts;
mod charts_extra;
mod controls;
pub(crate) mod export;
mod export_svg;
mod format;
pub(crate) mod grouped_bar;
mod inputs;
pub(crate) mod line_area;
mod nodes;
pub mod state;
mod table;

use gpui::{
    AnyElement, App, AppContext as _, Div, Entity, FontWeight, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{IconName, h_flex, v_flex};
use sage_core::widget_spec::{WidgetNode, WidgetSpec, WidgetSpecError};

pub use self::annotations::{
    AnnotatedWidgetBlock, OnWidgetBlockAnnotate, OnWidgetBlockFocus, WidgetAnnotationHooks,
    WidgetBlockHit, WidgetMarkdownRenderer, render_selectable_widget_text,
};
use self::annotations::{WidgetAnnotations, WidgetBlockMeta, wrap_commentable_block};
pub use self::chart_cache::{CachedChartSnapshot, CachedSankeyData};
pub use self::export::{build_chart_svg, build_chart_svg_shared, supports_png_export};
pub use self::line_area::{align_series_rows, align_series_rows_ordered, line_area_domain};
use self::nodes::Painter;
pub use self::state::{ChartQuery, TableSort, WidgetLocalState, parse_cell_num};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

impl WidgetLocalState {
    pub fn with_initial_controls(root: &WidgetNode) -> Self {
        let mut local = Self::default();
        seed_initial_controls(&mut local, root);
        local
    }
}

fn seed_initial_controls(local: &mut WidgetLocalState, node: &WidgetNode) {
    match node {
        WidgetNode::Stack { children, .. }
        | WidgetNode::Grid { children, .. }
        | WidgetNode::Card { children, .. } => {
            for child in children {
                seed_initial_controls(local, child);
            }
        }
        WidgetNode::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    seed_initial_controls(local, child);
                }
            }
        }
        WidgetNode::Select {
            bind_key,
            options,
            default,
            ..
        } => {
            let init = default
                .as_deref()
                .or_else(|| options.first().map(String::as_str))
                .unwrap_or("");
            local
                .strings
                .entry(bind_key.clone())
                .or_insert_with(|| init.to_owned());
        }
        WidgetNode::Slider {
            bind_key,
            min,
            max,
            default,
            ..
        } => {
            let init = default.unwrap_or(*min).clamp(*min, *max);
            local.numbers.entry(bind_key.clone()).or_insert(init);
        }
        WidgetNode::Toggle {
            bind_key, default, ..
        } => {
            local.bools.entry(bind_key.clone()).or_insert(*default);
        }
        _ => {}
    }
}

pub fn render_widget_artifact(
    artifact_id: &str,
    json: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    render_widget_artifact_with_annotations(artifact_id, json, state, None, p)
}

pub fn render_widget_artifact_with_annotations(
    artifact_id: &str,
    json: &str,
    state: Entity<WorkbenchState>,
    hooks: Option<WidgetAnnotationHooks>,
    p: &SagePalette,
) -> AnyElement {
    WidgetArtifactView {
        artifact_id: artifact_id.to_owned(),
        json: json.to_owned(),
        streaming: false,
        state,
        annotations: hooks,
        palette: *p,
    }
    .into_any_element()
}

pub fn render_streaming_widget_artifact(
    artifact_id: &str,
    json: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    WidgetArtifactView {
        artifact_id: artifact_id.to_owned(),
        json: json.to_owned(),
        streaming: true,
        state,
        annotations: None,
        palette: *p,
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct WidgetArtifactView {
    artifact_id: String,
    json: String,
    streaming: bool,
    state: Entity<WorkbenchState>,
    annotations: Option<WidgetAnnotationHooks>,
    palette: SagePalette,
}

impl RenderOnce for WidgetArtifactView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, p) = (&self.artifact_id, self.palette);
        let key = SharedString::from(format!("sage-widget-state-{id}"));
        let local = window.use_keyed_state(key, cx, |_, _| WidgetLocalState::default());
        if self.streaming {
            let preview = local.update(cx, |local, _| local.streaming_spec_of(&self.json));
            return match preview {
                Some(preview) => {
                    sync_controls(&local, &preview.spec.root, window, cx);
                    let painter = Painter {
                        artifact_id: id,
                        local: &local,
                        state: &self.state,
                        annotations: None,
                        p,
                        cx,
                    };
                    v_flex()
                        .id(SharedString::from(format!("rp-widget-stream-{id}")))
                        .debug_selector(|| "rp-widget-streaming".into())
                        .w_full()
                        .min_w_0()
                        .gap(px(10.0))
                        .children(render_header(id, &preview.spec, None, p))
                        .child(painter.node(&preview.spec.root, "0"))
                        .when(!preview.is_complete, |el| {
                            el.child(loading_line(
                                format!("rp-widget-streaming-{id}"),
                                "Streaming widget…",
                                &p,
                            ))
                        })
                }
                None => v_flex()
                    .id(SharedString::from(format!("rp-widget-wait-{id}")))
                    .debug_selector(|| "rp-widget-streaming-wait".into())
                    .w_full()
                    .py(px(16.0))
                    .child(loading_line(
                        format!("rp-widget-wait-spin-{id}"),
                        "Building interactive widget…",
                        &p,
                    )),
            };
        }
        match local.update(cx, |local, _| local.spec_of(&self.json)) {
            Ok(spec) => {
                sync_controls(&local, &spec.root, window, cx);
                let annotations = self
                    .annotations
                    .as_ref()
                    .map(|hooks| WidgetAnnotations::new(&spec, local.read(cx), hooks));
                let painter = Painter {
                    artifact_id: id,
                    local: &local,
                    state: &self.state,
                    annotations: annotations.as_ref(),
                    p,
                    cx,
                };
                let header = render_header(id, &spec, annotations.as_ref(), p);
                let body = painter.node(&spec.root, "0");
                v_flex()
                    .id(SharedString::from(format!("rp-widget-{id}")))
                    .debug_selector(|| "rp-widget-root".into())
                    .w_full()
                    .min_w_0()
                    .gap(px(10.0))
                    .children(header)
                    .child(body)
            }
            Err(error) => render_error_card(id, &error, p),
        }
    }
}

/// Ensures default reactive values and GPUI `InputState` entities exist for all control nodes.
fn sync_controls(
    local: &Entity<WidgetLocalState>,
    node: &WidgetNode,
    window: &mut Window,
    cx: &mut App,
) {
    local.update(cx, |st, _| seed_initial_controls(st, node));
    sync_search_inputs(local, node, window, cx);
}

fn sync_search_inputs(
    local: &Entity<WidgetLocalState>,
    node: &WidgetNode,
    window: &mut Window,
    cx: &mut App,
) {
    match node {
        WidgetNode::Stack { children, .. }
        | WidgetNode::Grid { children, .. }
        | WidgetNode::Card { children, .. } => {
            for c in children {
                sync_search_inputs(local, c, window, cx);
            }
        }
        WidgetNode::Tabs { tabs, .. } => {
            for t in tabs {
                for c in &t.children {
                    sync_search_inputs(local, c, window, cx);
                }
            }
        }
        WidgetNode::Search {
            bind_key,
            placeholder,
        } => {
            if local.read(cx).search_inputs.contains_key(bind_key) {
                return;
            }
            let ph = placeholder.as_deref().unwrap_or("Filter…").to_owned();
            let k = bind_key.clone();
            local.update(cx, |st, cx| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
                let sub =
                    cx.subscribe_in(&input, window, move |st, inp, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                            st.strings
                                .insert(k.clone(), inp.read(cx).value().to_string());
                            cx.notify();
                        }
                    });
                st.search_inputs.insert(bind_key.clone(), (input, sub));
            });
        }
        _ => {}
    }
}

fn render_header(
    id: &str,
    spec: &WidgetSpec,
    annotations: Option<&WidgetAnnotations<'_>>,
    p: SagePalette,
) -> Option<AnyElement> {
    if spec.title.is_none() && spec.subtitle.is_none() {
        return None;
    }
    let title: Option<AnyElement> = spec.title.clone().map(|title| match annotations {
        Some(ann) => div()
            .w_full()
            .min_w_0()
            .text_size(ui_px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .child(ann.next_selectable_text(format!("widget-hdr-title-{id}"), title))
            .into_any_element(),
        None => words(15.0, p.text_primary, title)
            .font_weight(FontWeight::SEMIBOLD)
            .into_any_element(),
    });
    let subtitle: Option<AnyElement> = spec.subtitle.clone().map(|subtitle| match annotations {
        Some(ann) => div()
            .w_full()
            .min_w_0()
            .text_size(ui_px(12.0))
            .text_color(p.text_muted)
            .child(ann.next_selectable_text(format!("widget-hdr-sub-{id}"), subtitle))
            .into_any_element(),
        None => words(12.0, p.text_muted, subtitle).into_any_element(),
    });
    let header = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(2.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .children(title)
        .children(subtitle);
    let el = match annotations {
        Some(ann) => {
            let label = spec
                .title
                .as_deref()
                .or(spec.subtitle.as_deref())
                .unwrap_or("Overview")
                .to_owned();
            let quote = match (&spec.title, &spec.subtitle) {
                (Some(t), Some(s)) if !s.trim().is_empty() => format!("{t} — {s}"),
                (Some(t), _) => t.clone(),
                (None, Some(s)) => s.clone(),
                (None, None) => "Overview".to_owned(),
            };
            wrap_commentable_block(
                id,
                WidgetBlockMeta {
                    block_kind: "Section",
                    path: "header",
                    label,
                    quote,
                },
                ann.hooks,
                false,
                header,
                p,
            )
        }
        None => header.into_any_element(),
    };
    Some(el)
}

fn render_error_card(id: &str, error: &WidgetSpecError, p: SagePalette) -> Stateful<Div> {
    let title = words(13.0, p.danger, "Invalid widget specification");
    let hint = "Switch to Code view to inspect or fix the widget JSON.";
    v_flex()
        .id(SharedString::from(format!("rp-widget-err-{id}")))
        .debug_selector(|| "rp-widget-error".into())
        .w_full()
        .min_w_0()
        .p(px(12.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(p.danger_surface)
        .border_1()
        .border_color(p.danger)
        .child(
            h_flex()
                .gap(px(6.0))
                .child(tinted_icon(IconName::CircleAlert, 14.0, p.danger))
                .child(title.font_weight(FontWeight::SEMIBOLD)),
        )
        .child(words(12.0, p.text_primary, error.to_string()))
        .child(words(11.0, p.text_muted, hint))
}
