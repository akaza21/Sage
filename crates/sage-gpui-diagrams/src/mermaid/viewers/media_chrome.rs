//! Toolbar, anchored dismissible `Fit v` zoom & overflow menus (`popover.rs`), and media facts.

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::zoom_pan::ZoomPanState;
use super::super::zoom_stage::ZoomStageState;
use super::ArtifactFile;
use super::media_av::open_media_in_default_app;
use super::media_load::{BackdropMode, LoadedMediaImage, MediaMenu, MediaUiState, keep_backdrop};
use sage_gpui_core::image_helpers::image_facts;
use sage_gpui_core::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds, bounds_tracker,
    closing, popover_surface, render_popover_at,
};
use sage_gpui_core::state::LightboxImageItem;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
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

fn popover_id(id: &str, menu: MediaMenu) -> String {
    match menu {
        MediaMenu::Zoom => format!("{id}-zoom-popover"),
        MediaMenu::Overflow => format!("{id}-overflow-popover"),
    }
}

fn seg(
    id: String,
    lbl: impl Into<SharedString>,
    on: bool,
    p: SagePalette,
    ui: &Entity<MediaUiState>,
    run: impl Fn(&mut MediaUiState, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    segment_pill(
        id,
        lbl,
        None,
        on,
        SegmentSize::Compact,
        p,
        picks(ui, move |u, _, cx| {
            run(u, cx);
            cx.notify();
        }),
    )
}

fn toggle_menu(
    id: String,
    ui: &Entity<MediaUiState>,
    cell: BoundsCell,
    t: MediaMenu,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let ui = ui.clone();
    move |ev, window, cx| {
        cx.stop_propagation();
        let pop_id = popover_id(&id, t);
        let cur_open = ui.read(cx).open_menu == Some(t);
        let open = PopoverDismissRegistry::should_open_on_toggle(&pop_id, cur_open, window, cx);
        let anchor = open.then(|| anchor_from_button_bounds(&cell, ev.position()));
        ui.update(cx, |u, cx| {
            u.open_menu = open.then_some(t);
            u.menu_anchor = anchor;
            cx.notify();
        });
    }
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
    let (zoom_bounds, more_bounds) = (u.zoom_bounds.clone(), u.more_bounds.clone());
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
            |u, _| (u.canvas_mode, u.open_menu, u.menu_anchor) = (false, None, None),
        ))
        .child(seg(
            format!("{id}-view-canvas"),
            can_lbl,
            !foc,
            p,
            ui,
            |u, _| (u.canvas_mode, u.open_menu, u.menu_anchor) = (true, None, None),
        ));
    let bg = |tag, lbl, t| {
        seg(
            format!("{id}-bg-{tag}"),
            lbl,
            cur_bg == t,
            p,
            ui,
            move |u, cx| {
                u.backdrop = if u.backdrop == t {
                    BackdropMode::Auto
                } else {
                    t
                };
                keep_backdrop(&u.place, u.backdrop, cx);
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
            .on_click(toggle_menu(
                id.clone(),
                ui,
                zoom_bounds.clone(),
                MediaMenu::Zoom,
            ));
        let b = if menu == Some(MediaMenu::Zoom) {
            b.bg(p.row_selected)
        } else {
            b
        };
        div().relative().child(b).child(bounds_tracker(zoom_bounds))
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
    let more_btn = ghost_icon_button(sel_m.clone(), IconName::Ellipsis, "More options")
        .debug_selector(|| sel_m)
        .on_click(toggle_menu(
            id.clone(),
            ui,
            more_bounds.clone(),
            MediaMenu::Overflow,
        ));
    let more = div()
        .relative()
        .child(more_btn)
        .child(bounds_tracker(more_bounds));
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
        .rounded_t(px(8.0))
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
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let (id, p) = (&file.id, file.palette);
    let pop_id = popover_id(id, menu);
    let anchor = ui
        .read(cx)
        .menu_anchor
        .unwrap_or(PopoverAnchor::Cursor(0.0, 0.0));
    let (width, card) = match menu {
        MediaMenu::Zoom => {
            let vp = stage.read(cx).viewport;
            let zrow = |tag: String, lbl: &'static str, on, target: Option<f32>| {
                let (st, pid) = (stage.clone(), pop_id.clone());
                MenuRow::new(tag, lbl)
                    .checked(on)
                    .on_pick(&p, ui, move |u, _, cx| {
                        PopoverDismissRegistry::unregister(&pid, cx);
                        st.update(cx, |s, cx| {
                            s.step(
                                |v| match target {
                                    Some(z) => v.zoom_to(z),
                                    None => *v = ZoomPanState::default(),
                                },
                                cx,
                            )
                        });
                        (u.open_menu, u.menu_anchor) = (None, None);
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
            let card = popover_surface(&p)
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
                ));
            (148.0, card.into_any_element())
        }
        MediaMenu::Overflow => {
            let reference: SharedString = loaded
                .and_then(|d| d.local_path.as_ref().map(|p| p.display().to_string()))
                .unwrap_or_else(|| file.text.to_string())
                .into();
            let (st_ref, pid_ref) = (file.state.clone(), pop_id.clone());
            let copy_ref = MenuRow::new(format!("{id}-ov-copy-ref"), "Copy reference / path")
                .icon(IconName::Copy)
                .on_pick(&p, ui, move |u, _, cx| {
                    PopoverDismissRegistry::unregister(&pid_ref, cx);
                    copy_and_toast(&st_ref, reference.clone(), "Copied image reference.", cx);
                    (u.open_menu, u.menu_anchor) = (None, None);
                    cx.notify();
                });
            let expand = loaded.map(|d| {
                let (st_lb, pid_lb) = (file.state.clone(), pop_id.clone());
                let item = LightboxImageItem {
                    label: file.title.clone(),
                    caption: image_facts(d.raw.bytes().len(), d.dimensions),
                    data_url: None,
                    resource: None,
                    decoded: Some(d.raw.clone()),
                    render_image: Some(d.animated.clone()),
                    diagram_source: None,
                    diagram_extras: None,
                };
                MenuRow::new(format!("{id}-ov-lightbox"), "Expand in Lightbox")
                    .icon(IconName::Maximize)
                    .on_pick(&p, ui, move |u, _, cx| {
                        PopoverDismissRegistry::unregister(&pid_lb, cx);
                        st_lb.update(cx, |s, cx| s.open_lightbox(vec![item.clone()], 0, cx));
                        (u.open_menu, u.menu_anchor) = (None, None);
                        cx.notify();
                    })
            });
            let sel = format!("{id}-overflow-menu");
            let card = popover_surface(&p)
                .id(SharedString::from(sel.clone()))
                .debug_selector(|| sel)
                .w(px(196.0))
                .p(px(4.0))
                .child(copy_ref)
                .children(expand);
            (196.0, card.into_any_element())
        }
    };
    render_popover_at(
        pop_id,
        anchor,
        (width, 6.0),
        card,
        closing(ui, |u| {
            u.menu_anchor = None;
            u.open_menu.take().is_some()
        }),
        window,
        cx,
    )
}
