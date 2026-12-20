//! Offline Voice settings page: Parakeet ONNX download/cancel/delete, microphone permission,
//! input device selector, and idle unload preferences in Linear multi-row card grammar.

use std::path::Path;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_voice::{
    MicrophonePermissionStatus as MicPerm, VoicePaths, current_ort_runtime_spec,
    query_microphone_permission, total_disk_bytes,
};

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
    pub(super) ready: bool,
    pub(super) installed_bytes: u64,
    pub(super) expected_bytes: u64,
    pub(super) mic_permission: MicPerm,
}

impl VoiceRuntimeStatus {
    pub(super) fn probe(profile_dir: &Path) -> Self {
        let ort = current_ort_runtime_spec();
        let paths = VoicePaths::new(profile_dir.join("voice"));
        let (ready, installed_bytes) = ort.map_or((false, 0), |s| {
            (paths.is_ready_fast(s), paths.installed_bytes(s))
        });
        Self {
            ort_platform: ort.map(|s| s.platform_id),
            ready,
            installed_bytes,
            expected_bytes: total_disk_bytes(ort),
            mic_permission: query_microphone_permission(),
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
    let ui = view.state.read(cx).voice_state.clone();
    let probe = view.voice_probe.as_ref();
    let supported = probe.is_some_and(|s| s.ort_platform.is_some());
    let ready = probe.is_some_and(|s| s.ready);
    let expected_mb = probe.map_or_else(|| "653 MB".to_owned(), |s| format_mb(s.expected_bytes));
    let mic_perm = probe.map_or(MicPerm::Unknown, |s| s.mic_permission);

    let (badge_label, badge_bg, badge_fg) = if ui.downloading {
        let lbl = if ui.progress.as_ref().is_some_and(|p| p.stage == "verifying") {
            "Verifying…"
        } else {
            "Downloading…"
        };
        (lbl, palette.row_selected, palette.text_secondary)
    } else if view.voice_loading {
        ("Checking…", palette.row_selected, palette.text_muted)
    } else if ready {
        ("Models ready", palette.diff_add_bg, palette.success)
    } else if probe.is_some() && !supported {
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
    let ort_text = if supported {
        "Ready on this device"
    } else if view.voice_loading {
        "Checking device support…"
    } else {
        "Offline speech is not available on this platform"
    };
    let files_text = match probe {
        Some(s) if s.ready => format!("Installed ({})", format_mb(s.installed_bytes)),
        Some(s) => format!(
            "{} / {} on disk",
            format_mb(s.installed_bytes),
            format_mb(s.expected_bytes)
        ),
        None => "Checking local voice cache…".to_owned(),
    };

    let progress_block = ui.downloading.then(|| {
        let (ratio, label) = match &ui.progress {
            Some(p) => {
                let r = if p.total_bytes > 0 {
                    (p.bytes_downloaded as f64 / p.total_bytes as f64).clamp(0.0, 1.0) as f32
                } else {
                    if p.stage == "verifying" { 1.0 } else { 0.05 }
                };
                let f = p.current_file.as_deref().unwrap_or("voice model");
                let text = if p.stage == "verifying" {
                    p.message
                        .clone()
                        .unwrap_or_else(|| "Verifying downloaded files…".into())
                } else if p.total_bytes > 0 {
                    format!(
                        "{f} · {} / {} ({:.0}%)",
                        format_mb(p.bytes_downloaded),
                        format_mb(p.total_bytes),
                        r * 100.0
                    )
                } else {
                    format!("Downloading {f}…")
                };
                (r, text)
            }
            None => (0.02, "Preparing verified HTTPS download…".into()),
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

    let primary_action = if ui.downloading {
        Some(action_button(
            "voice-cancel-download",
            "Cancel",
            IconName::Close,
            false,
            palette,
            cx.listener(|t, _, _, cx| t.cancel_voice_download(cx)),
        ))
    } else if ready {
        Some(action_button(
            "voice-delete-models",
            "Delete models",
            IconName::Delete,
            false,
            palette,
            cx.listener(|t, _, _, cx| t.delete_voice_models(cx)),
        ))
    } else if supported {
        Some(action_button(
            "voice-download",
            format!("Download ({expected_mb})"),
            IconName::ArrowDown,
            view.voice_loading,
            palette,
            cx.listener(|t, _, _, cx| t.start_voice_download(cx)),
        ))
    } else {
        None
    };

    let worker_card = linear_card(palette)
        .child(
            card_row()
                .gap(px(8.0))
                .child(meta_kv("Model", "Offline speech model (multilingual)".to_owned(), palette, &mono))
                .child(meta_kv("Speech Engine", ort_text.to_owned(), palette, &mono))
                .child(meta_kv("Local Cache", files_text, palette, &mono))
                .when_some(progress_block, |el, b| el.child(b))
                .when_some(ui.error.clone(), |el, err| el.child(div().text_size(px(12.0)).text_color(palette.danger).child(err))),
        )
        .child(divider(palette))
        .child(
            card_row().gap(px(8.0)).child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(div().flex_1().min_w(px(200.0)).text_size(px(12.0)).text_color(palette.text_muted).child("Verified offline downloads. Uses no memory until you start dictation."))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .when_some(primary_action, |row, btn| row.child(btn))
                            .child(icon_action_button("voice-refresh", IconName::RefreshCw, "Refresh voice models", view.voice_loading, palette, cx.listener(|t, _, _, cx| t.refresh_voice_status(cx)))),
                    ),
            ),
        );

    let (perm_bg, perm_fg) = match mic_perm {
        MicPerm::Granted => (palette.diff_add_bg, palette.success),
        MicPerm::Denied | MicPerm::Restricted => (palette.danger_surface, palette.danger),
        MicPerm::Unknown | MicPerm::Prompting => (palette.row_selected, palette.text_secondary),
    };
    let perm_btn = match mic_perm {
        MicPerm::Unknown => Some(action_button(
            "voice-request-mic",
            "Allow Microphone",
            IconName::Check,
            view.voice_loading,
            palette,
            cx.listener(|t, _, _, cx| t.request_microphone_permission(cx)),
        )),
        MicPerm::Denied | MicPerm::Prompting => Some(action_button(
            "voice-recheck-mic",
            "Recheck",
            IconName::RefreshCw,
            view.voice_loading,
            palette,
            cx.listener(|t, _, _, cx| t.refresh_voice_status(cx)),
        )),
        MicPerm::Granted | MicPerm::Restricted => None,
    };
    let perm_desc = mic_perm
        .actionable_message()
        .unwrap_or("Microphone access is allowed for offline dictation.");

    let devices = segmented_bar(palette)
        .child(segment_pill(
            "voice-dev-default",
            "System Default",
            None,
            prefs.input_device_id.is_none(),
            SegmentSize::Regular,
            palette,
            cx.listener(|t, _, _, cx| t.update_voice_prefs(cx, |p| p.input_device_id = None)),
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
                        cx.listener(move |t, _, _, cx| {
                            let id = id.clone();
                            t.update_voice_prefs(cx, |p| p.input_device_id = Some(id));
                        }),
                    )
                }),
        );
    let idle = segmented_bar(palette).children(IDLE_UNLOAD_OPTIONS.iter().enumerate().map(
        |(idx, (secs, label))| {
            let target = *secs;
            segment_pill(
                format!("voice-idle-{idx}"),
                *label,
                None,
                prefs.idle_unload_secs == target,
                SegmentSize::Regular,
                palette,
                cx.listener(move |t, _, _, cx| {
                    t.update_voice_prefs(cx, |p| p.idle_unload_secs = target)
                }),
            )
        },
    ));

    let prefs_card = linear_card(palette)
        .child(setting_row(
            "Microphone Access",
            perm_desc,
            palette,
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(status_badge(mic_perm.badge_label(), perm_bg, perm_fg))
                .when_some(perm_btn, |r, b| r.child(b)),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Input Device",
            "Microphone used when starting dictation from the composer.",
            palette,
            devices,
        ))
        .child(divider(palette))
        .child(setting_row(
            "Idle Model Unload",
            "Free speech engine memory automatically after inactivity.",
            palette,
            idle,
        ));

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Voice",
            "Offline speech-to-text models, microphone permissions, and idle memory release.",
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
            Some(
                "Check microphone permission, choose your input device, and configure idle unload.",
            ),
            prefs_card,
            palette,
        ))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn request_microphone_permission(&mut self, cx: &mut Context<Self>) {
        match self.state.read(cx).runtime.request_microphone_permission() {
            Ok(MicPerm::Prompting) => toast(
                &self.state,
                "Allow Sage in the system microphone prompt, then click Recheck.",
                false,
                cx,
            ),
            Ok(_) => {}
            Err(err) => toast(&self.state, err, true, cx),
        }
        self.refresh_voice_status(cx);
    }

    fn update_voice_prefs(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut sage_workbench_store::VoicePreferences),
    ) {
        let mut next = self.voice_prefs.clone();
        mutate(&mut next);
        match self
            .state
            .read(cx)
            .runtime
            .settings()
            .set_voice_preferences(next)
        {
            Ok(saved) => {
                self.voice_prefs = saved;
                cx.notify();
            }
            Err(err) => toast(
                &self.state,
                format!("Failed to save voice settings: {err}"),
                true,
                cx,
            ),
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
        match self.state.read(cx).runtime.delete_voice_models() {
            Ok(()) => {
                toast(&self.state, "Deleted local voice models.", false, cx);
                self.refresh_voice_status(cx);
            }
            Err(err) => toast(&self.state, err, true, cx),
        }
    }
}
