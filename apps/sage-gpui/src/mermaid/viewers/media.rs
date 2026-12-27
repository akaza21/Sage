use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, IntoElement, ObjectFit, ParentElement as _, RenderOnce, SharedString,
    Styled as _, StyledImage as _, Window, div, img, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};

use super::super::normalize::compute_diagram_display_layout;
use super::super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use super::ArtifactFile;
use crate::agent::chat_pane::decode_data_url_image;
use crate::editor::image_tab::{image_dimensions, image_facts, render_checkerboard_backdrop};
use crate::state::LightboxImageItem;
use crate::theme::ui_px;
use crate::ui::ghost_icon_button;

const STAGE: (f32, f32) = (640.0, 380.0);

pub(super) struct ImageViewer(pub ArtifactFile);

impl RenderOnce for ImageViewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (file, p) = (&self.0, self.0.palette);
        let id = &file.id;
        let keyed = |name: &str| SharedString::from(format!("img-{name}-{id}"));
        let data_url = Some(file.text.trim()).filter(|text| text.starts_with("data:"));
        let mut hasher = DefaultHasher::new();
        data_url.hash(&mut hasher);
        let image = keyed(&format!("decoded-{}", hasher.finish()));
        let image =
            window.use_keyed_state(image, cx, |_, _| data_url.and_then(decode_data_url_image));
        let image = image.read(cx).clone();
        let stage = window.use_keyed_state(keyed("stage"), cx, |_, _| ZoomStageState::default());
        let grid = window.use_keyed_state(keyed("grid"), cx, |_, _| false);
        let has_grid = *grid.read(cx);

        let size = image
            .as_ref()
            .and_then(|image| image_dimensions(image.format(), image.bytes()));
        let facts = image_facts(image.as_ref().map_or(0, |image| image.bytes().len()), size);
        let enlarged = image.clone().map(|image| LightboxImageItem {
            label: file.title.clone(),
            caption: facts.clone(),
            data_url: data_url.map(str::to_owned),
            resource: None,
            decoded: Some(image),
            render_image: None,
            diagram_source: None,
            text_overlay: None,
            hit_index: None,
        });
        let expand = enlarged.map(|enlarged| {
            let state = file.state.clone();
            let id = format!("{id}-img-lb");
            ghost_icon_button(id, IconName::Maximize, "Expand in Lightbox").on_click(
                move |_, _, cx| {
                    let shown = vec![enlarged.clone()];
                    state.update(cx, |state, cx| state.open_lightbox(shown, 0, cx));
                },
            )
        });
        let export = image.clone().map(|image| {
            let extension = image.format().extension();
            file.export_button("img", extension, "image", move || image.bytes().to_vec())
        });
        let reference = data_url.unwrap_or(&file.title).to_owned();
        let tools = h_flex()
            .gap(px(4.0))
            .child(
                Button::new(SharedString::from(format!("{id}-img-grid")))
                    .xsmall()
                    .ghost()
                    .label("Grid")
                    .on_click(move |_, _, cx| {
                        grid.update(cx, |grid, cx| {
                            *grid = !*grid;
                            cx.notify();
                        });
                    }),
            )
            .child(file.copy_button(
                "img",
                "Copy image reference",
                reference.into(),
                "Copied image reference",
            ))
            .children(export)
            .children(expand);
        let header = file.header("IMAGE", facts, tools).bg(p.subcard);

        let (viewport, room) = {
            let stage = stage.read(cx);
            let room = stage.bounds.get().map_or(STAGE, |bounds| {
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                (w.max(160.0), h.max(120.0))
            });
            (stage.viewport, room)
        };
        let (w, h) = size.map_or((640.0, 360.0), |(w, h)| (w as f32, h as f32));
        let (fits, zoom) = (viewport.fit_mode, viewport.zoom);
        let shown_scale = compute_diagram_display_layout(w, h, room, fits, zoom).effective_scale;
        let picture: AnyElement = match image {
            Some(image) => {
                let picture = img(image)
                    .debug_selector(|| format!("{id}-img"))
                    .object_fit(ObjectFit::Contain);
                let picture = if fits {
                    picture.size_full()
                } else {
                    picture.w(px(w * zoom)).h(px(h * zoom)).flex_shrink_0()
                };
                picture.into_any_element()
            }
            None => div()
                .text_size(ui_px(12.0))
                .text_color(p.text_muted)
                .child("Image preview unavailable.")
                .into_any_element(),
        };
        let options = ZoomStageOptions {
            id: id.clone(),
            height: Some(STAGE.1),
            max_height: None,
            base_size: (w, h),
            default_viewport: STAGE,
            shown_scale,
            hit_index: None,
            backdrop: has_grid.then(|| render_checkerboard_backdrop(p)),
        };
        let stage = render_zoom_stage(options, &stage, picture, p, window, cx);
        file.card().overflow_hidden().child(header).child(stage)
    }
}
