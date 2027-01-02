//! Lets the person's other computers use this one, and shows which of them may.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host::pair::{PairedClientEntry, PendingPairingCode};
use sage_workbench_store::SharingPreferences;

use super::accessible_subtle_button;
use crate::settings::rows::copy_button;
use crate::settings::{SettingsView, ui};
use sage_gpui_chat::agent::chat_pane::format::format_relative_clock;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{confirm_buttons, toast, words};

const HTTPS_PORTS: [(Option<u16>, &str); 4] = [
    (None, "Off"),
    (Some(443), "443"),
    (Some(8443), "8443"),
    (Some(10443), "10443"),
];

pub(super) fn render_sharing(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.remote_hosts.sharing;
    let status = view.state.read(cx).runtime.sharing_status();
    let mono = cx.theme().mono_font_family.clone();
    let switch = ui::setting_row(
        "Let your other devices use this one",
        "While this Sage is open, they can see its projects and chats, run commands and change files here. Any device that can sign in here over SSH can connect.",
        p,
        ui::switch_control(
            "share-this-computer",
            "Let your other devices use this one",
            prefs.is_shared,
            p,
            cx.listener(move |this, _, _, cx| {
                let is_shared = !prefs.is_shared;
                this.change_sharing(SharingPreferences { is_shared, ..prefs }, cx);
            }),
        ),
    );
    let ports = HTTPS_PORTS.map(|(https_port, label)| {
        ui::segment_pill(
            format!("share-port-{label}"),
            label,
            None,
            prefs.https_port == https_port,
            ui::SegmentSize::Regular,
            p,
            cx.listener(move |this, _, _, cx| {
                this.change_sharing(
                    SharingPreferences {
                        https_port,
                        ..prefs
                    },
                    cx,
                );
            }),
        )
    });
    let port_row = ui::setting_row(
        "Tailscale address",
        "Also lets paired devices of your tailnet connect, without SSH. Choose a port that no other app here uses.",
        p,
        ui::segmented_bar(p).children(ports),
    );
    let code = view.remote_hosts.pairing_code.as_ref();
    let code = code.filter(|code| code.can_pair(&status.devices));
    let has_address = status.address.is_some();
    let has_address_row = prefs.https_port.is_some() || status.problem.is_some();
    let card = ui::linear_card(p)
        .child(switch)
        .when(prefs.is_shared, |card| {
            card.child(ui::divider(p))
                .child(port_row)
                .when(has_address_row, |card| {
                    card.child(ui::divider(p)).child(render_address(
                        status.address,
                        status.problem,
                        p,
                        &mono,
                        cx,
                    ))
                })
                .when(has_address, |card| {
                    card.child(ui::divider(p))
                        .child(render_pairing_code(code, p, &mono, cx))
                })
        });
    let devices = status.devices.iter().enumerate().map(|(index, device)| {
        v_flex()
            .child(ui::divider(p))
            .child(render_device(index, device, view, p, cx))
    });
    ui::card_section("This Device", None, card.children(devices), p).into_any_element()
}

fn render_address(
    address: Option<String>,
    problem: Option<String>,
    p: SagePalette,
    mono: &SharedString,
    cx: &Context<SettingsView>,
) -> impl IntoElement {
    let row = h_flex().w_full().min_w_0().justify_between().gap(px(10.0));
    ui::card_row().child(match (address, problem) {
        (Some(address), _) => row
            .child(
                words(12.5, p.text_primary, address.clone())
                    .min_w_0()
                    .truncate()
                    .font_family(mono.clone()),
            )
            .child(copy_button(
                "share-copy-address".to_owned(),
                "Copy address",
                address,
                "Copied the address",
                p,
                cx,
            )),
        (None, Some(problem)) => row.child(
            words(
                12.5,
                p.text_secondary,
                format!("{problem} Sage checks again every minute."),
            )
            .flex_1()
            .min_w_0(),
        ),
        (None, None) => row.child(words(12.5, p.text_muted, "Getting its Tailscale address…")),
    })
}

fn render_pairing_code(
    code: Option<&PendingPairingCode>,
    p: SagePalette,
    mono: &SharedString,
    cx: &Context<SettingsView>,
) -> impl IntoElement {
    let new_code = ui::action_button(
        "share-new-code",
        if code.is_some() {
            "New code"
        } else {
            "Show pairing code"
        },
        AssetIcon::RefreshCw,
        false,
        p,
        cx.listener(|this, _, _, cx| this.show_pairing_code(cx)),
    );
    ui::card_row().child(
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .gap(px(10.0))
            .child(match code {
                Some(code) => h_flex()
                    .gap(px(10.0))
                    .child(
                        words(18.0, p.text_primary, code.code.clone())
                            .font_semibold()
                            .font_family(mono.clone()),
                    )
                    .child(words(12.0, p.text_muted, "Works once, for 10 minutes")),
                None => div().child(words(
                    12.5,
                    p.text_secondary,
                    "Type a code on the other device to pair it over Tailscale.",
                )),
            })
            .child(
                h_flex()
                    .gap(px(6.0))
                    .children(code.map(|code| {
                        let (id, code) = ("share-copy-code".to_owned(), code.code.clone());
                        copy_button(id, "Copy code", code, "Copied the code", p, cx)
                    }))
                    .child(new_code),
            ),
    )
}

fn render_device(
    index: usize,
    device: &PairedClientEntry,
    view: &SettingsView,
    p: SagePalette,
    cx: &Context<SettingsView>,
) -> AnyElement {
    let (id, token) = (format!("share-device-{index}"), device.token_sha256.clone());
    let paired = format_relative_clock(device.created_at_ms).to_lowercase();
    let row = h_flex()
        .w_full()
        .min_w_0()
        .justify_between()
        .gap(px(10.0))
        .child(
            v_flex()
                .min_w_0()
                .child(words(13.0, p.text_primary, device.label.clone()).truncate())
                .child(words(11.5, p.text_muted, format!("Paired {paired}"))),
        );
    let is_asking = view.remote_hosts.forgetting_device.as_ref() == Some(&token);
    let action = if is_asking {
        let (cancel, forget) = (cx.weak_entity(), cx.weak_entity());
        confirm_buttons(
            &id,
            "Remove device",
            p,
            None,
            move |_, cx| {
                let _ = cancel.update(cx, |this, cx| this.ask_to_forget_device(None, cx));
            },
            move |_, cx| {
                let _ = forget.update(cx, |this, cx| this.forget_device(token.clone(), cx));
            },
        )
        .into_any_element()
    } else {
        let label = format!("Remove {}", device.label);
        let ask = cx.listener(move |this, _, _, cx| {
            this.ask_to_forget_device(Some(token.clone()), cx);
        });
        accessible_subtle_button(id, "Remove", label, p, ask).into_any_element()
    };
    ui::card_row().child(row.child(action)).into_any_element()
}

impl SettingsView {
    fn change_sharing(&mut self, prefs: SharingPreferences, cx: &mut Context<Self>) {
        self.remote_hosts.pairing_code = None;
        let runtime = self.state.read(cx).runtime.clone();
        if let Err(error) = runtime.set_sharing_preferences(prefs) {
            let words = format!("Could not change the sharing: {error}");
            toast(&self.state, words, true, cx);
        }
        self.reload_remote_hosts_snapshot(cx);
        cx.notify();
    }

    fn show_pairing_code(&mut self, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let made = runtime.new_pairing_code().await;
            let _ = this.update(cx, |this, cx| {
                match made {
                    Ok(code) => this.remote_hosts.pairing_code = Some(code),
                    Err(error) => {
                        let words = format!("Could not make a pairing code: {error}");
                        toast(&this.state, words, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_to_forget_device(&mut self, token_sha256: Option<String>, cx: &mut Context<Self>) {
        self.remote_hosts.forgetting_device = token_sha256;
        cx.notify();
    }

    fn forget_device(&mut self, token_sha256: String, cx: &mut Context<Self>) {
        self.remote_hosts.pairing_code = None;
        self.ask_to_forget_device(None, cx);
        let runtime = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let forgotten = runtime.forget_paired_device(token_sha256).await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = forgotten {
                    let words = format!("Could not remove the device: {error}");
                    toast(&this.state, words, true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
