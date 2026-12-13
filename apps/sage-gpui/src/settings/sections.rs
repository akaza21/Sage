//! Appearance and Voice sections for `SettingsView`.

use std::path::Path;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_voice::{
    PARAKEET_TDT_V3_DISPLAY_NAME, VoicePaths, current_ort_runtime_spec, total_disk_bytes,
};
use sage_workbench_store::UiTheme;

use super::SettingsView;
use super::ui::{
    action_button, divider, format_mb, meta_kv, section_header, segment_pill, segmented_bar,
    setting_row, status_badge, subcard, toggle_chip,
};
use crate::theme::{DarkThemePreset, SagePalette};

const IDLE_UNLOAD_OPTIONS: &[(Option<u32>, &str)] = &[
    (Some(0), "Immediate"),
    (Some(60), "1 min"),
    (Some(300), "5 min"),
    (Some(900), "15 min"),
    (None, "Never"),
];

#[derive(Debug, Clone)]
pub(super) struct VoiceRuntimeStatus {
    ort_platform: Option<&'static str>,
    ort_library: Option<&'static str>,
    ready: bool,
    installed_bytes: u64,
    expected_bytes: u64,
}

impl VoiceRuntimeStatus {
    /// Probes local `sage-voice` ONNX runtime & model files off the UI thread.
    pub(super) fn probe(profile_dir: &Path) -> Self {
        let ort = current_ort_runtime_spec();
        let paths = VoicePaths::new(profile_dir.join("voice"));
        let (ready, installed_bytes) = match ort {
            Some(spec) => (paths.is_ready_fast(spec), paths.installed_bytes(spec)),
            None => (false, 0),
        };
        Self {
            ort_platform: ort.map(|spec| spec.platform_id),
            ort_library: ort.map(|spec| spec.library_filename),
            ready,
            installed_bytes,
            expected_bytes: total_disk_bytes(ort),
        }
    }
}

pub(super) fn render_appearance(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (active_theme, dark_preset, detected_os, enrichment) = {
        let s = view.state.read(cx);
        (
            s.theme,
            s.dark_preset,
            s.device_prefs.detected_os_name.clone(),
            s.sidebar_enrichment,
        )
    };
    let is_light = active_theme == UiTheme::Light;
    let is_warm_dark = !is_light && dark_preset == DarkThemePreset::Warm;
    let is_orig_dark = !is_light && dark_preset == DarkThemePreset::Original;

    let enrich_row =
        |id: &'static str,
         label: &'static str,
         on: bool,
         toggle: fn(&mut sage_workbench_store::SidebarEnrichment)| {
            let st = view.state.clone();
            toggle_chip(id, label, on, palette, move |_, _, cx| {
                st.update(cx, |s, cx| {
                    let mut next = s.sidebar_enrichment;
                    toggle(&mut next);
                    s.set_sidebar_enrichment(next, cx);
                });
            })
        };
    let save_disabled = view.device_name_input.read(cx).value().trim().is_empty();

    v_flex()
        .gap_4()
        .child(section_header(
            "Appearance",
            "Theme palette, local device identity, and sidebar enrichment.",
            palette,
        ))
        .child(
            subcard(palette).child(setting_row(
                "Theme",
                "Linear Calm warm dark (default), Original cool dark, or crisp Light.",
                palette,
                segmented_bar(palette)
                    .child(segment_pill(
                        "theme-warm-dark",
                        "Warm Dark",
                        Some(IconName::Moon),
                        is_warm_dark,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme_preset(
                                UiTheme::Dark,
                                DarkThemePreset::Warm,
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(segment_pill(
                        "theme-orig-dark",
                        "Original Dark",
                        None,
                        is_orig_dark,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme_preset(
                                UiTheme::Dark,
                                DarkThemePreset::Original,
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(segment_pill(
                        "theme-light",
                        "Light",
                        Some(IconName::Sun),
                        is_light,
                        palette,
                        cx.listener(move |this, _, window, cx| {
                            this.apply_theme_preset(UiTheme::Light, dark_preset, window, cx);
                        }),
                    )),
            )),
        )
        .child(
            subcard(palette)
                .gap_2()
                .child(setting_row(
                    "Local Device Name",
                    "Shown in the composer Work in footer, Overview host row, and sidebar rows.",
                    palette,
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            div()
                                .w(px(160.0))
                                .child(Input::new(&view.device_name_input).small()),
                        )
                        .child(action_button(
                            "dev-name-save",
                            "Save",
                            IconName::Check,
                            save_disabled,
                            palette,
                            cx.listener(|this, _, _, cx| this.save_local_device_name(cx)),
                        ))
                        .child(action_button(
                            "dev-name-reset",
                            "Reset",
                            IconName::Undo,
                            false,
                            palette,
                            cx.listener(|this, _, window, cx| {
                                this.reset_local_device_name(window, cx);
                            }),
                        )),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("Auto-detected from OS: {detected_os}")),
                ),
        )
        .child(
            subcard(palette).child(setting_row(
                "Sidebar Enrichment",
                "Choose which metadata pills appear on Inbox & Done rows.",
                palette,
                h_flex()
                    .gap(px(4.0))
                    .flex_wrap()
                    .child(enrich_row(
                        "enr-proj",
                        "Project",
                        enrichment.show_project,
                        |e| {
                            e.show_project = !e.show_project;
                        },
                    ))
                    .child(enrich_row(
                        "enr-dev",
                        "Device",
                        enrichment.show_device,
                        |e| {
                            e.show_device = !e.show_device;
                        },
                    ))
                    .child(enrich_row("enr-pr", "PR", enrichment.show_pr, |e| {
                        e.show_pr = !e.show_pr;
                    }))
                    .child(enrich_row(
                        "enr-har",
                        "Harness",
                        enrichment.show_harness,
                        |e| e.show_harness = !e.show_harness,
                    ))
                    .child(enrich_row(
                        "enr-diff",
                        "Diff stats",
                        enrichment.show_diff_stats,
                        |e| e.show_diff_stats = !e.show_diff_stats,
                    ))
                    .child(enrich_row(
                        "enr-hov",
                        "Hover overview",
                        enrichment.show_hover_overview,
                        |e| e.show_hover_overview = !e.show_hover_overview,
                    )),
            )),
        )
        .into_any_element()
}

pub(super) fn render_voice(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let prefs = &view.voice_prefs;
    let device = prefs
        .input_device_id
        .as_deref()
        .unwrap_or("System Default")
        .to_owned();

    let (badge_label, badge_bg, badge_fg) = if view.voice_loading {
        ("Checking...", palette.row_selected, palette.text_muted)
    } else if let Some(status) = view.voice_probe.as_ref() {
        if status.ready {
            ("Models ready", palette.diff_add_bg, palette.success)
        } else if status.ort_platform.is_none() {
            (
                "Unsupported platform",
                palette.danger_surface,
                palette.danger,
            )
        } else {
            (
                "Not downloaded",
                palette.row_selected,
                palette.text_secondary,
            )
        }
    } else {
        ("Idle", palette.row_selected, palette.text_muted)
    };

    let ort_text = match view
        .voice_probe
        .as_ref()
        .and_then(|s| s.ort_platform.zip(s.ort_library))
    {
        Some((platform, lib)) => format!("{platform} ({lib})"),
        None if view.voice_loading => "Checking platform support...".to_owned(),
        None => "No prebuilt ONNX runtime for this target".to_owned(),
    };

    let files_text = match view.voice_probe.as_ref() {
        Some(status) if status.ready => {
            format!("Installed ({})", format_mb(status.installed_bytes))
        }
        Some(status) => format!(
            "{} / {} on disk",
            format_mb(status.installed_bytes),
            format_mb(status.expected_bytes)
        ),
        None => "Checking local voice cache...".to_owned(),
    };

    v_flex()
        .gap_4()
        .child(section_header(
            "Voice",
            "Offline Parakeet ONNX speech-to-text status and persisted worker preferences.",
            palette,
        ))
        .child(
            subcard(palette)
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child("sage-voice Worker"),
                        )
                        .child(status_badge(badge_label, badge_bg, badge_fg)),
                )
                .child(divider(palette))
                .child(meta_kv(
                    "Model",
                    format!("{PARAKEET_TDT_V3_DISPLAY_NAME} ({})", prefs.selected_model),
                    palette,
                    &mono,
                ))
                .child(meta_kv("ONNX Runtime", ort_text, palette, &mono))
                .child(meta_kv("Local Cache", files_text, palette, &mono))
                .child(meta_kv("Input Device", device, palette, &mono))
                .child(div().pt_1().text_xs().text_color(palette.text_muted).child(
                    "Runs out-of-process via the built-in sage-voice stdio worker with \
                             zero idle RAM until dictation starts.",
                )),
        )
        .child(
            subcard(palette).child(setting_row(
                "Idle Model Unload",
                "Release ONNX runtime RAM after inactivity (persisted in SQLite).",
                palette,
                segmented_bar(palette).children(IDLE_UNLOAD_OPTIONS.iter().enumerate().map(
                    |(idx, (secs, label))| {
                        let target = *secs;
                        segment_pill(
                            format!("voice-idle-{idx}"),
                            *label,
                            None,
                            prefs.idle_unload_secs == target,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.set_voice_idle_unload(target, cx);
                            }),
                        )
                    },
                )),
            )),
        )
        .into_any_element()
}
