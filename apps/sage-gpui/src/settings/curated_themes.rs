//! Cohesive curated first-class Themes for Settings -> Appearance and Onboarding Step 1.
//! Each theme pairs a surface palette with a harmonious accent so every preset looks
//! intentional out of the box without raw manual accent swatch tweaking.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px, rgb,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_workbench_store::UiTheme;

use super::rows::{muted_text, row_title};
use crate::theme::{DarkThemePreset, SagePalette};
use crate::ui::KeyboardStop as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuratedTheme {
    pub id: &'static str,
    pub label: &'static str,
    pub caption: &'static str,
    pub ui_theme: UiTheme,
    pub dark_preset: DarkThemePreset,
    pub dark_accent_hex: &'static str,
    pub light_accent_hex: &'static str,
    pub shell_rgb: u32,
    pub surface_rgb: u32,
    pub accent_rgb: u32,
}

const CHARCOAL: CuratedTheme = CuratedTheme {
    id: "linear-charcoal",
    label: "Linear Charcoal",
    caption: "Deep charcoal & blue",
    ui_theme: UiTheme::Dark,
    dark_preset: DarkThemePreset::Warm,
    dark_accent_hex: "#4B8CE6",
    light_accent_hex: "#2563EB",
    shell_rgb: 0x09090A,
    surface_rgb: 0x1A1A1B,
    accent_rgb: 0x4B8CE6,
};

pub const CURATED_THEMES: &[CuratedTheme] = &[
    CHARCOAL,
    CuratedTheme {
        id: "obsidian",
        label: "Obsidian",
        caption: "Pitch black & violet",
        dark_preset: DarkThemePreset::Original,
        dark_accent_hex: "#A78BFA",
        light_accent_hex: "#7C3AED",
        shell_rgb: 0x070708,
        surface_rgb: 0x131317,
        accent_rgb: 0xA78BFA,
        ..CHARCOAL
    },
    CuratedTheme {
        id: "warm-slate",
        label: "Warm Slate",
        caption: "Warm stone & emerald",
        dark_accent_hex: "#34D399",
        light_accent_hex: "#059669",
        accent_rgb: 0x34D399,
        ..CHARCOAL
    },
    CuratedTheme {
        id: "light",
        label: "Light",
        caption: "Crisp daylight paper",
        ui_theme: UiTheme::Light,
        shell_rgb: 0xF4F4F5,
        surface_rgb: 0xFFFFFF,
        accent_rgb: 0x2563EB,
        ..CHARCOAL
    },
    CuratedTheme {
        id: "system",
        label: "System",
        caption: "Match OS appearance",
        ui_theme: UiTheme::System,
        surface_rgb: 0xF4F4F5,
        ..CHARCOAL
    },
];

/// Resolves the active curated theme ID from persisted theme + dark preset + dark accent.
pub fn active_curated_theme_id(
    theme: UiTheme,
    dark_preset: DarkThemePreset,
    dark_accent_hex: &str,
) -> &'static str {
    match theme {
        UiTheme::Light => "light",
        UiTheme::System => "system",
        UiTheme::Dark => match dark_preset {
            DarkThemePreset::Original => "obsidian",
            DarkThemePreset::Warm => {
                if dark_accent_hex.trim().eq_ignore_ascii_case("#34D399") {
                    "warm-slate"
                } else {
                    "linear-charcoal"
                }
            }
        },
    }
}

/// Minimum theme card track width (`>= 96 px` mini preview + `16 px` padding + breathing room).
const CURATED_THEME_CARD_MIN_W: f32 = 120.0;
const THEME_GRID_GAP: f32 = 10.0;

/// Picks an equal-track column count (`3`, `2`, or `1`) from the grid's laid-out width so
/// every card (including `System` on the trailing row) shares identical width and stays
/// `>= CURATED_THEME_CARD_MIN_W`.
pub(crate) fn curated_theme_grid_cols(available_w: f32) -> u16 {
    if available_w >= CURATED_THEME_CARD_MIN_W * 3.0 + THEME_GRID_GAP * 2.0 {
        3
    } else if available_w >= CURATED_THEME_CARD_MIN_W * 2.0 + THEME_GRID_GAP {
        2
    } else {
        1
    }
}

/// Renders the 5 cohesive curated theme cards in a responsive equal-track grid (`3` / `2` / `1`
/// columns) sized from the grid's actual laid-out width (not viewport chrome estimates).
/// Calls `on_cols_change` on the next frame only when the column count changes (zero layout loop).
pub(crate) fn render_curated_theme_grid(
    id_prefix: &'static str,
    active_id: &str,
    cols: u16,
    palette: SagePalette,
    on_cols_change: impl Fn(u16, &mut App) + 'static,
    on_select: impl Fn(CuratedTheme, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let cols = cols.clamp(1, 3);
    let on_cols_change = Rc::new(on_cols_change);
    let width_probe = canvas(
        move |bounds, _, cx| {
            let cur_w = f32::from(bounds.size.width);
            if cur_w <= 1.0 {
                return;
            }
            let next = curated_theme_grid_cols(cur_w);
            if next != cols {
                let cb = Rc::clone(&on_cols_change);
                cx.defer(move |cx| cb(next, cx));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();

    div()
        .relative()
        .w_full()
        .child(width_probe)
        .child(
            div()
                .grid()
                .grid_cols(cols)
                .w_full()
                .gap(px(THEME_GRID_GAP))
                .children(CURATED_THEMES.iter().copied().map(|theme| {
                    let selected = active_id == theme.id;
                    let cb = on_select.clone();
                    render_theme_tile(id_prefix, theme, selected, palette, move |win, cx| {
                        cb(theme, win, cx);
                    })
                })),
        )
        .into_any_element()
}

fn render_preview(theme: CuratedTheme, palette: SagePalette) -> Div {
    let bar = |height: f32, color: u32| div().h(px(height)).rounded_full().bg(rgb(color));
    let frame = h_flex()
        .w_full()
        .h(px(46.0))
        .rounded(px(6.0))
        .overflow_hidden()
        .border_1()
        .border_color(palette.hairline);
    let surface = |color| {
        let surface = v_flex().h_full().bg(rgb(color)).p(px(6.0));
        surface.justify_between()
    };
    if theme.ui_theme == UiTheme::System {
        let half = |color, line, accent| {
            surface(color)
                .w_1_2()
                .child(bar(4.0, line).w(px(22.0)))
                .child(bar(5.0, accent).w(px(14.0)))
        };
        return frame
            .child(half(theme.shell_rgb, 0x3F3F46, theme.accent_rgb))
            .child(half(theme.surface_rgb, 0xD4D4D8, 0x2563EB));
    }
    let (line, muted_line) = match theme.ui_theme {
        UiTheme::Light => (0xD4D4DA, 0xE6E6EA),
        _ => (0x323236, 0x26262A),
    };
    frame
        .bg(rgb(theme.shell_rgb))
        .child(
            v_flex()
                .w(px(26.0))
                .h_full()
                .bg(rgb(theme.shell_rgb))
                .border_r_1()
                .border_color(rgb(muted_line))
                .p(px(5.0))
                .gap(px(4.0))
                .child(bar(3.5, line).w_full())
                .child(bar(3.5, muted_line).w(px(12.0))),
        )
        .child(
            surface(theme.surface_rgb)
                .flex_1()
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(bar(6.0, theme.accent_rgb).w(px(6.0)))
                        .child(bar(4.0, line).w(px(28.0))),
                )
                .child(bar(4.0, muted_line).w(px(42.0))),
        )
}

fn render_theme_tile(
    id_prefix: &'static str,
    theme: CuratedTheme,
    selected: bool,
    palette: SagePalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let tile_id = SharedString::from(format!("{id_prefix}-{}", theme.id));
    let tile_sel = tile_id.clone();
    v_flex()
        .id(tile_id)
        .debug_selector(move || tile_sel.to_string())
        .w_full()
        .min_w_0()
        .p(px(8.0))
        .gap(px(7.0))
        .rounded(px(9.0))
        .border_1()
        .cursor_pointer()
        .choice_stop(theme.label, selected, &palette)
        .when(selected, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
        })
        .when(!selected, |el| {
            el.bg(palette.card)
                .border_color(palette.hairline)
                .hover(move |s| {
                    s.bg(palette.row_hover)
                        .border_color(palette.hairline_strong)
                })
        })
        .on_click(move |_, win, cx| on_click(win, cx))
        .child(render_preview(theme, palette))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            row_title(theme.label, palette)
                                .text_size(px(12.0))
                                .truncate(),
                        )
                        .child(muted_text(px(10.5), theme.caption, palette).truncate()),
                )
                .when(selected, |row| {
                    row.child(
                        div()
                            .size(px(15.0))
                            .rounded_full()
                            .bg(palette.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                Icon::new(IconName::Check)
                                    .size(px(9.5))
                                    .text_color(palette.text_inverse),
                            ),
                    )
                }),
        )
        .into_any_element()
}
