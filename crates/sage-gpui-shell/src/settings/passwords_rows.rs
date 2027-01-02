//! Credential row and confirmation controls for the Settings -> Passwords section.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, h_flex};
use sage_browser::CredentialSummary;

use super::SettingsView;
use super::rows::{
    copy_button, delete_button, item_row, muted_text, rows_section, title_and_detail,
};
use super::ui::{action_button, status_badge};
use sage_gpui_core::runtime::ExternalVaultProvider;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::KeyboardStop as _;
use sage_gpui_core::ui::tinted_icon;

pub(super) fn render_provider_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let rows = ExternalVaultProvider::ALL.map(|provider| {
        let selected = view.vault_provider == provider;
        let desc = match provider {
            ExternalVaultProvider::LocalOnly => "Encrypted vault stored on this Windows account",
            ExternalVaultProvider::OnePassword => "Reads matching site logins via 1Password CLI",
            ExternalVaultProvider::Bitwarden => "Uses your unlocked Bitwarden CLI session",
            ExternalVaultProvider::Rbw => "Uses the local Bitwarden helper (rbw)",
        };
        let is_local = provider == ExternalVaultProvider::LocalOnly;
        let available = if is_local {
            local_supported
        } else {
            view.has_vault_cli(provider)
        };
        let badge = match (is_local, available) {
            (true, true) => "Available",
            (true, false) => "Windows only",
            (false, true) => "Detected",
            (false, false) => "Not installed",
        };
        let (badge_bg, badge_fg) = if available {
            (palette.diff_add_bg, palette.success)
        } else {
            (palette.card, palette.text_muted)
        };
        let (icon, icon_color) = if selected {
            (IconName::CircleCheck, palette.accent_text)
        } else {
            (IconName::EyeOff, palette.text_muted)
        };
        h_flex()
            .id(SharedString::from(format!(
                "vault-provider-{}",
                provider.id()
            )))
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .justify_between()
            .gap_3()
            .cursor_pointer()
            .when(selected, |el| el.bg(palette.row_selected))
            .when(!selected, |el| el.hover(move |s| s.bg(palette.row_hover)))
            .choice_stop(provider.label(), selected, &palette)
            .on_click(cx.listener(move |this, _, _, cx| this.select_vault_provider(provider, cx)))
            .child(
                h_flex()
                    .gap(px(12.0))
                    .flex_1()
                    .min_w_0()
                    .child(tinted_icon(icon, 16.0, icon_color))
                    .child(title_and_detail(
                        provider.label(),
                        muted_text(px(12.0), desc, palette).truncate(),
                        palette,
                    )),
            )
            .child(status_badge(badge, badge_bg, badge_fg))
    });

    rows_section(
        "Autofill Provider",
        "Injects credentials directly into Preview for exact matching origins. Passwords never enter chat transcripts or logs.",
        rows,
        palette,
    )
}

pub(super) fn render_delete_all(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    delete_button(
        view,
        "passwords-delete-all".to_owned(),
        ("Delete All", "Confirm Delete All".to_owned()),
        view.passwords_op_busy,
        palette,
        cx,
        |this, cx| {
            this.run_vault_op(
                |rt| rt.passwords().delete_all().map_err(|e| e.to_string()),
                "Deleted all saved passwords.",
                SettingsView::refresh_passwords_overview,
                cx,
            );
        },
    )
}

pub(super) fn render_credential_row(
    view: &SettingsView,
    entry: &CredentialSummary,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let busy = view.passwords_op_busy;
    let (copied_id, deleted_id, username) =
        (entry.id.clone(), entry.id.clone(), entry.username.clone());
    let shown_name = match username.as_str() {
        "" => "(no username)",
        name => name,
    };
    let shown_name = muted_text(px(11.5), shown_name.to_owned(), palette).font_family(mono.clone());
    let copy_user = copy_button(
        format!("pw-copy-user-{}", entry.id),
        "Copy user",
        username,
        "Copied username.",
        palette,
        cx,
    );
    let copy_password = action_button(
        format!("pw-copy-pass-{}", entry.id),
        "Copy password",
        IconName::Copy,
        busy,
        palette,
        cx.listener(move |this, _, window, cx| {
            this.copy_credential_password(copied_id.clone(), window, cx);
        }),
    );
    let delete = delete_button(
        view,
        format!("pw-del-{}", entry.id),
        ("Delete", "Confirm".to_owned()),
        busy,
        palette,
        cx,
        move |this, cx| {
            let id = deleted_id.clone();
            this.run_vault_op(
                move |rt| rt.passwords().delete(&id).map_err(|e| e.to_string()),
                "Deleted saved password.",
                SettingsView::refresh_passwords_overview,
                cx,
            );
        },
    );
    item_row(
        title_and_detail(entry.origin.clone(), shown_name.truncate(), palette),
        h_flex().child(copy_user).child(copy_password).child(delete),
    )
}
