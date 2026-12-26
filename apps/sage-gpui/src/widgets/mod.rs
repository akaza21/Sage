mod charts;
mod controls;
mod nodes;
mod state;
mod table;

use gpui::{
    AnyElement, App, Div, Entity, FontWeight, SharedString, Stateful, Window, prelude::*, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use sage_core::widget_spec::{WidgetSpec, WidgetSpecError};

use self::nodes::Painter;
use self::state::WidgetLocalState;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{tinted_icon, words};

pub fn render_widget_artifact(
    artifact_id: &str,
    json: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    WidgetArtifactView {
        artifact_id: artifact_id.to_owned(),
        json: json.to_owned(),
        state,
        palette: *p,
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct WidgetArtifactView {
    artifact_id: String,
    json: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for WidgetArtifactView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, p) = (&self.artifact_id, self.palette);
        let key = SharedString::from(format!("sage-widget-state-{id}"));
        let local = window.use_keyed_state(key, cx, |_, _| WidgetLocalState::default());
        match local.update(cx, |local, _| local.spec_of(&self.json)) {
            Ok(spec) => {
                let painter = Painter {
                    artifact_id: id,
                    local: &local,
                    state: &self.state,
                    p,
                    cx,
                };
                v_flex()
                    .id(SharedString::from(format!("rp-widget-{id}")))
                    .debug_selector(|| "rp-widget-root".into())
                    .w_full()
                    .min_w_0()
                    .gap(px(10.0))
                    .children(render_header(&spec, p))
                    .child(painter.node(&spec.root, "0"))
            }
            Err(error) => render_error_card(id, &error, p),
        }
    }
}

fn render_header(spec: &WidgetSpec, p: SagePalette) -> Option<impl IntoElement> {
    let title = spec
        .title
        .clone()
        .map(|title| words(15.0, p.text_primary, title).font_weight(FontWeight::SEMIBOLD));
    let subtitle = spec.subtitle.clone();
    let subtitle = subtitle.map(|subtitle| words(12.0, p.text_muted, subtitle));
    (title.is_some() || subtitle.is_some()).then(|| {
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(2.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(p.hairline)
            .children(title)
            .children(subtitle)
    })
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
                .child(tinted_icon(IconName::TriangleAlert, 14.0, p.danger))
                .child(title.font_weight(FontWeight::SEMIBOLD)),
        )
        .child(words(12.0, p.text_primary, error.to_string()))
        .child(words(11.0, p.text_muted, hint))
}
