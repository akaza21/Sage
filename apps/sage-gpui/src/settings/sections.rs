//! Appearance and Voice sections for `SettingsView`.

use std::path::Path;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_voice::{
    PARAKEET_TDT_V3_DISPLAY_NAME, VoicePaths, current_ort_runtime_spec, total_disk_bytes,
};
use sage_workbench_store::UiTheme;

use super::SettingsView;
use super::ui::{
    divider, format_mb, meta_kv, section_header, segment_pill, segmented_bar, setting_row,
    status_badge, subcard, switch_control,
};
use crate::theme::SagePalette;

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
    let (active_theme, show_status_bar, show_timestamps, show_badges, auto_pin) = {
        let s = view.state.read(cx);
        (
            s.theme,
            s.show_editor_status_bar,
            s.sidebar_show_timestamps,
            s.sidebar_show_badges,
            s.sidebar_auto_pin,
        )
    };

    v_flex()
        .gap_4()
        .child(section_header(
            "Appearance",
            "Theme palette, editor chrome, and sidebar display preferences.",
            palette,
        ))
        .child(
            subcard(palette).child(setting_row(
                "Theme",
                "Switch between warm Sage Dark and crisp Sage Light palettes.",
                palette,
                segmented_bar(palette)
                    .child(segment_pill(
                        "theme-dark",
                        "Dark",
                        Some(IconName::Moon),
                        active_theme != UiTheme::Light,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme(UiTheme::Dark, window, cx);
                        }),
                    ))
                    .child(segment_pill(
                        "theme-light",
                        "Light",
                        Some(IconName::Sun),
                        active_theme == UiTheme::Light,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme(UiTheme::Light, window, cx);
                        }),
                    )),
            )),
        )
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Editor Status Bar",
                    "Show cursor position, language, and file metadata in Editor mode.",
                    palette,
                    switch_control(
                        "appearance-editor-status-bar",
                        show_status_bar,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_state_bool(|s| &mut s.show_editor_status_bar, cx);
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Sidebar Timestamps",
                    "Show relative last-updated timestamps on Agent sidebar chat rows.",
                    palette,
                    switch_control(
                        "appearance-sidebar-timestamps",
                        show_timestamps,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_state_bool(|s| &mut s.sidebar_show_timestamps, cx);
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Sidebar Status Badges",
                    "Show running, approval, and unread status indicators on chat rows.",
                    palette,
                    switch_control(
                        "appearance-sidebar-badges",
                        show_badges,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_state_bool(|s| &mut s.sidebar_show_badges, cx);
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Auto-Pin Active Chats",
                    "Automatically pin chats to the top of the sidebar when you send a message.",
                    palette,
                    switch_control(
                        "appearance-sidebar-auto-pin",
                        auto_pin,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_state_bool(|s| &mut s.sidebar_auto_pin, cx);
                        }),
                    ),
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
