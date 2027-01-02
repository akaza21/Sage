use gpui::{
    AppContext as _, Context, Div, ParentElement as _, Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_voice::{RECOMMENDED_VOICE_MODEL, VOICE_MODELS, VoiceModel};

use super::{OnboardingView, icon_title};
use crate::settings::appearance_actions::reset_device_name;
use crate::settings::rows::{
    buttons, count_badge, input_well, muted_text, row_title, rows_card, split_row,
};
use crate::settings::ui::{
    action_button, card_row, format_mb, linear_card, status_badge, status_dot_label,
    utilization_bar,
};
use crate::settings::voice::models::{voice_model_mark_tile, voice_model_meta_line};
use crate::settings::voice::{
    VoiceRuntimeStatus, cancel_download, download_label, download_progress, start_download,
};
use sage_gpui_core::state::prompt_open_project_folder;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

impl OnboardingView {
    pub(super) fn render_launch(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap(px(14.0))
            .child(self.render_voice(palette, cx))
            .child(self.render_device(palette, cx))
            .child(self.render_first_folder(palette, cx))
    }

    pub(super) fn probe_voice(&mut self, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let probe = cx.background_spawn(async move {
            let prefs = runtime.settings().voice_preferences().unwrap_or_default();
            let status = VoiceRuntimeStatus::probe(&runtime.voice_paths(&prefs));
            (prefs, status)
        });
        self.voice_task = Some(cx.spawn(async move |this, cx| {
            let (prefs, probe) = probe.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_prefs = prefs;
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
        let (status_label, dot_color, text_color) = if let Some(label) = download_label(voice) {
            (label, palette.accent, palette.accent_text)
        } else if ready {
            ("Ready", palette.success, palette.success)
        } else if probe.is_some() && !supported {
            ("Unavailable", palette.text_dim, palette.text_muted)
        } else {
            ("Optional", palette.text_dim, palette.text_muted)
        };

        let header_row = card_row()
            .gap(px(4.0))
            .child(split_row(
                icon_title(IconName::Mic, "Offline Voice Dictation", palette),
                status_dot_label(dot_color, status_label, text_color),
            ))
            .child(muted_text(
                px(12.0),
                "Dictate directly into the composer with zero cloud audio. You can download or switch models anytime in Settings -> Voice.",
                palette,
            ));

        let model_rows = VOICE_MODELS
            .iter()
            .map(|model| self.render_voice_model_row(*model, palette, cx));

        rows_card([header_row].into_iter().chain(model_rows), palette)
    }

    fn render_voice_model_row(
        &self,
        model: VoiceModel,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Div {
        let voice = &self.state.read(cx).voice_state;
        let probe = self.voice_probe.as_ref();
        let status = probe.and_then(|p| p.of(&model));
        let in_use = probe.and_then(|p| p.in_use(&self.voice_prefs.selected_model));
        let is_in_use = in_use == Some(model);
        let is_recommended = model == RECOMMENDED_VOICE_MODEL;
        let is_incomplete = status.is_some_and(|s| !s.is_ready && s.has_own_files);
        let downloading = voice.downloading;

        let title = h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(row_title(model.name, palette))
            .when(is_in_use, |row| {
                row.child(status_badge(
                    "In use",
                    palette.accent_surface,
                    palette.accent_text,
                ))
            })
            .when(is_recommended && !is_in_use, |row| {
                row.child(count_badge("Recommended", palette))
            });

        let left = h_flex()
            .flex_1()
            .min_w(px(200.0))
            .items_center()
            .gap(px(12.0))
            .child(voice_model_mark_tile(model, palette))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(title)
                    .child(voice_model_meta_line(model, is_incomplete, palette)),
            );

        let action = if downloading == Some(model) {
            Some(action_button(
                format!("onboard-voice-cancel-{}", model.id),
                "Cancel",
                IconName::Close,
                false,
                palette,
                cx.listener(|this, _, _, cx| cancel_download(&this.state, cx)),
            ))
        } else if let Some(st) = status {
            if !st.is_ready {
                let label = if is_incomplete {
                    "Repair".to_owned()
                } else {
                    format!("Download ({})", format_mb(st.download_bytes))
                };
                let icon = if is_incomplete {
                    IconName::RefreshCw
                } else {
                    IconName::ArrowDown
                };
                Some(action_button(
                    format!("onboard-voice-download-{}", model.id),
                    label,
                    icon,
                    downloading.is_some(),
                    palette,
                    cx.listener(move |this, _, _, cx| start_download(&this.state, model, cx)),
                ))
            } else if !is_in_use {
                Some(action_button(
                    format!("onboard-voice-use-{}", model.id),
                    "Use",
                    IconName::Check,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        let mut next = this.voice_prefs.clone();
                        next.selected_model = model.id.to_owned();
                        let saved = this
                            .state
                            .read(cx)
                            .runtime
                            .settings()
                            .set_voice_preferences(next);
                        match saved {
                            Ok(saved) => this.voice_prefs = saved,
                            Err(err) => toast(
                                &this.state,
                                format!("Could not save voice model: {err}"),
                                true,
                                cx,
                            ),
                        }
                        cx.notify();
                    }),
                ))
            } else {
                None
            }
        } else {
            None
        };

        let progress = (downloading == Some(model)).then(|| {
            let (ratio, label) = download_progress(voice);
            v_flex()
                .pl(px(40.0))
                .gap(px(4.0))
                .child(
                    muted_text(px(11.5), label, palette)
                        .font_family(cx.theme().mono_font_family.clone())
                        .truncate(),
                )
                .child(utilization_bar(ratio, palette.accent, palette))
        });

        card_row()
            .gap(px(6.0))
            .child(split_row(left, buttons(action)))
            .children(progress)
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
