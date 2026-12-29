//! Drag-and-drop payload and ghost pill for attaching artifacts/images to the chat composer.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, Image, IntoElement, ParentElement as _,
    Render, Styled as _, Window, px,
};
use gpui_component::{Icon, h_flex};

use super::artifact_model::artifact_kind_icon;
use super::artifacts::ChatArtifact;
use crate::theme::SagePalette;
use crate::ui::words;

#[derive(Debug, Clone)]
pub struct ArtifactDragPayload {
    pub artifact_id: String,
    pub title: String,
    pub kind: String,
    pub lang: String,
    pub content: String,
    pub image: Option<Arc<Image>>,
}

impl ArtifactDragPayload {
    pub fn from_chat_artifact(a: &ChatArtifact) -> Self {
        Self {
            artifact_id: a.id.clone(),
            title: a.title.clone(),
            kind: a.kind.to_owned(),
            lang: a.lang.clone(),
            content: a.markdown.clone(),
            image: None,
        }
    }
}

pub(crate) struct ArtifactDragGhost {
    payload: ArtifactDragPayload,
    palette: SagePalette,
}

impl Render for ArtifactDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let icon = artifact_kind_icon(&self.payload.kind, &self.payload.lang);
        let lbl = words(12.0, p.text_primary, format!("@{}", self.payload.title));
        let lbl = lbl
            .font_weight(FontWeight::MEDIUM)
            .max_w(px(220.0))
            .truncate();
        let pill = h_flex()
            .px(px(10.0))
            .py(px(6.0))
            .gap(px(6.0))
            .rounded(px(10.0));
        pill.bg(p.popover)
            .border_1()
            .border_color(p.accent)
            .shadow_md()
            .child(Icon::new(icon).size(px(13.0)).text_color(p.accent_text))
            .child(lbl)
    }
}

pub(crate) fn new_artifact_drag_ghost(
    payload: &ArtifactDragPayload,
    palette: SagePalette,
    cx: &mut App,
) -> Entity<ArtifactDragGhost> {
    let payload = payload.clone();
    cx.new(move |_| ArtifactDragGhost { payload, palette })
}
