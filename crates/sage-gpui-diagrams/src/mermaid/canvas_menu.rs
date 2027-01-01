use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::IconName;

use super::canvas_header::{DiagramCard, DiagramMode, format_pill};
use super::export::{SavedPicture, export_diagram_svg};
use sage_gpui_core::popover::{
    BoundsCell, anchor_from_button_bounds, closing, popover_surface, render_popover_at,
};
use sage_gpui_core::state::{PendingArtifactFocus, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{MenuRow, copy_and_toast, menu_separator, menu_width};

const MENU_WIDTH_PX: f32 = 224.0;

pub(super) type Toggle = Rc<dyn Fn(&mut App)>;
type WindowAction = Rc<dyn Fn(&Window, &mut App)>;

pub struct DiagramMenu {
    pub menu_id: SharedString,
    pub id_prefix: String,
    pub button_bounds: BoundsCell,
    pub copy_label: &'static str,
    pub copied: String,
    pub copied_message: &'static str,
    pub picture: Option<SavedPicture>,
    pub stem: String,
    pub mode_toggle: Option<(&'static str, Toggle)>,
    pub artifact_source: Option<String>,
    pub state: Entity<WorkbenchState>,
    pub palette: SagePalette,
    pub close: Rc<dyn Fn(&mut App) -> bool>,
}

impl DiagramMenu {
    pub fn render(self, window: &Window, cx: &mut App) -> AnyElement {
        let (p, state) = (self.palette, self.state);
        let anchor = anchor_from_button_bounds(&self.button_bounds, window.mouse_position());
        let has_lower = self.mode_toggle.is_some() || self.artifact_source.is_some();

        let closing = |run: WindowAction| -> WindowAction {
            let close = self.close.clone();
            Rc::new(move |window, cx| {
                close(cx);
                run(window, cx);
            })
        };
        let row = |name: &str, label: &'static str, icon: IconName, run: WindowAction| {
            let run = closing(run);
            MenuRow::new(format!("{}-{name}", self.id_prefix), label)
                .icon(icon)
                .build(&p)
                .on_click(move |_, window, cx| run(window, cx))
        };
        let pill = |label: &'static str, run: WindowAction| {
            let (id, run) = (label.to_ascii_lowercase(), closing(run));
            format_pill(format!("{}-dl-{id}", self.id_prefix), label, p).on_click(
                move |_, window, cx| {
                    cx.stop_propagation();
                    run(window, cx);
                },
            )
        };

        let (copied, message, toasts) = (self.copied, self.copied_message, state.clone());
        let copy = Rc::new(move |_: &Window, cx: &mut App| {
            copy_and_toast(&toasts, copied.clone(), message, cx);
        });
        let copy_image = self.picture.clone().map(|picture| {
            let wb = state.clone();
            let run: WindowAction =
                Rc::new(move |window, cx| picture.copy_image(p.is_dark, &wb, window, cx));
            row("copy-img", "Copy as image", IconName::Copy, run)
        });
        let download = self.picture.map(|picture| {
            let (stem, wb, shown) = (self.stem.clone(), state.clone(), picture.clone());
            let save: WindowAction =
                Rc::new(move |window, cx| shown.save(&stem, p.is_dark, &wb, window, cx));
            let row = row(
                "download",
                "Download image",
                IconName::ArrowDown,
                save.clone(),
            );
            let SavedPicture::Drawing {
                source, is_raw_svg, ..
            } = picture
            else {
                return row;
            };
            let (stem, wb) = (self.stem.clone(), state.clone());
            let save_svg = Rc::new(move |window: &Window, cx: &mut App| {
                export_diagram_svg((&source, is_raw_svg, p.is_dark), &stem, &wb, window, cx);
            });
            row.child(pill("PNG", save)).child(pill("SVG", save_svg))
        });
        let mode = self.mode_toggle.map(|(label, toggle)| {
            row(
                "code",
                label,
                IconName::File,
                Rc::new(move |_, cx| toggle(cx)),
            )
        });
        let artifact = self.artifact_source.map(|source| {
            let open = Rc::new(move |_: &Window, cx: &mut App| {
                let shown = PendingArtifactFocus::DiagramSource(source.clone());
                state.update(cx, |state, cx| {
                    state.close_lightbox(cx);
                    state.open_artifact_in_right_pane(Some(shown), cx);
                });
            });
            row("artifacts", "Open in Artifacts", IconName::PanelRight, open)
        });

        let card = popover_surface(&p)
            .w(px(menu_width(MENU_WIDTH_PX)))
            .p(px(4.0))
            .child(row("copy", self.copy_label, IconName::Copy, copy))
            .children(copy_image)
            .children(download)
            .when(has_lower, |card| card.child(menu_separator(&p)))
            .children(mode)
            .children(artifact)
            .into_any_element();
        let close = self.close.clone();
        let size = (menu_width(MENU_WIDTH_PX), 4.0);
        render_popover_at(
            self.menu_id,
            anchor,
            size,
            card,
            move |cx| close(cx),
            window,
            cx,
        )
    }
}

impl DiagramCard<'_> {
    pub(super) fn render_menu(
        &self,
        mode: DiagramMode,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        let (opts, id, canvas) = (self.opts, &self.opts.id, self.canvas.clone());
        let whole_picture = self
            .entry
            .drawn()
            .filter(|drawn| drawn.text_overlay.is_none());
        let (label, other_mode) = match mode {
            DiagramMode::Diagram => ("Show code", DiagramMode::Source),
            DiagramMode::Source => ("Show diagram", DiagramMode::Diagram),
        };
        DiagramMenu {
            menu_id: self.menu_id(),
            id_prefix: format!("{id}-m"),
            button_bounds: canvas.read(cx).more_btn_bounds.clone(),
            copy_label: "Copy as code",
            copied: opts.source.clone(),
            copied_message: if opts.is_raw_svg {
                "Copied SVG code"
            } else {
                "Copied Mermaid code"
            },
            picture: Some(SavedPicture::Drawing {
                source: opts.source.clone(),
                is_raw_svg: opts.is_raw_svg,
                shown: whole_picture.map(|drawn| drawn.render_image.clone()),
            }),
            stem: opts.stem.clone(),
            mode_toggle: Some((label, self.shows(other_mode))),
            artifact_source: opts.frameless.then(|| opts.source.clone()),
            state: self.state.clone(),
            palette: self.palette,
            close: Rc::new(closing(self.canvas, |canvas| {
                std::mem::take(&mut canvas.menu_open)
            })),
        }
        .render(window, cx)
    }
}
