#[path = "voice_models.rs"]
pub(super) mod models;
#[path = "voice_permission.rs"]
mod permission;

use gpui::{App, ClickEvent, Context, Div, Entity, ParentElement, Styled, px};
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_voice::VoiceModel;
use sage_workbench_store::VoicePreferences;

pub(super) use self::permission::VoiceRuntimeStatus;
use super::SettingsView;
use super::nav::SettingsSection;
use super::popovers::SettingsPopover;
use super::rows::{error_text, muted_text, rows_section};
use super::ui::{
    action_button, card_row, dropdown_trigger, format_mb, icon_action_button, icon_setting_row,
    page_header_with_actions, status_dot_label,
};
use crate::shell::all_keys_of;
use sage_gpui_core::popover::{BoundsCell, anchor_from_button_bounds};
use sage_gpui_core::shell_shared::keybindings::ToggleDictation;
use sage_gpui_core::state::{VoiceUiState, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::key_caps;

pub(super) const IDLE_UNLOAD_OPTIONS: [(&str, &str, Option<u32>); 5] = [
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

    let (status_label, dot_color, label_color) = if let Some(label) = download_label(voice_ui) {
        (label, palette.accent, palette.accent_text)
    } else if view.voice_loading {
        ("Checking…", palette.accent, palette.text_muted)
    } else if probe.is_some_and(VoiceRuntimeStatus::is_ready) {
        ("Ready", palette.success, palette.success)
    } else if is_unsupported {
        ("Unsupported platform", palette.danger, palette.danger)
    } else {
        ("Not downloaded", palette.text_dim, palette.text_muted)
    };

    let status_pill = h_flex()
        .h(px(28.0))
        .px(px(10.0))
        .rounded_full()
        .bg(if dot_color == palette.success {
            palette.diff_add_bg
        } else {
            palette.well()
        })
        .border_1()
        .border_color(palette.hairline)
        .child(status_dot_label(dot_color, status_label, label_color));

    let refresh = icon_action_button(
        "voice-refresh",
        IconName::RefreshCw,
        "Refresh voice models",
        view.voice_loading,
        palette,
        cx.listener(|this, _, _, cx| this.refresh_voice_status(cx)),
    );

    let mut model_rows = models::render_model_rows(view, palette, cx);
    model_rows.push(models::render_folder_row(view, palette, cx));
    if let Some(err) = voice_ui.error.clone() {
        model_rows.push(card_row().child(error_text(err, palette)));
    } else if is_unsupported {
        model_rows.push(card_row().child(muted_text(
            px(12.0),
            "Offline speech is not available on this platform.",
            palette,
        )));
    }

    let device_label = prefs
        .input_device_id
        .as_deref()
        .and_then(|id| view.voice_devices.iter().find(|d| d.id == id))
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "System Default".to_owned());
    let idle_label = IDLE_UNLOAD_OPTIONS
        .iter()
        .find(|(_, _, secs)| *secs == prefs.idle_unload_secs)
        .map_or("5 min", |(_, label, _)| *label);

    let device_bounds = BoundsCell::default();
    let device_bounds_click = device_bounds.clone();
    let idle_bounds = BoundsCell::default();
    let idle_bounds_click = idle_bounds.clone();

    let dictation_rows = [
        permission::render_permission_row(view, palette, cx),
        icon_setting_row(
            AssetIcon::Volume2,
            "Input device",
            "Microphone used when starting dictation from the composer.",
            palette,
            dropdown_trigger(
                "voice-input-device-dropdown",
                "Input device",
                device_label,
                210.0,
                false,
                palette,
                device_bounds,
                cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let anchor = anchor_from_button_bounds(&device_bounds_click, event.position());
                    this.open_popover = Some((SettingsPopover::VoiceInputDevice, anchor));
                    cx.notify();
                }),
            ),
        ),
        icon_setting_row(
            AssetIcon::Clock3,
            "Unload idle model",
            "Release speech engine memory automatically after inactivity.",
            palette,
            dropdown_trigger(
                "voice-idle-unload-dropdown",
                "Unload idle model",
                idle_label,
                156.0,
                false,
                palette,
                idle_bounds,
                cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let anchor = anchor_from_button_bounds(&idle_bounds_click, event.position());
                    this.open_popover = Some((SettingsPopover::VoiceIdleUnload, anchor));
                    cx.notify();
                }),
            ),
        ),
    ];

    let bound_keys = all_keys_of(&ToggleDictation, cx);
    let shortcut_controls = h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .children(if bound_keys.is_empty() {
            vec![muted_text(px(12.0), "Not assigned", palette)]
        } else {
            bound_keys
                .iter()
                .map(|keys| key_caps(keys, palette))
                .collect()
        })
        .child(action_button(
            "voice-assign-shortcut",
            "Assign shortcut",
            IconName::ChevronRight,
            false,
            palette,
            cx.listener(|this, _, window, cx| {
                this.shortcuts.update(cx, |page, cx| {
                    page.set_filter("dictation", window, cx);
                });
                this.select_section(SettingsSection::Shortcuts, cx);
            }),
        ));

    let shortcut_row = icon_setting_row(
        AssetIcon::Keyboard,
        "Toggle voice dictation",
        "Start or stop offline dictation from anywhere in Sage.",
        palette,
        shortcut_controls,
    );

    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Voice",
            "Offline speech-to-text models, microphone settings, and dictation shortcut.",
            palette,
            h_flex().gap(px(8.0)).child(status_pill).child(refresh),
        ))
        .child(rows_section(
            "Voice models",
            "Runs locally on this device. Your voice is never sent to the cloud.",
            model_rows,
            palette,
        ))
        .child(rows_section("Dictation", None, dictation_rows, palette))
        .child(rows_section("Shortcut", None, [shortcut_row], palette))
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
    pub(super) fn change_voice_prefs(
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
