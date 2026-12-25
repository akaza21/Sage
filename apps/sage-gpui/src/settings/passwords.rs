//! Passwords & Autofill section for `SettingsView`: external CLI provider selector and
//! zero-exposure local encrypted password vault management in Linear card grammar.

use std::io::ErrorKind;

use gpui::{
    Context, Div, ParentElement, PathPromptOptions, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_browser::{CredentialSummary, PasswordsOverview, VaultError};

use super::SettingsView;
use super::passwords_rows::{render_credential_row, render_delete_all, render_provider_card};
use super::rows::{count_badge, error_text, note_row, rows_card, section_with_right};
use super::ui::{
    action_button, card_row, icon_action_button, page_header_with_actions, search_box,
};
use crate::loading::render_list_skeleton;
use crate::theme::SagePalette;
use crate::ui::toast;

impl SettingsView {
    fn import_passwords_csv(&mut self, cx: &mut Context<Self>) {
        if self.passwords_importing {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Passwords CSV".into()),
        });
        self.passwords_importing = true;
        cx.notify();
        self.passwords_import_task = Some(cx.spawn(async move |this, cx| {
            let chosen = match rx.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                let _ = this.update(cx, |this, cx| {
                    this.passwords_importing = false;
                    this.passwords_import_task = None;
                    cx.notify();
                });
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    let run = runtime
                        .passwords()
                        .begin_import()
                        .map_err(|e| e.to_string())?;
                    run.import(path).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.passwords_importing = false;
                this.passwords_import_task = None;
                match res {
                    Ok((c, skipped)) => {
                        this.passwords_can_delete_csv = true;
                        this.passwords_error = None;
                        let msg = format!(
                            "Imported +{} added, {} updated, {} skipped",
                            c.added, c.updated, skipped
                        );
                        toast(&this.state, msg, false, cx);
                        this.refresh_passwords_overview(cx);
                    }
                    Err(err) => {
                        this.passwords_error = Some(err.clone());
                        toast(&this.state, err, true, cx);
                        cx.notify();
                    }
                }
            });
        }));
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
            let hwnd = match window_hwnd(window) {
                Ok(h) => h,
                Err(err) => {
                    toast(&self.state, err, true, cx);
                    return;
                }
            };
            let runtime = self.state.read(cx).runtime.clone();
            self.passwords_op_busy = true;
            cx.notify();
            self.passwords_op_task = Some(cx.spawn(async move |this, cx| {
                let rt = runtime.clone();
                let fetched = cx
                    .background_executor()
                    .spawn(async move {
                        rt.passwords()
                            .check_readable(&id)
                            .map_err(|e| e.to_string())?;
                        sage_browser::confirm_user_for_hwnd(
                            hwnd,
                            "Sage wants to copy a saved password.",
                        )
                        .map_err(|e| e.to_string())?;
                        rt.passwords().password(&id).map_err(|e| e.to_string())
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.passwords_op_busy = false;
                    this.passwords_op_task = None;
                    match fetched {
                        Ok(secret) => {
                            let pending = runtime.passwords().pending_clear();
                            match sage_browser::copy_concealed_for_hwnd(hwnd, secret, &pending) {
                                Ok(generation) => {
                                    runtime.schedule_password_clipboard_clear(generation);
                                    toast(
                                        &this.state,
                                        "Password copied (clears in 30s).",
                                        false,
                                        cx,
                                    );
                                }
                                Err(err) => {
                                    toast(&this.state, format!("Copy failed: {err}"), true, cx);
                                }
                            }
                        }
                        Err(err) => toast(&this.state, err, true, cx),
                    }
                    cx.notify();
                });
            }));
        }
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Result<isize, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|_| "Window handle unavailable for password confirmation.".to_owned())?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Ok(win32.hwnd.get()),
        _ => Err("Unsupported window handle for password confirmation.".to_owned()),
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
            "Passwords & Autofill",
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
        .child(render_provider_card(view, local_supported, palette, cx))
        .child(render_vault_card(view, local_supported, palette, &mono, cx))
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

fn render_vault_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let (count_label, total, entries): (String, u32, &[CredentialSummary]) =
        match &view.passwords_overview {
            Some(PasswordsOverview::Ready(p)) => {
                (format!("{} / {}", p.matching, p.total), p.total, &p.entries)
            }
            Some(PasswordsOverview::Unsupported) => ("Unsupported".to_owned(), 0, &[]),
            None => ("—".to_owned(), 0, &[]),
        };

    let mut rows = vec![
        card_row().gap(px(10.0)).child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.0))
                        .child(search_box(&view.password_search_input, palette)),
                )
                .child(action_button(
                    "passwords-import-csv",
                    if view.passwords_importing {
                        "Importing…"
                    } else {
                        "Import CSV"
                    },
                    IconName::FolderOpen,
                    !local_supported || view.passwords_importing || view.passwords_op_busy,
                    palette,
                    cx.listener(|this, _, _, cx| this.import_passwords_csv(cx)),
                ))
                .when(view.passwords_can_delete_csv, |el| {
                    el.child(action_button(
                        "passwords-delete-csv",
                        "Delete CSV file",
                        IconName::Delete,
                        view.passwords_importing || view.passwords_op_busy,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.run_vault_op(
                                |rt| {
                                    rt.passwords()
                                        .delete_imported_file()
                                        .map_err(csv_kept_message)
                                },
                                "Deleted imported CSV file.",
                                |this, _| this.passwords_can_delete_csv = false,
                                cx,
                            );
                        }),
                    ))
                })
                .when(total > 0, |el| {
                    el.child(render_delete_all(view, palette, cx))
                }),
        ),
    ];
    if let Some(err) = view.passwords_error.clone() {
        rows.push(card_row().child(error_text(err, palette)));
    }
    if !local_supported {
        rows.push(note_row(
            "Local encrypted password storage is available on Windows. Use an external password manager above on this platform.",
            palette,
        ));
    } else if entries.is_empty() && view.passwords_loading {
        rows.push(card_row().child(render_list_skeleton(
            "passwords-vault-skeleton",
            3,
            palette,
            true,
        )));
    } else if entries.is_empty() {
        let empty = if total == 0 {
            "Your local encrypted vault is empty. Import a browser CSV to add saved passwords."
        } else {
            "No saved passwords match your filter."
        };
        rows.push(note_row(empty, palette));
    }
    for (idx, entry) in entries.iter().enumerate() {
        let confirming = view.confirm_delete_credential.as_deref() == Some(entry.id.as_str());
        rows.push(render_credential_row(
            entry, idx, confirming, palette, mono, cx,
        ));
    }

    section_with_right(
        "Local Encrypted Vault",
        "Import, search, or copy saved credentials with OS confirmation.",
        count_badge(count_label, palette),
        rows_card(rows, palette),
        palette,
    )
}
