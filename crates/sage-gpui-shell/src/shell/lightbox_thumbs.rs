use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, Image, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, div, img, px,
};
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::image_helpers::{
    decode_data_url_image, decode_workspace_image, image_dimensions,
};
use sage_gpui_core::popover::{BoundsCell, closing};
use sage_gpui_core::state::{LightboxImageItem, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{picks, tinted_icon, words};
use sage_gpui_diagrams::mermaid::zoom_stage::{
    ZoomStageOptions, ZoomStageState, render_zoom_stage,
};
use sage_gpui_diagrams::mermaid::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, DiagramDisplayLayout, DiagramMenu, LightboxHiResKey,
    SavedPicture, ViewportImageCrop, lightbox_diagram_extras, render_image_with_optional_overlay,
};

#[derive(Default)]
pub(super) struct LightboxKeyTrack {
    pub active_key: (usize, String),
    pub natural_size: Option<(f32, f32)>,
    pub hi_res_requested: Option<LightboxHiResKey>,
    pub menu_open: bool,
    pub more_btn_bounds: BoundsCell,
}

pub(super) struct LightboxPicture<'a> {
    pub item: LightboxImageItem,
    pub decoded: Option<&'a Arc<Image>>,
    pub layout: DiagramDisplayLayout,
    pub crop: Option<(f32, f32, f32, f32)>,
    pub stage: &'a Entity<ZoomStageState>,
    pub stage_size: (f32, f32),
    pub track: &'a Entity<LightboxKeyTrack>,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: SagePalette,
}

impl LightboxPicture<'_> {
    pub(super) fn render_stage(&self, window: &Window, cx: &App) -> AnyElement {
        let (item, layout, p) = (&self.item, self.layout, self.palette);
        let extras = lightbox_diagram_extras(item);
        let drawn = item.render_image.as_ref();
        let source = drawn
            .map(|drawn| ImageSource::Render(drawn.clone()))
            .or_else(|| self.decoded.map(|image| ImageSource::Image(image.clone())));
        let content = if let Some(source) = source {
            let crop = self.crop.zip(drawn).map(|(rect, drawn)| {
                let pixels = drawn.size(0);
                ViewportImageCrop {
                    rect,
                    effective_scale: layout.effective_scale,
                    scale_factor: window.scale_factor(),
                    img_px: (pixels.width.0, pixels.height.0),
                }
            });
            let bold = layout.effective_scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD;
            let overlay = extras.and_then(|e| e.text_overlay.clone());
            render_image_with_optional_overlay(
                "lb-stage-img".to_owned(),
                source,
                (layout.display_width, layout.display_height),
                crop,
                overlay.map(|overlay| (overlay, bold)),
            )
        } else {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(tinted_icon(AssetIcon::Images, 28.0, p.text_muted))
                .child(words(13.0, p.text_muted, item.label.clone()))
                .into_any_element()
        };
        let options = ZoomStageOptions {
            id: "lb".into(),
            height: None,
            heights: None,
            base_size: (layout.base_width, layout.base_height),
            default_viewport: self.stage_size,
            shown_scale: layout.effective_scale,
            hit_index: extras.and_then(|e| e.hit_index.clone()),
            backdrop: None,
        };
        let stage = render_zoom_stage(options, self.stage, content, p, window, cx);
        v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .rounded(px(9.0))
            .overflow_hidden()
            .border_1()
            .border_color(p.hairline)
            .child(stage)
            .into_any_element()
    }

    pub(super) fn render_menu(&self, window: &Window, cx: &mut App) -> AnyElement {
        let item = &self.item;
        let has_overlay = lightbox_diagram_extras(item).is_some_and(|e| e.text_overlay.is_some());
        let button_bounds = self.track.read(cx).more_btn_bounds.clone();
        let source = item.diagram_source.as_ref().map(|(source, _)| source);
        let (copy_label, copied, copied_message) = match source {
            Some(source) => ("Copy as code", source, "Copied diagram source"),
            None => (
                "Copy image reference",
                item.data_url.as_ref().unwrap_or(&item.label),
                "Copied image reference",
            ),
        };
        let picture = match &item.diagram_source {
            Some((source, is_raw_svg)) => Some(SavedPicture::Drawing {
                source: source.clone(),
                is_raw_svg: *is_raw_svg,
                shown: (item.render_image.clone()).filter(|_| self.crop.is_none() && !has_overlay),
            }),
            None => self.decoded.cloned().map(SavedPicture::File),
        };
        DiagramMenu {
            menu_id: "lb-more-menu".into(),
            id_prefix: "lb-m".to_owned(),
            button_bounds,
            copy_label,
            copied: copied.clone(),
            copied_message,
            picture,
            stem: item.label.clone(),
            mode_toggle: None,
            artifact_source: source.cloned(),
            state: self.state.clone(),
            palette: self.palette,
            close: Rc::new(closing(self.track, |shown| {
                std::mem::take(&mut shown.menu_open)
            })),
        }
        .render(window, cx)
    }
}

pub(super) fn decode_lightbox_item(
    item: &LightboxImageItem,
    snap: &WorkbenchState,
) -> Option<Arc<Image>> {
    item.decoded
        .clone()
        .or_else(|| item.data_url.as_deref().and_then(decode_data_url_image))
        .or_else(|| {
            let pid = snap.active_project.as_ref()?.id.as_str();
            decode_workspace_image(&snap.runtime, pid, item.resource.as_ref()?)
        })
}

pub(super) fn render_lightbox_thumbs(
    images: &[LightboxImageItem],
    cur: usize,
    current_decoded: Option<&Arc<Image>>,
    state: &Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let thumbs = images.iter().enumerate().map(|(i, item)| {
        let on = i == cur;
        let decoded = item.decoded.as_ref();
        let decoded = decoded.or_else(|| current_decoded.filter(|_| on));
        let drawn = item.render_image.as_ref();
        let picture = drawn
            .map(|drawn| (ImageSource::Render(drawn.clone()), ObjectFit::Contain))
            .or_else(|| Some((ImageSource::Image(decoded?.clone()), ObjectFit::Cover)));
        let mini = match picture {
            Some((source, fit)) => img(source).size_full().object_fit(fit).into_any_element(),
            None => div().size_full().bg(p.row_hover).into_any_element(),
        };
        div()
            .id(SharedString::from(format!("lb-thumb-{i}")))
            .w(px(64.0))
            .h(px(40.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .overflow_hidden()
            .cursor_pointer()
            .border_1()
            .border_color(if on { p.accent } else { p.hairline })
            .opacity(if on { 1.0 } else { 0.55 })
            .hover(|d| d.opacity(1.0))
            .on_click(picks(state, move |s, _, cx| s.show_lightbox_image(i, cx)))
            .child(mini)
    });
    h_flex()
        .id("lb-thumbs-strip")
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .pt(px(2.0))
        .overflow_x_scroll()
        .children(thumbs)
        .into_any_element()
}

pub(super) fn decoded_image_dimensions(image: &Image) -> Option<(f32, f32)> {
    let (w, h) = image_dimensions(image.format(), image.bytes())?;
    Some((w as f32, h as f32))
}
