#[path = "voice_models.rs"]
mod models;
#[path = "voice_permission.rs"]
mod permission;

use gpui::{App, Context, Div, Entity, ParentElement, Styled, px};
use gpui_component::IconName;
use sage_voice::{RECOMMENDED_VOICE_MODEL, VoiceModel};
use sage_workbench_store::VoicePreferences;

pub(super) use self::permission::VoiceRuntimeStatus;
use super::SettingsView;
use super::rows::{
    choice_row, error_text, muted_text, page, rows_card, rows_section, section_with_right,
    split_row,
};
use super::ui::{card_row, format_mb, icon_action_button, status_badge};
use sage_gpui_core::state::{VoiceUiState, WorkbenchState};
use sage_gpui_core::theme::SagePalette;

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
    let prefs = &view.voice_prefs;
    let voice_ui = &view.state.read(cx).voice_state;
    let probe = view.voice_probe.as_ref();
    let is_unsupported = probe.is_some_and(|probe| !probe.is_supported());

    let (badge_label, badge_bg, badge_fg) = if let Some(label) = download_label(voice_ui) {
        (label, palette.row_selected, palette.text_secondary)
    } else if view.voice_loading {
        ("Checking…", palette.row_selected, palette.text_muted)
    } else if probe.is_some_and(VoiceRuntimeStatus::is_ready) {
        ("Ready", palette.diff_add_bg, palette.success)
    } else if is_unsupported {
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

    let refresh = icon_action_button(
        "voice-refresh",
        IconName::RefreshCw,
        "Refresh voice models",
        view.voice_loading,
        palette,
        cx.listener(|this, _, _, cx| this.refresh_voice_status(cx)),
    );
    let note = match is_unsupported {
        true => "Offline speech is not available on this platform.",
        false => {
            "Downloads are verified, and no memory is used until you start dictation. Speed and accuracy were measured on a 4-core machine without a graphics card, and yours may differ."
        }
    };
    let note = muted_text(px(12.0), note, palette)
        .flex_1()
        .min_w(px(200.0));
    let last_row = card_row()
        .gap(px(8.0))
        .children(voice_ui.error.clone().map(|err| error_text(err, palette)))
        .child(split_row(note, refresh));
    let model_rows = models::render_model_rows(view, palette, cx)
        .into_iter()
        .chain([models::render_folder_row(view, palette, cx), last_row]);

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
        "Voice Models",
        "Turns speech into text on this device. Your voice is not sent anywhere.",
        status_badge(badge_label, badge_bg, badge_fg),
        rows_card(model_rows, palette),
        palette,
    ))
    .child(rows_section(
        "Dictation Preferences",
        "Choose your input microphone and idle memory release policy.",
        preference_rows,
        palette,
    ))
}

pub(super) fn recommended_size(probe: Option<&VoiceRuntimeStatus>) -> String {
    let model = RECOMMENDED_VOICE_MODEL;
    let status = probe.and_then(|probe| probe.of(&model));
    format_mb(status.map_or(model.total_bytes(), |status| status.download_bytes))
}

pub(super) fn download_label(voice: &VoiceUiState) -> Option<&'static str> {
    let is_verifying = (voice.progress.as_ref()).is_some_and(|p| p.stage == "verifying");
    voice.downloading.map(|_| match is_verifying {
        true => "Verifying…",
        false => "Downloading…",
    })
}

pub(super) fn download_progress(voice: &VoiceUiState) -> (f32, String) {
    let Some(progress) = &voice.progress else {
        let label = match voice.is_cancelling {
            true => "Cancelling…",
            false => "Preparing verified HTTPS download…",
        };
        return (0.02, label.to_owned());
    };
    let (done, total) = (progress.bytes_downloaded, progress.total_bytes);
    let ratio = (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0) as f32);
    let file = progress.current_file.as_deref().unwrap_or("voice model");
    if voice.is_cancelling {
        return (ratio.unwrap_or(1.0), "Cancelling…".to_owned());
    }
    if let Some(message) = &progress.message {
        return (ratio.unwrap_or(1.0), message.clone());
    }
    let Some(ratio) = ratio else {
        return (0.05, format!("Downloading {file}…"));
    };
    let (done, total, percent) = (format_mb(done), format_mb(total), ratio * 100.0);
    let label = format!("{done} of {total} ({percent:.0}%)");
    (ratio, label)
}

pub(super) fn start_download(state: &Entity<WorkbenchState>, model: VoiceModel, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.voice_state.error = None;
        match state.runtime.start_voice_download(model) {
            Ok(()) => {
                state.voice_state.downloading = Some(model);
                state.voice_state.is_cancelling = false;
            }
            Err(err) => state.push_toast(err.public_message(), true),
        }
        cx.notify();
    });
}

pub(super) fn cancel_download(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.runtime.cancel_voice_download();
        state.voice_state.is_cancelling = true;
        cx.notify();
    });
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
}
