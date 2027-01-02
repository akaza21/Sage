//! Passwords & autofill settings page (calm progressive disclosure):
//! `Local vault` card (`Saved passwords` -> `View…` subview, collapsed `> Import passwords`
//! disclosure) and `Autofill` card (`Password manager` -> `Manage…` subview), keeping all
//! real DPAPI vault copy/view/delete and CSV import flows working inside the subviews.

use std::io::ErrorKind;
use std::path::PathBuf;

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_browser::{CredentialSummary, PasswordsOverview, VaultError};

use super::SettingsView;
use super::passwords_rows::{render_autofill_card, render_credential_row, render_delete_all};
use super::rows::{error_text, muted_text, note_row};
use super::ui::{
    action_button, card_row, card_section, disclosure_bar, divider, icon_action_button,
    icon_setting_row, linear_card, page_header_with_actions, search_box,
};
use sage_gpui_core::loading::{busy_button, render_list_skeleton};
use sage_gpui_core::native_dialog::ask_for_path;
#[cfg(windows)]
use sage_gpui_core::native_dialog::extract_win32_hwnd;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

impl SettingsView {
    fn import_passwords_csv(&mut self, cx: &mut Context<Self>) {
        if self.passwords_importing {
            return;
        }
        let picked = ask_for_path(false, "Import Passwords CSV".into(), cx);
        self.passwords_importing = true;
        cx.notify();
        self.passwords_import_task = Some(cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Some(csv)) => this.import_passwords_from(csv, cx),
                _ => {
                    this.passwords_importing = false;
                    cx.notify();
                }
            });
        }));
    }

    fn import_passwords_from(&mut self, csv: PathBuf, cx: &mut Context<Self>) {
        let import = move |runtime: BackendRuntime| {
            let run = runtime.passwords().begin_import()?;
            run.import(csv)
        };
        self.passwords_import_task = self.in_background(cx, import, |this, imported, cx| {
            this.passwords_importing = false;
            match imported {
                Ok((counts, skipped)) => {
                    this.passwords_can_delete_csv = true;
                    this.passwords_error = None;
                    let msg = format!(
                        "Imported +{} added, {} updated, {skipped} skipped",
                        counts.added, counts.updated
                    );
                    toast(&this.state, msg, false, cx);
                    this.refresh_passwords_overview(cx);
                }
                Err(err) => {
                    this.passwords_error = Some(err.to_string());
                    toast(&this.state, err.to_string(), true, cx);
                }
            }
        });
    }

    fn delete_imported_csv(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.passwords_op_busy, true) {
            return;
        }
        let delete = |runtime: BackendRuntime| runtime.passwords().delete_imported_file();
        self.passwords_op_task = self.in_background(cx, delete, |this, deleted, cx| {
            this.passwords_op_busy = false;
            this.passwords_can_delete_csv = match &deleted {
                Ok(()) => false,
                Err(VaultError::Io(io)) => io.kind() != ErrorKind::NotFound,
                Err(_) => true,
            };
            match deleted {
                Ok(()) => toast(&this.state, "Deleted imported CSV file.", false, cx),
                Err(err) => toast(&this.state, csv_kept_message(err), true, cx),
            }
        });
    }

    pub(super) fn copy_credential_password(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.passwords_op_busy {
            return;
        }
        #[cfg(not(windows))]
        {
            let _ = (id, window);
            toast(
                &self.state,
                "Saved password copy is available only on Windows.",
                true,
                cx,
            );
        }
        #[cfg(windows)]
        {
            let Some(hwnd) = extract_win32_hwnd(window) else {
                let problem = "Window handle unavailable for password confirmation.";
                return toast(&self.state, problem, true, cx);
            };
            self.passwords_op_busy = true;
            let read = move |runtime: BackendRuntime| {
                let vault = runtime.passwords();
                vault.check_readable(&id).map_err(|e| e.to_string())?;
                let question = "Sage wants to copy a saved password.";
                sage_browser::confirm_user_for_hwnd(hwnd, question).map_err(|e| e.to_string())?;
                vault.password(&id).map_err(|e| e.to_string())
            };
            self.passwords_op_task = self.in_background(cx, read, move |this, secret, cx| {
                this.passwords_op_busy = false;
                let runtime = this.state.read(cx).runtime.clone();
                let copied = secret.and_then(|secret| {
                    let pending = runtime.passwords().pending_clear();
                    sage_browser::copy_concealed_for_hwnd(hwnd, secret, &pending)
                        .map_err(|err| format!("Copy failed: {err}"))
                });
                match copied {
                    Ok(generation) => {
                        runtime.schedule_password_clipboard_clear(generation);
                        toast(&this.state, "Password copied (clears in 30s).", false, cx);
                    }
                    Err(err) => toast(&this.state, err, true, cx),
                }
            });
        }
    }
}

pub(super) fn render_passwords(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let local_supported = view.state.read(cx).runtime.passwords().supported();
    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Passwords & autofill",
            "Encrypted local password vault and external password managers.",
            palette,
            icon_action_button(
                "refresh-passwords",
                IconName::RefreshCw,
                if view.passwords_loading {
                    "Refreshing saved passwords…"
                } else {
                    "Refresh saved passwords"
                },
                view.passwords_loading,
                palette,
                cx.listener(|this, _, _, cx| this.refresh_passwords_section(cx)),
            ),
        ))
        .child(render_local_vault_card(
            view,
            local_supported,
            palette,
            &mono,
            cx,
        ))
        .child(render_autofill_card(view, local_supported, palette, cx))
}

fn csv_kept_message(err: VaultError) -> String {
    match err {
        VaultError::Io(io) if io.kind() == ErrorKind::NotFound => {
            "The CSV file isn't where you imported it from. If you moved it, delete it yourself: \
             it holds readable passwords."
                .into()
        }
        err => {
            let reason = match err {
                VaultError::Io(io) => io.to_string(),
                err => err.to_string(),
            };
            format!("The CSV file with your readable passwords is still there. {reason}")
        }
    }
}

fn render_local_vault_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let (summary_text, total, entries): (String, u32, &[CredentialSummary]) =
        match &view.passwords_overview {
            Some(PasswordsOverview::Ready(p)) if p.total == 0 => {
                ("No saved passwords yet.".to_owned(), 0, &p.entries)
            }
            Some(PasswordsOverview::Ready(p)) => {
                let plural = if p.total == 1 { "" } else { "s" };
                (
                    format!("{} saved login{plural} encrypted on this device.", p.total),
                    p.total,
                    &p.entries,
                )
            }
            Some(PasswordsOverview::Unsupported) => (
                "Local encrypted vault is available on Windows.".to_owned(),
                0,
                &[],
            ),
            None if view.passwords_error.is_some() => {
                ("Could not read local encrypted vault.".to_owned(), 0, &[])
            }
            None => ("Checking local encrypted vault…".to_owned(), 0, &[]),
        };

    let vault_open = view.passwords_vault_open;
    let import_open = view.passwords_import_open;

    let saved_row = icon_setting_row(
        AssetIcon::Lock,
        "Saved passwords",
        summary_text,
        palette,
        action_button(
            "passwords-view-vault",
            if vault_open { "Hide" } else { "View…" },
            if vault_open {
                IconName::ChevronUp
            } else {
                IconName::ChevronRight
            },
            false,
            palette,
            cx.listener(|this, _, _, cx| {
                this.passwords_vault_open = !this.passwords_vault_open;
                if this.passwords_vault_open && this.passwords_overview.is_none() {
                    this.refresh_passwords_overview(cx);
                }
                cx.notify();
            }),
        ),
    );

    let mut card = linear_card(palette).child(saved_row);
    if let Some(err) = view.passwords_error.clone() {
        card = card.child(divider(palette)).child(
            card_row()
                .debug_selector(|| "passwords-vault-error".into())
                .bg(palette.danger_surface)
                .child(error_text(err, palette)),
        );
    }

    if vault_open {
        card = card.child(divider(palette)).child(
            card_row().gap(px(10.0)).bg(palette.well()).child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .child(search_box(&view.password_search_input, palette)),
                    )
                    .when(total > 0, |el| {
                        el.child(render_delete_all(view, palette, cx))
                    }),
            ),
        );
        if !local_supported {
            card = card.child(divider(palette)).child(note_row(
                "Local encrypted password storage is available on Windows. Use an external password manager below on this platform.",
                palette,
            ));
        } else if entries.is_empty() && view.passwords_loading {
            card = card
                .child(divider(palette))
                .child(card_row().child(render_list_skeleton(
                    "passwords-vault-skeleton",
                    3,
                    palette,
                    true,
                )));
        } else if entries.is_empty() {
            let empty = if total == 0 {
                "Your local encrypted vault is empty. Import a browser CSV below to add saved passwords."
            } else {
                "No saved passwords match your filter."
            };
            card = card.child(divider(palette)).child(note_row(empty, palette));
        } else {
            for entry in entries {
                card = card
                    .child(divider(palette))
                    .child(render_credential_row(view, entry, palette, mono, cx));
            }
        }
    }

    card = card.child(divider(palette)).child(disclosure_bar(
        "passwords-import-toggle",
        "Import passwords",
        None,
        import_open,
        palette,
        cx.listener(|this, _, _, cx| {
            this.passwords_import_open = !this.passwords_import_open;
            cx.notify();
        }),
    ));

    if import_open {
        card = card.child(divider(palette)).child(
            card_row()
                .bg(palette.well())
                .gap(px(10.0))
                .child(muted_text(
                    px(12.0),
                    "Import a standard browser CSV export into your encrypted local vault. Passwords never enter chat transcripts or logs.",
                    palette,
                ))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(if view.passwords_importing {
                            busy_button("passwords-import-csv", "Importing…", palette)
                        } else {
                            action_button(
                                "passwords-import-csv",
                                "Import CSV",
                                IconName::FolderOpen,
                                !local_supported || view.passwords_importing || view.passwords_op_busy,
                                palette,
                                cx.listener(|this, _, _, cx| this.import_passwords_csv(cx)),
                            )
                        })
                        .when(view.passwords_can_delete_csv, |el| {
                            el.child(action_button(
                                "passwords-delete-csv",
                                "Delete CSV file",
                                AssetIcon::Trash,
                                view.passwords_importing || view.passwords_op_busy,
                                palette,
                                cx.listener(|this, _, _, cx| this.delete_imported_csv(cx)),
                            ))
                        }),
                ),
        );
    }

    card_section("Local vault", None, card, palette)
}
