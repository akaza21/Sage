use gpui::{Context, Div, ParentElement, Styled, Window, prelude::FluentBuilder, px};
use gpui_component::v_flex;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::rows::{choice_pills, drawer_title, muted_text, wrapped_pills};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::resolve_harness_access_mode;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{confirm_buttons, toast};

impl SettingsView {
    pub(super) fn load_harness_access(&mut self, harness_id: &str, runtime: &BackendRuntime) {
        self.confirming = None;
        self.harness_access = runtime
            .settings()
            .new_chat_access(harness_id)
            .ok()
            .flatten();
    }

    fn save_harness_access(
        &mut self,
        harness_id: &str,
        mode: SessionAccessMode,
        cx: &mut Context<Self>,
    ) {
        self.confirming = None;
        let saved = self
            .state
            .update(cx, |s, cx| s.change_new_chat_access(harness_id, mode, cx));
        match saved {
            Ok(()) => self.harness_access = Some(mode),
            Err(err) => {
                let message = format!("Could not save the access for new chats: {err}");
                toast(&self.state, message, true, cx);
            }
        }
        cx.notify();
    }
}

pub(super) fn render_harness_access(
    view: &SettingsView,
    harness: &HarnessDefinition,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let modes = &harness.access_modes;
    let chosen = resolve_harness_access_mode(modes, view.harness_access, false);
    let confirm_id = format!("hc-access-confirm-{}", harness.id);
    let choices = modes.iter().map(|mode| {
        let id = format!("hc-access-{}-{}", harness.id, mode.id.as_str());
        (id, mode.label.clone(), mode.id)
    });
    let (picked, asked) = (harness.id.clone(), confirm_id.clone());
    let pills = choice_pills(choices, &chosen, palette, cx, move |view, mode, _, cx| {
        if mode.needs_confirmation() && mode != chosen {
            view.confirming = Some(asked.clone());
            cx.notify();
        } else {
            view.save_harness_access(&picked, mode, cx);
        }
    });
    let is_confirming = view.confirming.as_ref() == Some(&confirm_id);
    let about = modes.iter().find(|mode| mode.id == chosen);
    let about = about.map(|mode| muted_text(px(12.0), mode.description.clone(), palette));
    v_flex()
        .gap(px(6.0))
        .child(drawer_title("Access for New Chats", palette))
        .child(muted_text(
            px(12.0),
            "Chats you already have keep their access. A remote host's Max access still applies.",
            palette,
        ))
        .child(wrapped_pills(pills))
        .children(about.filter(|_| !is_confirming))
        .when(is_confirming, |col| {
            let warning = format!(
                "In every new chat, {} will run shell commands, edit files, and call MCP tools without asking for approval.",
                harness.name
            );
            let (cancelled, confirmed) = (cx.weak_entity(), cx.weak_entity());
            let harness_id = harness.id.clone();
            col.child(muted_text(px(12.0), warning, palette).text_color(palette.warning))
                .child(confirm_buttons(
                    &confirm_id,
                    "Enable Full Access",
                    palette,
                    None,
                    move |_: &mut Window, cx| {
                        let _ = cancelled.update(cx, |view, cx| {
                            view.confirming = None;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = confirmed.update(cx, |view, cx| {
                            view.save_harness_access(&harness_id, SessionAccessMode::FullAccess, cx);
                        });
                    },
                ))
        })
}
