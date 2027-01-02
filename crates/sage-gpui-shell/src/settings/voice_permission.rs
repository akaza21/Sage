//! Voice runtime status probe and Settings -> Voice microphone permission row.

use gpui::{Context, Div, ParentElement, Styled, prelude::FluentBuilder, px};
use gpui_component::{IconName, h_flex};
use sage_voice::{
    MicrophonePermissionStatus as MicPerm, OrtRuntimeSpec, VOICE_MODELS, VoiceModel, VoicePaths,
    current_ort_runtime_spec, query_microphone_permission, request_microphone_permission,
};

use super::super::SettingsView;
use super::super::ui::{action_button, status_badge};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

#[derive(Debug, Clone)]
pub(in crate::settings) struct VoiceRuntimeStatus {
    is_supported: bool,
    pub(super) models: Vec<VoiceModelStatus>,
    pub(super) in_folder: Vec<VoiceModel>,
    pub(super) mic_permission: MicPerm,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::settings) struct VoiceModelStatus {
    pub(in crate::settings) model: VoiceModel,
    pub(in crate::settings) is_ready: bool,
    pub(in crate::settings) has_all_files: bool,
    pub(in crate::settings) has_own_files: bool,
    pub(in crate::settings) is_from_folder: bool,
    pub(in crate::settings) download_bytes: u64,
}

impl VoiceModelStatus {
    fn probe(paths: &VoicePaths, ort: OrtRuntimeSpec, model: VoiceModel) -> Self {
        let own = paths.model_dir(&model);
        let used = paths.installed_dir(&model);
        Self {
            model,
            is_ready: paths.is_ready_fast(ort, &model),
            has_all_files: used.is_some(),
            has_own_files: paths.has_own_files(&model),
            is_from_folder: used.is_some_and(|used| used != own),
            download_bytes: paths.remaining_download_bytes(ort, &model),
        }
    }
}

impl VoiceRuntimeStatus {
    pub(in crate::settings) fn is_supported(&self) -> bool {
        self.is_supported
    }

    pub(in crate::settings) fn is_ready(&self) -> bool {
        self.models.iter().any(|status| status.is_ready)
    }

    pub(in crate::settings) fn of(&self, model: &VoiceModel) -> Option<&VoiceModelStatus> {
        self.models.iter().find(|status| status.model == *model)
    }

    pub(in crate::settings) fn in_use(&self, chosen: &str) -> Option<VoiceModel> {
        VoiceModel::to_use(chosen, |model| {
            self.of(model).is_some_and(|status| status.is_ready)
        })
    }

    pub(in crate::settings) fn probe(paths: &VoicePaths) -> Self {
        let ort = current_ort_runtime_spec();
        let models = VOICE_MODELS.iter().copied();
        Self {
            is_supported: ort.is_some(),
            models: ort.map_or_else(Vec::new, |ort| {
                models
                    .map(|model| VoiceModelStatus::probe(paths, ort, model))
                    .collect()
            }),
            in_folder: paths.models_in_shared_folder(),
            mic_permission: query_microphone_permission(),
        }
    }
}

pub(super) fn render_permission_row(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let perm = view
        .voice_probe
        .as_ref()
        .map_or(MicPerm::Unknown, |s| s.mic_permission);
    let (bg, fg) = match perm {
        MicPerm::Granted => (palette.diff_add_bg, palette.success),
        MicPerm::Denied | MicPerm::Restricted => (palette.danger_surface, palette.danger),
        _ => (palette.row_selected, palette.text_secondary),
    };
    let desc = perm
        .actionable_message()
        .unwrap_or("Microphone access is allowed.");
    let spec = match perm {
        MicPerm::Unknown => Some((
            "voice-request-mic",
            "Allow Microphone",
            IconName::Check,
            true,
        )),
        MicPerm::Denied | MicPerm::Prompting => {
            Some(("voice-recheck-mic", "Recheck", IconName::RefreshCw, false))
        }
        _ => None,
    };
    let controls = h_flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(status_badge(perm.badge_label(), bg, fg))
        .when_some(spec, |row, (id, label, icon, ask)| {
            let on_click = cx.listener(move |t, _, _, cx| {
                if ask {
                    t.request_microphone_permission(cx);
                } else {
                    t.refresh_voice_status(cx);
                }
            });
            row.child(action_button(
                id,
                label,
                icon,
                view.voice_loading,
                palette,
                on_click,
            ))
        });
    super::super::ui::icon_setting_row(
        gpui_kit_assets::IconName::Mic,
        "Microphone access",
        desc,
        palette,
        controls,
    )
}

impl SettingsView {
    pub(super) fn request_microphone_permission(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Err(err) = request_microphone_permission(Some(Box::new(move |s| _ = tx.send(s)))) {
            toast(&self.state, err.to_string(), true, cx);
            return self.refresh_voice_status(cx);
        }
        if let Some(p) = self.voice_probe.as_mut() {
            p.mic_permission = MicPerm::Prompting;
        }
        toast(&self.state, "Allow Sage in the system prompt.", false, cx);
        cx.notify();
        self.voice_task = Some(cx.spawn(async move |this, cx| {
            let _ = rx.await;
            let _ = this.update(cx, |t, cx| {
                t.voice_task = None;
                t.refresh_voice_status(cx);
            });
        }));
    }
}
