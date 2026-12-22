//! Voice runtime status probe and Settings -> Voice microphone permission row.

use std::path::Path;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, prelude::FluentBuilder, px};
use gpui_component::{IconName, h_flex};
use sage_voice::{
    MicrophonePermissionStatus as MicPerm, VoicePaths, current_ort_runtime_spec,
    query_microphone_permission, request_microphone_permission, total_disk_bytes,
};

use super::super::SettingsView;
use super::super::ui::{action_button, setting_row, status_badge};
use crate::theme::SagePalette;
use crate::ui::toast;

#[derive(Debug, Clone)]
pub(in crate::settings) struct VoiceRuntimeStatus {
    pub(super) ort_platform: Option<&'static str>,
    pub(super) ort_library: Option<&'static str>,
    pub(super) ready: bool,
    pub(super) installed_bytes: u64,
    pub(super) expected_bytes: u64,
    pub(super) mic_permission: MicPerm,
}

impl VoiceRuntimeStatus {
    pub(in crate::settings) fn probe(profile_dir: &Path) -> Self {
        let ort = current_ort_runtime_spec();
        let paths = VoicePaths::new(profile_dir.join("voice"));
        let (ready, installed_bytes) = ort.map_or((false, 0), |s| {
            (paths.is_ready_fast(s), paths.installed_bytes(s))
        });
        Self {
            ort_platform: ort.map(|s| s.platform_id),
            ort_library: ort.map(|s| s.library_filename),
            ready,
            installed_bytes,
            expected_bytes: total_disk_bytes(ort),
            mic_permission: query_microphone_permission(),
        }
    }
}

pub(super) fn render_permission_row(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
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
        .items_center()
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
    setting_row("Microphone Access", desc, palette, controls).into_any_element()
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
