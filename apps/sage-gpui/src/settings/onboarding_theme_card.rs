//! Pure leaf onboarding cards for Step 1 (Curated Theme preview picker) and
//! Step 3 (Local device name + optional workspace folder), kept focused under `settings/`.

use gpui::{
    AnyElement, App, ClickEvent, Entity, IntoElement, ParentElement as _, Styled as _, Window, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::UiTheme;

use super::curated_themes::{CuratedTheme, active_curated_theme_id, render_curated_theme_grid};
use super::onboarding_ui::{headline, icon_title, onboarding_pill_btn};
use super::rows::{input_well, muted_text};
use super::ui::{card_row, card_section, linear_card};
use crate::theme::{DarkThemePreset, SagePalette};

pub(crate) fn render_theme_preview_card(
    active_theme: UiTheme,
    dark_preset: DarkThemePreset,
    dark_accent_hex: &str,
    theme_grid_cols: u16,
    palette: SagePalette,
    on_cols_change: impl Fn(u16, &mut App) + 'static,
    on_curated: impl Fn(CuratedTheme, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let active_id = active_curated_theme_id(active_theme, dark_preset, dark_accent_hex);
    let card = linear_card(palette).child(card_row().child(render_curated_theme_grid(
        "ob-theme",
        active_id,
        theme_grid_cols,
        palette,
        on_cols_change,
        on_curated,
    )));
    card_section(
        "Choose a Theme",
        Some("Previewed live across the workbench — you can switch anytime in Settings."),
        card,
        palette,
    )
    .into_any_element()
}

pub(crate) fn render_device_card(
    device_input: &Entity<InputState>,
    detected_os: &str,
    palette: SagePalette,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    linear_card(palette)
        .child(
            card_row()
                .gap(px(10.0))
                .child(icon_title(AssetIcon::Laptop, "Local device name", palette))
                .child(muted_text(
                    px(12.0),
                    format!(
                        "Shown in the composer footer and thread lists. Auto-detected: {detected_os}."
                    ),
                    palette,
                ))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            input_well(Input::new(device_input), palette.well(), palette)
                                .flex_1()
                                .min_w_0()
                                .px(px(10.0)),
                        )
                        .child(onboarding_pill_btn(
                            "onboard-reset-device",
                            "Reset",
                            Some(IconName::Undo),
                            false,
                            palette,
                            on_reset,
                        )),
                ),
        )
        .into_any_element()
}

pub(crate) fn sort_onboarding_harnesses(harnesses: &mut [sage_domain::harness::HarnessDefinition]) {
    harnesses.sort_by_key(|h| {
        let primary_rank = match h.id.as_str() {
            "claude-code" => 0u8,
            "codex" => 1,
            "antigravity" => 2,
            "pi" => 3,
            "opencode" => 4,
            _ => 5,
        };
        let ready_rank = match h.install_state.as_str() {
            "available" => 0u8,
            "detecting" => 1,
            "unavailable" => 2,
            _ => 3,
        };
        (primary_rank >= 5, ready_rank, primary_rank)
    });
}

pub(crate) fn render_harnesses_step_header(
    ready_count: usize,
    palette: SagePalette,
    on_custom_acp: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(220.0))
                .gap(px(2.0))
                .child(headline(15.0, "Connect your local agents", palette))
                .child(muted_text(
                    px(12.0),
                    format!(
                        "{ready_count} ready locally. Toggle availability, sign in, or pick your default."
                    ),
                    palette,
                )),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(onboarding_pill_btn(
                    "onboard-custom-acp",
                    "Custom agents…",
                    Some(IconName::Plus),
                    false,
                    palette,
                    on_custom_acp,
                ))
                .child(onboarding_pill_btn(
                    "onboard-refresh",
                    "Refresh",
                    Some(IconName::RefreshCw),
                    false,
                    palette,
                    on_refresh,
                )),
        )
        .into_any_element()
}

pub(crate) fn render_workspace_card(
    projects_count: usize,
    palette: SagePalette,
    on_open_folder: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    linear_card(palette)
        .child(
            card_row()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(icon_title(
                            IconName::FolderOpen,
                            "Add your first workspace folder (optional)",
                            palette,
                        ))
                        .child(onboarding_pill_btn(
                            "onboard-open-folder",
                            "Open folder…",
                            Some(IconName::FolderOpen),
                            false,
                            palette,
                            on_open_folder,
                        )),
                )
                .child(muted_text(
                    px(12.0),
                    if projects_count > 0 {
                        format!(
                            "{projects_count} workspace folder ready. You can switch or add more anytime."
                        )
                    } else {
                        "Or start projectless right away — you can attach a folder to any chat later."
                            .to_owned()
                    },
                    palette,
                )),
        )
        .into_any_element()
}
