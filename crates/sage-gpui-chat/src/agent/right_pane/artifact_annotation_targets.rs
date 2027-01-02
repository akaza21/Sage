use gpui::{Context, Pixels, Point, Window};
use sage_core::artifacts::{SpatialAnchor, format_node_anchor};

use crate::agent::chat_pane::annotations::point_in_pane;
use sage_gpui_diagrams::mermaid::DiagramNodeAnnotate;

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

impl AgentRightPane {
    pub(super) fn open_spatial_artifact_comment(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        spatial: SpatialAnchor,
        screen_point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(screen_point, self.artifact_annotations.preview_bounds.get());
        let label = spatial.format_label();
        let quote = format!("Image {} {label}", spatial.kind_str());
        let anchor_label = format!("v{} · {label}", active_version.max(1));
        let spatial_meta = spatial
            .to_json_string()
            .ok()
            .map(|json| (spatial.kind_str().to_owned(), json));
        let place_key = spatial_meta
            .as_ref()
            .map(|(k, j)| format!("{k}\0{j}"))
            .unwrap_or_else(|| format!("{}\0{label}", spatial.kind_str()));
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label, place_key, pos),
            spatial_meta,
            window,
            cx,
        );
    }

    pub(super) fn open_diagram_node_comment(
        &mut self,
        hit: DiagramNodeAnnotate,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let quote = if hit.label.trim().is_empty() {
            hit.node_id.clone()
        } else {
            hit.label
        };
        let anchor_label = format_node_anchor(&hit.node_id);
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label.clone(), anchor_label, pos),
            None,
            window,
            cx,
        );
    }
}
