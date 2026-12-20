//! Tier 1 Pure-Rust zero-Chromium declarative native GPUI Widgets & Charts (`kind: "widget"`).
//!
//! Renders validated [`sage_core::widget_spec::WidgetSpec`] JSON using native GPUI elements and
//! `gpui_component::chart` (`BarChart`, `LineChart`, `AreaChart`, `PieChart`) with a bounded
//! 8-entry parse/validate LRU cache, keyed local interaction state, and composer-only actions.

pub mod charts;
mod data_controls;
mod nodes;
mod state;
mod table;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_core::widget_spec::WidgetSpecError;

pub use self::state::{
    CachedWidgetResult, MAX_SPEC_CACHE_ENTRIES, WidgetLocalState, WidgetSpecFingerprint,
    clear_widget_spec_cache, parse_widget_cached, sort_table_row_indices,
    stage_widget_action_prompt,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Entry point wired from `artifact_body.rs` for `ArtifactKind::Widget`.
/// Looks up the bounded LRU parse cache before constructing the view so repaints never copy or
/// re-parse unchanged JSON.
pub fn render_widget_artifact(
    artifact_id: &str,
    json: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let (content_fp, parsed, _) = parse_widget_cached(json);
    WidgetArtifactView {
        artifact_id: artifact_id.to_owned(),
        content_fp,
        parsed,
        state,
        palette: *p,
    }
    .into_any_element()
}

#[derive(IntoElement)]
pub struct WidgetArtifactView {
    pub artifact_id: String,
    pub content_fp: WidgetSpecFingerprint,
    pub parsed: CachedWidgetResult,
    pub state: Entity<WorkbenchState>,
    pub palette: SagePalette,
}

impl RenderOnce for WidgetArtifactView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        let spec = match &self.parsed {
            Ok(spec) => spec,
            Err(err) => return render_error_card(&self.artifact_id, err, &p),
        };

        let local = window.use_keyed_state(
            SharedString::from(format!("sage-widget-state-{}", self.artifact_id)),
            cx,
            |_, _| WidgetLocalState::default(),
        );
        if local.read(cx).content_fp != Some(self.content_fp) {
            local.update(cx, |st, _| st.sync_for_fp(self.content_fp));
        }

        let header = (spec.title.is_some() || spec.subtitle.is_some()).then(|| {
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(2.0))
                .pb(px(6.0))
                .border_b_1()
                .border_color(p.hairline)
                .when_some(spec.title.as_deref(), |d, t| {
                    d.child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child(t.to_owned()),
                    )
                })
                .when_some(spec.subtitle.as_deref(), |d, s| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(p.text_muted)
                            .child(s.to_owned()),
                    )
                })
        });

        let rctx = nodes::RenderCtx {
            artifact_id: &self.artifact_id,
            local: &local,
            state: &self.state,
            p: &p,
        };
        let root_el = nodes::render_node(&spec.root, "0", &rctx, cx);

        v_flex()
            .id(SharedString::from(format!(
                "rp-widget-{}",
                self.artifact_id
            )))
            .debug_selector(|| "rp-widget-root".into())
            .w_full()
            .min_w_0()
            .gap(px(10.0))
            .when_some(header, |d, h| d.child(h))
            .child(root_el)
            .into_any_element()
    }
}

fn render_error_card(artifact_id: &str, err: &WidgetSpecError, p: &SagePalette) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!("rp-widget-err-{artifact_id}")))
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
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(14.0))
                        .text_color(p.danger),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.danger)
                        .child("Invalid widget specification"),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(p.text_primary)
                .child(err.to_string()),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child("Switch to Code view to inspect or fix the widget JSON."),
        )
        .into_any_element()
}
