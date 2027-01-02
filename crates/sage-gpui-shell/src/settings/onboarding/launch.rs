use gpui::{AppContext as _, Context, Div, ParentElement as _, Styled as _, px};
use gpui_component::input::Input;
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_voice::RECOMMENDED_VOICE_MODEL;

use super::{OnboardingView, icon_title};
use crate::settings::appearance_actions::reset_device_name;
use crate::settings::import_sessions_panel::render_import_progress_card;
use crate::settings::rows::{buttons, input_well, muted_text, split_row};
use crate::settings::ui::{action_button, card_row, linear_card, status_badge, utilization_bar};
use crate::settings::voice::{
    VoiceRuntimeStatus, cancel_download, download_label, download_progress, recommended_size,
    start_download,
};
use sage_gpui_core::state::prompt_open_project_folder;
use sage_gpui_core::theme::SagePalette;

impl OnboardingView {
    pub(super) fn render_launch(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let import_card =
            render_import_progress_card(&self.state, "onboard-launch-import", false, palette, cx);
        v_flex()
            .gap(px(14.0))
            .children(import_card)
            .child(self.render_voice(palette, cx))
            .child(self.render_device(palette, cx))
            .child(self.render_first_folder(palette, cx))
    }

    pub(super) fn probe_voice(&mut self, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let probe = cx.background_spawn(async move {
            let prefs = runtime.settings().voice_preferences().unwrap_or_default();
            VoiceRuntimeStatus::probe(&runtime.voice_paths(&prefs))
        });
        self.voice_task = Some(cx.spawn(async move |this, cx| {
            let probe = probe.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_probe = Some(probe);
                cx.notify();
            });
        }));
    }

    fn render_voice(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let voice = &self.state.read(cx).voice_state;
        let probe = self.voice_probe.as_ref();
        let supported = probe.is_some_and(VoiceRuntimeStatus::is_supported);
        let ready = probe.is_some_and(VoiceRuntimeStatus::is_ready);
        let size = recommended_size(probe);
        let (badge, bg, fg) = if let Some(label) = download_label(voice) {
            (label, palette.row_selected, palette.text_secondary)
        } else if ready {
            ("Ready", palette.diff_add_bg, palette.success)
        } else if probe.is_some() && !supported {
            ("Unavailable", palette.row_selected, palette.text_muted)
        } else {
            ("Optional", palette.row_selected, palette.text_secondary)
        };
        let bar = voice.downloading.map(|_| {
            let (ratio, _) = download_progress(voice);
            utilization_bar(ratio, palette.text_muted, palette)
        });
        let button = if voice.downloading.is_some() {
            let cancel = cx.listener(|this, _, _, cx| cancel_download(&this.state, cx));
            let icon = IconName::Close;
            Some(action_button(
                "onboard-voice-cancel",
                "Cancel",
                icon,
                false,
                palette,
                cancel,
            ))
        } else {
            (supported && !ready).then(|| {
                action_button(
                    "onboard-voice-download",
                    format!("Download ({size})"),
                    IconName::ArrowDown,
                    false,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        start_download(&this.state, RECOMMENDED_VOICE_MODEL, cx);
                    }),
                )
            })
        };
        let title = icon_title(IconName::Mic, "Offline Voice Dictation", palette)
            .child(status_badge(badge, bg, fg).py(px(1.5)));
        let detail = format!(
            "{} by {} ({size}), for {} languages. Dictate directly into the composer with zero cloud audio; you can download later in Settings, Voice.",
            RECOMMENDED_VOICE_MODEL.name,
            RECOMMENDED_VOICE_MODEL.maker,
            RECOMMENDED_VOICE_MODEL.languages.len()
        );
        linear_card(palette).child(
            card_row()
                .gap(px(8.0))
                .child(split_row(title, buttons(button)))
                .child(muted_text(px(12.0), detail, palette))
                .children(bar),
        )
    }

    fn render_device(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let detected = &self.state.read(cx).device_prefs.detected_os_name;
        let detail =
            format!("Shown in the composer footer and thread lists. Auto-detected: {detected}.");
        let reset = action_button(
            "onboard-reset-device",
            "Reset",
            IconName::Undo2,
            false,
            palette,
            cx.listener(|this, _, window, cx| {
                reset_device_name(&this.state, &this.device_input, window, cx);
            }),
        );
        let input = input_well(Input::new(&self.device_input), palette.well(), palette);
        linear_card(palette).child(
            card_row()
                .gap(px(10.0))
                .child(icon_title(
                    AssetIcon::Laptop,
                    "Name of this device",
                    palette,
                ))
                .child(muted_text(px(12.0), detail, palette))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .child(input.flex_1().min_w_0())
                        .child(reset),
                ),
        )
    }

    fn render_first_folder(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let detail = match self.state.read(cx).projects.len() {
            0 => "Or start projectless right away — you can attach a folder to any chat later."
                .to_owned(),
            count => {
                format!("{count} workspace folder ready. You can switch or add more anytime.")
            }
        };
        let title = "Add your first workspace folder (optional)";
        let open = action_button(
            "onboard-open-folder",
            "Open folder…",
            IconName::FolderOpen,
            false,
            palette,
            cx.listener(|this, _, _, cx| prompt_open_project_folder(this.state.clone(), cx)),
        );
        linear_card(palette).child(
            card_row()
                .gap(px(8.0))
                .child(split_row(
                    icon_title(IconName::FolderOpen, title, palette),
                    open,
                ))
                .child(muted_text(px(12.0), detail, palette)),
        )
    }
}
