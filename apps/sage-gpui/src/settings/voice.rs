//! Offline Voice settings page: Parakeet ONNX download/cancel/delete, input device selector,
//! and idle unload preferences in Linear multi-row card grammar.

#[path = "voice_permission.rs"]
mod permission;

use gpui::{Context, Div, ParentElement, Styled, div, prelude::FluentBuilder, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_workbench_store::VoicePreferences;

pub(super) use self::permission::VoiceRuntimeStatus;
use super::SettingsView;
use super::rows::{choice_row, error_text, muted_text, page, rows_card, section_with_right};
use super::ui::{
    action_button, card_row, card_section, divider, format_mb, icon_action_button, linear_card,
    meta_kv, status_badge, utilization_bar,
};
use crate::theme::SagePalette;
use crate::ui::toast;

const IDLE_UNLOAD_OPTIONS: [(&str, &str, Option<u32>); 5] = [
    ("voice-idle-0", "Immediate", Some(0)),
    ("voice-idle-1", "1 min", Some(60)),
    ("voice-idle-2", "5 min", Some(300)),
    ("voice-idle-3", "15 min", Some(900)),
    ("voice-idle-4", "Never", None),
];

pub(super) fn render_voice(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let prefs = &view.voice_prefs;
    let voice_ui = view.state.read(cx).voice_state.clone();
    let supported = view
        .voice_probe
        .as_ref()
        .is_some_and(|s| s.ort_platform.is_some());
    let ready = view.voice_probe.as_ref().is_some_and(|s| s.ready);
    let expected_mb = view
        .voice_probe
        .as_ref()
        .map(|s| format_mb(s.expected_bytes))
        .unwrap_or_else(|| "653 MB".to_owned());

    let is_verifying = voice_ui
        .progress
        .as_ref()
        .is_some_and(|p| p.stage == "verifying");
    let (badge_label, badge_bg, badge_fg) = if voice_ui.downloading {
        (
            if is_verifying {
                "Verifying…"
            } else {
                "Downloading…"
            },
            palette.row_selected,
            palette.text_secondary,
        )
    } else if view.voice_loading {
        ("Checking…", palette.row_selected, palette.text_muted)
    } else if ready {
        ("Models ready", palette.diff_add_bg, palette.success)
    } else if view.voice_probe.is_some() && !supported {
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
    };

    let ort_text = match view
        .voice_probe
        .as_ref()
        .and_then(|s| s.ort_platform.zip(s.ort_library))
    {
        Some(_) => "Ready on this device".to_owned(),
        None if view.voice_loading => "Checking device support…".to_owned(),
        None => "Offline speech is not available on this platform".to_owned(),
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
        None => "Checking local voice cache…".to_owned(),
    };

    let progress_block = voice_ui.downloading.then(|| {
        let (ratio, label) = match &voice_ui.progress {
            Some(p) if p.stage == "verifying" => {
                let r = if p.total_bytes > 0 {
                    (p.bytes_downloaded as f64 / p.total_bytes as f64).clamp(0.0, 1.0) as f32
                } else {
                    1.0
                };
                let msg = p
                    .message
                    .clone()
                    .unwrap_or_else(|| "Verifying downloaded files…".to_owned());
                (r, msg)
            }
            Some(p) if p.total_bytes > 0 => {
                let r = (p.bytes_downloaded as f64 / p.total_bytes as f64).clamp(0.0, 1.0) as f32;
                let file = p.current_file.as_deref().unwrap_or("voice model");
                (
                    r,
                    format!(
                        "{file} · {} / {} ({:.0}%)",
                        format_mb(p.bytes_downloaded),
                        format_mb(p.total_bytes),
                        r * 100.0
                    ),
                )
            }
            Some(p) => (
                0.05,
                format!(
                    "Downloading {}…",
                    p.current_file.as_deref().unwrap_or("voice model")
                ),
            ),
            None => (0.02, "Preparing verified HTTPS download…".to_owned()),
        };
        v_flex()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_family(mono.clone())
                    .text_color(palette.text_secondary)
                    .truncate()
                    .child(label),
            )
            .child(utilization_bar(ratio, palette.text_muted, palette))
    });

    let worker_card = linear_card(palette)
        .child(
            card_row()
                .gap(px(8.0))
                .child(meta_kv(
                    "Model",
                    "Offline speech model (multilingual)".to_owned(),
                    palette,
                    &mono,
                ))
                .child(meta_kv("Speech Engine", ort_text, palette, &mono))
                .child(meta_kv("Local Cache", files_text, palette, &mono))
                .when_some(progress_block, |el, block| el.child(block))
                .when_some(voice_ui.error.clone(), |el, err| {
                    el.child(error_text(err, palette))
                }),
        )
        .child(divider(palette))
        .child(
            card_row().gap(px(8.0)).child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        muted_text(
                            px(12.0),
                            "Verified offline downloads. Uses no memory until you start dictation.",
                            palette,
                        )
                        .flex_1()
                        .min_w(px(200.0)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .when(!ready && !voice_ui.downloading && supported, |row| {
                                row.child(action_button(
                                    "voice-download",
                                    format!("Download ({expected_mb})"),
                                    IconName::ArrowDown,
                                    view.voice_loading,
                                    palette,
                                    cx.listener(|this, _, _, cx| this.start_voice_download(cx)),
                                ))
                            })
                            .when(voice_ui.downloading, |row| {
                                row.child(action_button(
                                    "voice-cancel-download",
                                    "Cancel",
                                    IconName::Close,
                                    false,
                                    palette,
                                    cx.listener(|this, _, _, cx| this.cancel_voice_download(cx)),
                                ))
                            })
                            .when(ready && !voice_ui.downloading, |row| {
                                row.child(action_button(
                                    "voice-delete-models",
                                    "Delete models",
                                    IconName::Delete,
                                    false,
                                    palette,
                                    cx.listener(|this, _, _, cx| this.delete_voice_models(cx)),
                                ))
                            })
                            .child(icon_action_button(
                                "voice-refresh",
                                IconName::RefreshCw,
                                "Refresh voice models",
                                view.voice_loading,
                                palette,
                                cx.listener(|this, _, _, cx| this.refresh_voice_status(cx)),
                            )),
                    ),
            ),
        );

    let default_device = (
        "voice-dev-default".to_owned(),
        "System Default".to_owned(),
        None,
    );
    let devices = view
        .voice_devices
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, dev)| {
            let suffix = if dev.is_default { " (default)" } else { "" };
            let label = format!("{}{suffix}", dev.name);
            (format!("voice-dev-{i}"), label, Some(dev.id.clone()))
        });
    let preference_rows = [
        permission::render_permission_row(view, palette, cx),
        choice_row(
            "Input Device",
            "Microphone used when starting dictation from the composer.",
            [default_device].into_iter().chain(devices),
            &prefs.input_device_id,
            palette,
            cx,
            |this, device, _, cx| {
                this.change_voice_prefs("microphone", |p| p.input_device_id = device, cx);
            },
        ),
        choice_row(
            "Idle Model Unload",
            "Free speech engine memory automatically after inactivity.",
            IDLE_UNLOAD_OPTIONS,
            &prefs.idle_unload_secs,
            palette,
            cx,
            |this, secs, _, cx| {
                this.change_voice_prefs("voice settings", |p| p.idle_unload_secs = secs, cx);
            },
        ),
    ];

    page(
        "Voice",
        "Offline speech-to-text models, microphone selection, and idle memory release.",
        palette,
    )
    .child(section_with_right(
        "Speech Engine",
        "Local speech engine status and downloaded voice models.",
        status_badge(badge_label, badge_bg, badge_fg),
        worker_card,
        palette,
    ))
    .child(card_section(
        "Dictation Preferences",
        Some("Choose your input microphone and idle memory release policy."),
        rows_card(preference_rows, palette),
        palette,
    ))
}

impl SettingsView {
    fn change_voice_prefs(
        &mut self,
        what: &str,
        change: impl FnOnce(&mut VoicePreferences),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.voice_prefs.clone();
        change(&mut next);
        let saved = self.settings(cx).set_voice_preferences(next);
        self.keep_saved(what, saved, cx, |this, saved, cx| {
            let runtime = &this.state.read(cx).runtime;
            runtime.set_voice_idle_unload(saved.idle_unload_secs);
            this.voice_prefs = saved;
        });
    }

    pub(super) fn start_voice_download(&mut self, cx: &mut Context<Self>) {
        let res = self.state.update(cx, |s, cx| {
            s.voice_state.error = None;
            let r = s.runtime.start_voice_download();
            if r.is_ok() {
                s.voice_state.downloading = true;
            }
            cx.notify();
            r
        });
        if let Err(err) = res {
            toast(&self.state, err, true, cx);
        }
    }

    pub(super) fn cancel_voice_download(&mut self, cx: &mut Context<Self>) {
        self.state.read(cx).runtime.cancel_voice_download();
        toast(&self.state, "Cancelling voice model download…", false, cx);
    }

    pub(super) fn delete_voice_models(&mut self, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        match rt.delete_voice_models() {
            Ok(()) => {
                toast(&self.state, "Deleted local voice models.", false, cx);
                self.refresh_voice_status(cx);
            }
            Err(err) => toast(&self.state, err, true, cx),
        }
    }
}
