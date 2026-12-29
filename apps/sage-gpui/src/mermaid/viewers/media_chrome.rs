//! Toolbar, `Fit v` zoom & overflow menus (`MenuRow`), and multi-image `Canvas` gallery.

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::zoom_pan::ZoomPanState;
use super::super::zoom_stage::ZoomStageState;
use super::ArtifactFile;
use super::media_load::{
    BackdropMode, LoadedMediaImage, MediaMenu, MediaUiState, open_media_in_default_app,
};
use crate::editor::image_tab::image_facts;
use crate::popover::popover_surface;
use crate::state::LightboxImageItem;
use crate::theme::SagePalette;
use crate::ui::{
    Labeled as _, MenuRow, SegmentSize, copy_and_toast, ghost_icon_button, menu_separator, picks,
    segment_pill, segmented_bar, toast, words,
};

const PRESETS: &[(f32, &str)] = &[
    (0.25, "25%"),
    (0.5, "50%"),
    (1.0, "100%"),
    (1.5, "150%"),
    (2.0, "200%"),
];

fn seg(
    id: String,
    lbl: impl Into<SharedString>,
    on: bool,
    p: SagePalette,
    ui: &Entity<MediaUiState>,
    run: impl Fn(&mut MediaUiState) + 'static,
) -> gpui::Stateful<gpui::Div> {
    segment_pill(
        id,
        lbl,
        None,
        on,
        SegmentSize::Compact,
        p,
        picks(ui, move |u, _, cx| {
            run(u);
            cx.notify();
        }),
    )
}

fn toggle_menu(
    ui: &Entity<MediaUiState>,
    t: MediaMenu,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    picks(ui, move |u, _, cx| {
        cx.stop_propagation();
        u.open_menu = (u.open_menu != Some(t)).then_some(t);
        cx.notify();
    })
}

pub(super) fn render_media_toolbar(
    file: &ArtifactFile,
    loaded: Option<&LoadedMediaImage>,
    ui: &Entity<MediaUiState>,
    stage: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> gpui::Div {
    let (id, u, vp) = (&file.id, ui.read(cx), stage.read(cx).viewport);
    let (foc, cur_bg, menu, playing) = (!u.canvas_mode, u.backdrop, u.open_menu, u.playing);
    let zlbl = if vp.fit_mode {
        "Fit".into()
    } else {
        format!("{}%", (vp.zoom * 100.0).round() as u32)
    };
    let facts = loaded
        .map(|d| image_facts(d.raw.bytes().len(), d.dimensions))
        .unwrap_or_default();
    let n = file.media_ctx.as_ref().map_or(0, |c| c.gallery_items.len());
    let can_lbl = if n > 1 {
        format!("Canvas ({n})")
    } else {
        "Canvas".into()
    };
    let switcher = segmented_bar(p)
        .flex_nowrap()
        .child(seg(
            format!("{id}-view-focused"),
            "Focused",
            foc,
            p,
            ui,
            |u| (u.canvas_mode, u.open_menu) = (false, None),
        ))
        .child(seg(
            format!("{id}-view-canvas"),
            can_lbl,
            !foc,
            p,
            ui,
            |u| (u.canvas_mode, u.open_menu) = (true, None),
        ));
    let bg = |tag, lbl, t| {
        seg(
            format!("{id}-bg-{tag}"),
            lbl,
            cur_bg == t,
            p,
            ui,
            move |u| {
                u.backdrop = if u.backdrop == t {
                    BackdropMode::Auto
                } else {
                    t
                };
            },
        )
    };
    let bgs = foc.then(|| {
        segmented_bar(p)
            .flex_nowrap()
            .child(bg("checker", "Checker", BackdropMode::Checker))
            .child(bg("dark", "Dark", BackdropMode::Dark))
            .child(bg("light", "Light", BackdropMode::Light))
    });
    let play = loaded.filter(|d| d.frame_count > 1 && foc).map(|d| {
        let lbl = if playing {
            format!("Pause ({}f)", d.frame_count)
        } else {
            format!("Play ({}f)", d.frame_count)
        };
        let sel = format!("{id}-anim-toggle");
        Button::new(SharedString::from(sel.clone()))
            .debug_selector(|| sel)
            .xsmall()
            .ghost()
            .label(lbl)
            .on_click(picks(ui, |u, _, cx| {
                u.playing = !u.playing;
                cx.notify();
            }))
    });
    let zoom = foc.then(|| {
        let sel = format!("{id}-zoom-trigger");
        let b = Button::new(SharedString::from(sel.clone()))
            .debug_selector(|| sel)
            .xsmall()
            .ghost()
            .label(format!("{zlbl} \u{25BE}"))
            .on_click(toggle_menu(ui, MediaMenu::Zoom));
        if menu == Some(MediaMenu::Zoom) {
            b.bg(p.row_selected)
        } else {
            b
        }
    });
    let copy = loaded.map(|d| {
        let (img, st, sel) = (d.raw.clone(), file.state.clone(), format!("{id}-img-copy"));
        ghost_icon_button(sel.clone(), IconName::Copy, "Copy image")
            .debug_selector(|| sel)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&img));
                toast(&st, "Copied image to clipboard.", false, cx);
            })
    });
    let dl = loaded.map(|d| {
        let img = d.raw.clone();
        file.export_button("img", img.format().extension(), "image", move || {
            img.bytes().to_vec()
        })
        .label("")
        .icon(AssetIcon::Download)
        .labeled("Download image")
    });
    let open = loaded.map(|d| {
        let (data, st, sel) = (d.clone(), file.state.clone(), format!("{id}-img-open"));
        ghost_icon_button(sel.clone(), IconName::ExternalLink, "Open in Default app")
            .debug_selector(|| sel)
            .on_click(move |_, _, cx| open_media_in_default_app(&data, &st, cx))
    });
    let sel_m = format!("{id}-img-more");
    let more = ghost_icon_button(sel_m.clone(), IconName::Ellipsis, "More options")
        .debug_selector(|| sel_m)
        .on_click(toggle_menu(ui, MediaMenu::Overflow));
    let left = h_flex()
        .flex_wrap()
        .gap(px(6.0))
        .child(switcher)
        .children(bgs)
        .children(play)
        .when(!facts.is_empty(), |r| {
            r.child(words(11.0, p.text_muted, facts))
        });
    let right = h_flex()
        .gap(px(4.0))
        .flex_shrink_0()
        .children(zoom)
        .children(copy)
        .children(open)
        .children(dl)
        .child(more);
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .child(left)
        .child(right)
}

pub(super) fn render_media_menu(
    file: &ArtifactFile,
    loaded: Option<&LoadedMediaImage>,
    menu: MediaMenu,
    ui: &Entity<MediaUiState>,
    stage: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let id = &file.id;
    let card = match menu {
        MediaMenu::Zoom => {
            let vp = stage.read(cx).viewport;
            let zrow = |tag: String, lbl: &'static str, on, target: Option<f32>| {
                let st = stage.clone();
                MenuRow::new(tag, lbl)
                    .checked(on)
                    .on_pick(&p, ui, move |u, _, cx| {
                        st.update(cx, |s, cx| {
                            s.step(
                                |v| match target {
                                    Some(z) => v.zoom_to(z),
                                    None => *v = ZoomPanState::default(),
                                },
                                cx,
                            )
                        });
                        u.open_menu = None;
                        cx.notify();
                    })
            };
            let presets = PRESETS.iter().map(|&(z, l)| {
                zrow(
                    format!("{id}-zoom-{l}"),
                    l,
                    !vp.fit_mode && (vp.zoom - z).abs() < 0.02,
                    Some(z),
                )
            });
            let sel = format!("{id}-zoom-menu");
            popover_surface(&p)
                .id(SharedString::from(sel.clone()))
                .debug_selector(|| sel)
                .w(px(148.0))
                .p(px(4.0))
                .children(presets)
                .child(menu_separator(&p))
                .child(zrow(
                    format!("{id}-zoom-fit"),
                    "Zoom to fit",
                    vp.fit_mode,
                    None,
                ))
        }
        MediaMenu::Overflow => {
            let reference: SharedString = loaded
                .and_then(|d| d.local_path.as_ref().map(|p| p.display().to_string()))
                .unwrap_or_else(|| file.text.to_string())
                .into();
            let st_ref = file.state.clone();
            let copy_ref = MenuRow::new(format!("{id}-ov-copy-ref"), "Copy reference / path")
                .icon(IconName::Copy)
                .on_pick(&p, ui, move |u, _, cx| {
                    copy_and_toast(&st_ref, reference.clone(), "Copied image reference.", cx);
                    u.open_menu = None;
                    cx.notify();
                });
            let expand = loaded.map(|d| {
                let st_lb = file.state.clone();
                let item = LightboxImageItem {
                    label: file.title.clone(),
                    caption: image_facts(d.raw.bytes().len(), d.dimensions),
                    data_url: None,
                    resource: None,
                    decoded: Some(d.raw.clone()),
                    render_image: Some(d.animated.clone()),
                    diagram_source: None,
                    text_overlay: None,
                    hit_index: None,
                };
                MenuRow::new(format!("{id}-ov-lightbox"), "Expand in Lightbox")
                    .icon(IconName::Maximize)
                    .on_pick(&p, ui, move |u, _, cx| {
                        st_lb.update(cx, |s, cx| s.open_lightbox(vec![item.clone()], 0, cx));
                        u.open_menu = None;
                        cx.notify();
                    })
            });
            let sel = format!("{id}-overflow-menu");
            popover_surface(&p)
                .id(SharedString::from(sel.clone()))
                .debug_selector(|| sel)
                .w(px(196.0))
                .p(px(4.0))
                .child(copy_ref)
                .children(expand)
        }
    };
    let ui_out = ui.clone();
    div()
        .absolute()
        .top(px(6.0))
        .right(px(8.0))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(move |_, _, cx| {
            ui_out.update(cx, |u, cx| {
                if u.open_menu.take().is_some() {
                    cx.notify();
                }
            })
        })
        .child(card)
        .into_any_element()
}
