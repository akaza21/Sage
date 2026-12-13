//! Credential row and confirmation controls for the Settings -> Passwords section.

use gpui::{
    AnyElement, ClipboardItem, Context, Div, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_browser::CredentialSummary;

use super::SettingsView;
use super::ui::{card_section, divider, linear_card, status_badge};
use crate::runtime::ExternalVaultProvider;
use crate::theme::SagePalette;

pub(super) fn render_provider_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mut card = linear_card(palette);
    for (idx, provider) in ExternalVaultProvider::ALL.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(divider(palette));
        }
        let selected = view.vault_provider == provider;
        let (desc, badge, avail) = match provider {
            ExternalVaultProvider::LocalOnly => (
                "Windows DPAPI + AES-256-GCM encrypted vault",
                if local_supported {
                    "Available"
                } else {
                    "Windows only"
                },
                local_supported,
            ),
            _ => {
                let ok = view
                    .cli_statuses
                    .iter()
                    .any(|s| s.provider == provider && s.available);
                let d = match provider {
                    ExternalVaultProvider::OnePassword => {
                        "Queries exact-origin Login items via `op`"
                    }
                    ExternalVaultProvider::Bitwarden => {
                        "Requires unlocked `BW_SESSION` environment variable"
                    }
                    ExternalVaultProvider::Rbw => "Fast local Bitwarden CLI agent (`rbw`)",
                    ExternalVaultProvider::LocalOnly => "",
                };
                (d, if ok { "Detected" } else { "Not installed" }, ok)
            }
        };
        card = card.child(
            h_flex()
                .id(SharedString::from(format!(
                    "vault-provider-{}",
                    provider.id()
                )))
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .items_center()
                .justify_between()
                .gap_3()
                .cursor_pointer()
                .when(selected, |el| el.bg(palette.row_selected))
                .when(!selected, |el| el.hover(move |s| s.bg(palette.row_hover)))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.select_vault_provider(provider, cx)),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(12.0))
                        .flex_1()
                        .min_w_0()
                        .child(
                            Icon::new(if selected {
                                IconName::CircleCheck
                            } else {
                                IconName::EyeOff
                            })
                            .size(px(16.0))
                            .text_color(if selected {
                                palette.accent_text
                            } else {
                                palette.text_muted
                            }),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_medium()
                                        .text_color(palette.text_primary)
                                        .child(provider.label()),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(palette.text_muted)
                                        .truncate()
                                        .child(desc),
                                ),
                        ),
                )
                .child(status_badge(
                    badge,
                    if avail {
                        palette.diff_add_bg
                    } else {
                        palette.card
                    },
                    if avail {
                        palette.success
                    } else {
                        palette.text_muted
                    },
                )),
        );
    }

    card_section(
        "Autofill Provider",
        Some("Injects credentials directly into Preview for exact matching origins. Passwords never enter chat transcripts or logs."),
        card,
        palette,
    )
    .into_any_element()
}

fn pill() -> Div {
    h_flex()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .items_center()
        .gap(px(4.0))
        .text_size(px(12.0))
}

pub(super) fn render_delete_all(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    if !view.confirm_delete_all_passwords {
        return pill()
            .id("passwords-delete-all")
            .border_1()
            .border_color(p.hairline_strong)
            .text_color(p.danger)
            .cursor_pointer()
            .hover(move |s| s.bg(p.danger_surface))
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm_delete_all_passwords = true;
                cx.notify();
            }))
            .child(Icon::new(IconName::Delete).xsmall())
            .child("Delete All")
            .into_any_element();
    }
    h_flex()
        .gap(px(6.0))
        .child(
            pill()
                .id("passwords-delete-all-confirm")
                .bg(p.danger_surface)
                .border_1()
                .border_color(p.danger)
                .font_medium()
                .text_color(p.danger)
                .cursor_pointer()
                .hover(move |s| s.bg(p.danger).text_color(p.text_inverse))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.run_vault_op(
                        |rt| rt.passwords().delete_all().map_err(|e| e.to_string()),
                        "Deleted all saved passwords.",
                        true,
                        true,
                        cx,
                    );
                }))
                .child("Confirm Delete All"),
        )
        .child(
            pill()
                .id("passwords-delete-all-cancel")
                .bg(p.row_selected)
                .border_1()
                .border_color(p.hairline_strong)
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_soft).text_color(p.text_primary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete_all_passwords = false;
                    cx.notify();
                }))
                .child("Cancel"),
        )
        .into_any_element()
}

pub(super) fn render_credential_row(
    entry: &CredentialSummary,
    idx: usize,
    confirming: bool,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (id_copy, id_del, username) = (entry.id.clone(), entry.id.clone(), entry.username.clone());
    h_flex()
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
                        .text_color(p.text_primary)
                        .truncate()
                        .child(entry.origin.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_family(mono.clone())
                        .text_color(p.text_muted)
                        .truncate()
                        .child(if entry.username.is_empty() {
                            "(no username)".to_owned()
                        } else {
                            entry.username.clone()
                        }),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(
                    pill()
                        .id(SharedString::from(format!("pw-copy-user-{idx}")))
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover).text_color(p.text_primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(username.clone()));
                            this.push_pw_toast("Copied username.", false, cx);
                        }))
                        .child(Icon::new(IconName::User).xsmall())
                        .child("Copy user"),
                )
                .child(
                    pill()
                        .id(SharedString::from(format!("pw-copy-pass-{idx}")))
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover).text_color(p.text_primary))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.copy_credential_password(id_copy.clone(), window, cx)
                        }))
                        .child(Icon::new(IconName::Copy).xsmall())
                        .child("Copy password"),
                )
                .child(render_row_delete(id_del, idx, confirming, p, cx)),
        )
        .into_any_element()
}

fn render_row_delete(
    id_del: String,
    idx: usize,
    confirming: bool,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    if !confirming {
        return pill()
            .id(SharedString::from(format!("pw-del-{idx}")))
            .text_color(p.text_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(p.danger_surface).text_color(p.danger))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_delete_credential = Some(id_del.clone());
                cx.notify();
            }))
            .child(Icon::new(IconName::Delete).xsmall())
            .into_any_element();
    }
    h_flex()
        .gap(px(4.0))
        .child(
            pill()
                .id(SharedString::from(format!("pw-del-confirm-{idx}")))
                .bg(p.danger_surface)
                .border_1()
                .border_color(p.danger)
                .text_color(p.danger)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let id = id_del.clone();
                    this.run_vault_op(
                        move |rt| rt.passwords().delete(&id).map_err(|e| e.to_string()),
                        "Deleted saved password.",
                        false,
                        true,
                        cx,
                    );
                }))
                .child("Confirm"),
        )
        .child(
            pill()
                .id(SharedString::from(format!("pw-del-cancel-{idx}")))
                .bg(p.row_selected)
                .border_1()
                .border_color(p.hairline_strong)
                .text_color(p.text_secondary)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete_credential = None;
                    cx.notify();
                }))
                .child("Cancel"),
        )
        .into_any_element()
}
