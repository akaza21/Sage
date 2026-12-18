//! Offline Voice settings page: Parakeet ONNX download/cancel/delete, input device selector,
//! and idle unload preferences in Linear multi-row card grammar.

use std::path::Path;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_voice::{VoicePaths, current_ort_runtime_spec, total_disk_bytes};

use super::SettingsView;
use super::ui::{
    SegmentSize, action_button, card_row, card_section, divider, format_mb, icon_action_button,
    linear_card, meta_kv, section_header, segment_pill, segmented_bar, setting_row, status_badge,
    subsection_header_with_right, utilization_bar,
};
use crate::theme::SagePalette;
use crate::ui::toast;

const IDLE_UNLOAD_OPTIONS: &[(Option<u32>, &str)] = &[
    (Some(0), "Immediate"),
    (Some(60), "1 min"),
    (Some(300), "5 min"),
    (Some(900), "15 min"),
    (None, "Never"),
];

#[derive(Debug, Clone)]
pub(super) struct VoiceRuntimeStatus {
    pub(super) ort_platform: Option<&'static str>,
    pub(super) ort_library: Option<&'static str>,
    pub(super) ready: bool,
    pub(super) installed_bytes: u64,
    pub(super) expected_bytes: u64,
}

impl VoiceRuntimeStatus {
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

pub(super) fn render_voice(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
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
                    el.child(div().text_size(px(12.0)).text_color(palette.danger).child(err))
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
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child("Verified offline downloads. Uses no memory until you start dictation."),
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

    let prefs_card = linear_card(palette)
        .child(setting_row(
            "Input Device",
            "Microphone used when starting dictation from the composer.",
            palette,
            segmented_bar(palette)
                .child(segment_pill(
                    "voice-dev-default",
                    "System Default",
                    None,
                    prefs.input_device_id.is_none(),
                    SegmentSize::Regular,
                    palette,
                    cx.listener(|this, _, _, cx| this.select_voice_input_device(None, cx)),
                ))
                .children(
                    view.voice_devices
                        .iter()
                        .take(6)
                        .enumerate()
                        .map(|(i, dev)| {
                            let id = dev.id.clone();
                            let active = prefs.input_device_id.as_deref() == Some(dev.id.as_str());
                            let label = if dev.is_default {
                                format!("{} (default)", dev.name)
                            } else {
                                dev.name.clone()
                            };
                            segment_pill(
                                format!("voice-dev-{i}"),
                                label,
                                None,
                                active,
                                SegmentSize::Regular,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.select_voice_input_device(Some(id.clone()), cx);
                                }),
                            )
                        }),
                ),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Idle Model Unload",
            "Free speech engine memory automatically after inactivity.",
            palette,
            segmented_bar(palette).children(IDLE_UNLOAD_OPTIONS.iter().enumerate().map(
                |(idx, (secs, label))| {
                    let target = *secs;
                    segment_pill(
                        format!("voice-idle-{idx}"),
                        *label,
                        None,
                        prefs.idle_unload_secs == target,
                        SegmentSize::Regular,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.set_voice_idle_unload(target, cx);
                        }),
                    )
                },
            )),
        ));

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Voice",
            "Offline speech-to-text models, microphone selection, and idle memory release.",
            palette,
        ))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.0))
                .child(subsection_header_with_right(
                    "Speech Engine",
                    Some("Local speech engine status and downloaded voice models.".into()),
                    status_badge(badge_label, badge_bg, badge_fg),
                    palette,
                ))
                .child(worker_card),
        )
        .child(card_section(
            "Dictation Preferences",
            Some("Choose your input microphone and idle memory release policy."),
            prefs_card,
            palette,
        ))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn set_voice_idle_unload(
        &mut self,
        idle_unload_secs: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut next = self.voice_prefs.clone();
        next.idle_unload_secs = idle_unload_secs;
        match runtime.settings().set_voice_preferences(next) {
            Ok(saved) => {
                self.voice_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save voice settings: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
    }

    pub(super) fn select_voice_input_device(
        &mut self,
        device_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut next = self.voice_prefs.clone();
        next.input_device_id = device_id;
        match runtime.settings().set_voice_preferences(next) {
            Ok(saved) => {
                self.voice_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save microphone: {err}");
                toast(&self.state, msg, true, cx)
            }
        }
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
